//! Native SoundCloud Home / Discover client powered directly by SoundCloud's
//! authenticated `api-v2` endpoints (`Authorization: OAuth 2-...`):
//!
//! - `GET /me/play-history/contexts` -> "Get back to it" shelf (albums, playlists, mixes, tracks, artists)
//! - `GET /mixed-selections` -> exact personalized & editorial Home shelves in server order
//!   (e.g. "Mixed for <username>" with albums & mixes, "More of what you like", etc.)
//! - `GET /me/play-history/tracks` -> cloud-synced Recently played tracks
//! - `GET /system-playlists/{urn}` & `GET /playlists/{id}` -> on-demand track hydration
//!
//! Strictly on demand (zero background timers) and strictly bounded (`MAX_HOME_SHELVES`,
//! `MAX_ITEMS_PER_SHELF`, `MAX_CLOUD_HISTORY`).

use std::collections::{HashMap, HashSet};

use reqwest::Method;
use serde::Deserialize;

use crate::api::catalog::{compact_artwork_url, map_raw_track, normalize_nfc, RawTrackDto, RawUserDto};
use crate::api::{SoundCloudClient, SC_API_V2};
use crate::models::{
    HomeArtist, HomeItem, HomeShelf, Playlist, RecommendationsData, RecommendedPlaylist,
    RecommendedPlaylistSource, Track,
};

pub const MAX_HOME_SHELVES: usize = 20;
pub const MAX_ITEMS_PER_SHELF: usize = 24;
pub const MAX_CLOUD_HISTORY: usize = 50;

/// Synthetic ID namespace for SoundCloud system playlists whose payload only provides a URN
/// (distinct from regular SoundCloud numeric IDs).
const SYSTEM_PLAYLIST_ID_TAG: u64 = 1u64 << 62;

#[derive(Debug, Deserialize)]
struct SystemPlaylistResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    tracks: Vec<RawTrackDto>,
}

#[derive(Debug, Deserialize)]
struct MixedSelectionsResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<SelectionDto>,
}

#[derive(Debug, Deserialize)]
struct SelectionDto {
    id: Option<String>,
    urn: Option<String>,
    title: Option<String>,
    short_title: Option<String>,
    description: Option<String>,
    short_description: Option<String>,
    items: Option<SelectionItemsDto>,
}

#[derive(Debug, Deserialize)]
struct SelectionItemsDto {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct PlayHistoryContextsResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct PlayHistoryTracksResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<PlayHistoryTrackEntryDto>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum PlayHistoryTrackEntryDto {
    Wrapped { track: Option<RawTrackDto> },
    Direct(RawTrackDto),
}

#[derive(Debug, Deserialize)]
struct RawShelfPlaylistDto {
    id: Option<u64>,
    urn: Option<String>,
    kind: Option<String>,
    title: Option<String>,
    short_title: Option<String>,
    description: Option<String>,
    short_description: Option<String>,
    is_album: Option<bool>,
    set_type: Option<String>,
    permalink_url: Option<String>,
    artwork_url: Option<String>,
    calculated_artwork_url: Option<String>,
    track_count: Option<usize>,
    user: Option<RawUserDto>,
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    tracks: Vec<RawTrackDto>,
}

fn fnv1a_64(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn synthetic_system_playlist_id(urn: &str) -> u64 {
    SYSTEM_PLAYLIST_ID_TAG | (fnv1a_64(urn) & ((1u64 << 61) - 1))
}

fn is_album_flag(is_album: Option<bool>, set_type: Option<&str>) -> bool {
    if is_album == Some(true) {
        return true;
    }
    set_type
        .map(str::trim)
        .is_some_and(|st| {
            st.eq_ignore_ascii_case("album")
                || st.eq_ignore_ascii_case("ep")
                || st.eq_ignore_ascii_case("single")
                || st.eq_ignore_ascii_case("compilation")
        })
}

fn map_shelf_playlist(
    raw: RawShelfPlaylistDto,
    fallback_urn: Option<&str>,
) -> Option<RecommendedPlaylist> {
    let urn_clean = raw
        .urn
        .as_deref()
        .or(fallback_urn)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let kind_is_system = raw
        .kind
        .as_deref()
        .is_some_and(|k| k.eq_ignore_ascii_case("system-playlist"));
    let urn_is_system = urn_clean
        .as_deref()
        .is_some_and(|u| u.contains("system-playlists"));
    let is_system = kind_is_system || urn_is_system;

    let numeric_id = raw.id.filter(|&i| i > 0).or_else(|| {
        if is_system {
            None
        } else {
            urn_clean
                .as_deref()
                .and_then(|u| u.rsplit(':').next())
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|&i| i > 0)
        }
    });

    let id = match (is_system, numeric_id, urn_clean.as_deref()) {
        (true, _, Some(u)) => synthetic_system_playlist_id(u),
        (false, Some(i), _) => i,
        (_, Some(i), _) => i,
        (_, None, Some(u)) => synthetic_system_playlist_id(u),
        (_, None, None) => return None,
    };

    let title = raw
        .title
        .as_deref()
        .or(raw.short_title.as_deref())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty())?;

    let creator_id = raw.user.as_ref().and_then(|u| {
        u.id.or_else(|| {
            u.urn
                .as_deref()
                .and_then(|s| s.rsplit(':').next())
                .and_then(|n| n.parse::<u64>().ok())
        })
    });
    let creator = raw
        .user
        .as_ref()
        .and_then(|u| u.username.as_deref())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty())
        .unwrap_or_default();

    let first_track_art = raw
        .tracks
        .iter()
        .find_map(|t| t.artwork_url.as_deref());
    let creator_avatar = raw.user.as_ref().and_then(|u| u.avatar_url.as_deref());
    let artwork_url = compact_artwork_url(
        raw.artwork_url
            .as_deref()
            .or(raw.calculated_artwork_url.as_deref())
            .or(first_track_art)
            .or(creator_avatar),
    );

    let permalink_url = raw
        .permalink_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let tracks: Vec<Track> = raw
        .tracks
        .into_iter()
        .filter_map(|t| map_raw_track(t, false))
        .collect();
    let track_count = raw.track_count.unwrap_or(tracks.len()).max(tracks.len());
    let is_album = !is_system && is_album_flag(raw.is_album, raw.set_type.as_deref());

    let subtitle = raw
        .short_description
        .as_deref()
        .or(raw.description.as_deref())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty() && s.chars().count() <= 56);

    let source = if is_system {
        let urn = urn_clean?;
        RecommendedPlaylistSource::SystemPlaylist { urn }
    } else {
        RecommendedPlaylistSource::SoundCloudPlaylist
    };

    Some(RecommendedPlaylist {
        playlist: Playlist {
            id,
            title,
            creator,
            creator_id,
            is_album,
            permalink_url,
            artwork_url,
            track_count,
            tracks,
        },
        source,
        subtitle,
    })
}

fn map_home_artist(val: &serde_json::Value) -> Option<HomeArtist> {
    let id = val
        .get("id")
        .and_then(|v| v.as_u64())
        .or_else(|| {
            val.get("urn")
                .and_then(|v| v.as_str())
                .and_then(|u| u.rsplit(':').next())
                .and_then(|s| s.parse::<u64>().ok())
        })
        .filter(|&i| i > 0)?;
    let username = val
        .get("username")
        .and_then(|v| v.as_str())
        .or_else(|| val.get("full_name").and_then(|v| v.as_str()))
        .map(normalize_nfc)
        .filter(|s| !s.is_empty())?;
    let avatar_url = compact_artwork_url(val.get("avatar_url").and_then(|v| v.as_str()));
    Some(HomeArtist {
        id,
        username,
        avatar_url,
    })
}

fn parse_generic_home_item(val: serde_json::Value, fallback_urn: Option<&str>) -> Option<HomeItem> {
    let kind = val
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if kind == "track" {
        let raw: RawTrackDto = serde_json::from_value(val).ok()?;
        let track = map_raw_track(raw, false)?;
        return Some(HomeItem::Track(track));
    }

    if kind == "user" {
        return map_home_artist(&val).map(HomeItem::Artist);
    }

    if kind == "playlist"
        || kind == "system-playlist"
        || val.get("tracks").is_some()
        || val.get("track_count").is_some()
        || val.get("calculated_artwork_url").is_some()
    {
        let raw: RawShelfPlaylistDto = serde_json::from_value(val).ok()?;
        return map_shelf_playlist(raw, fallback_urn).map(HomeItem::Playlist);
    }

    // Fallback: check if it looks like a track (has duration + media/title) or user (has username).
    if val.get("title").is_some() && (val.get("duration").is_some() || val.get("media").is_some()) {
        if let Ok(raw) = serde_json::from_value::<RawTrackDto>(val.clone()) {
            if let Some(track) = map_raw_track(raw, false) {
                return Some(HomeItem::Track(track));
            }
        }
    }
    if val.get("username").is_some() {
        return map_home_artist(&val).map(HomeItem::Artist);
    }

    None
}

fn home_item_dedup_key(item: &HomeItem) -> String {
    match item {
        HomeItem::Playlist(rp) => format!("pl:{}", rp.playlist.id),
        HomeItem::Track(t) => format!("tr:{}", t.id),
        HomeItem::Artist(a) => format!("ar:{}", a.id),
    }
}

/// Parses `GET /mixed-selections` into native SoundCloud Home shelves 1-to-1 in exact server order.
fn parse_mixed_selections_shelves(
    resp: MixedSelectionsResponse,
    max_shelves: usize,
) -> Vec<HomeShelf> {
    let mut shelves = Vec::new();
    let mut seen_shelf_ids = HashSet::new();

    for (idx, sel) in resp.collection.into_iter().enumerate() {
        if shelves.len() >= max_shelves {
            break;
        }
        let Some(items_dto) = sel.items else {
            continue;
        };
        let title = sel
            .title
            .as_deref()
            .or(sel.short_title.as_deref())
            .map(normalize_nfc)
            .filter(|s| !s.is_empty());
        let Some(title) = title else {
            continue;
        };
        let description = sel
            .short_description
            .as_deref()
            .or(sel.description.as_deref())
            .map(normalize_nfc)
            .filter(|s| !s.is_empty());

        let shelf_id = sel
            .urn
            .as_deref()
            .or(sel.id.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("selection:{idx}:{title}"));

        if !seen_shelf_ids.insert(shelf_id.clone()) {
            continue;
        }

        let mut items = Vec::new();
        let mut seen_items = HashSet::new();
        for raw_val in items_dto.collection {
            if items.len() >= MAX_ITEMS_PER_SHELF {
                break;
            }
            if let Some(item) = parse_generic_home_item(raw_val, None) {
                if seen_items.insert(home_item_dedup_key(&item)) {
                    items.push(item);
                }
            }
        }

        if !items.is_empty() {
            shelves.push(HomeShelf {
                id: shelf_id,
                title,
                description,
                items,
            });
        }
    }

    shelves
}

/// Parses `GET /me/play-history/contexts` into the top "Get back to it" shelf.
fn parse_play_history_contexts_shelf(resp: PlayHistoryContextsResponse) -> Option<HomeShelf> {
    let mut items = Vec::new();
    let mut seen_items = HashSet::new();

    for entry in resp.collection {
        if items.len() >= MAX_ITEMS_PER_SHELF {
            break;
        }
        let ctx_type = entry
            .get("context_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let ctx_urn = entry
            .get("context_urn")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Skip self-likes context (Likes already has a dedicated sidebar tab).
        if ctx_type == "likes" || ctx_type == "track-likes" {
            continue;
        }

        let parsed = if let Some(sp) = entry.get("system_playlist").filter(|v| v.is_object()) {
            parse_generic_home_item(sp.clone(), ctx_urn.as_deref())
        } else if let Some(pl) = entry.get("playlist").filter(|v| v.is_object()) {
            parse_generic_home_item(pl.clone(), ctx_urn.as_deref())
        } else if let Some(tr) = entry.get("track").filter(|v| v.is_object()) {
            parse_generic_home_item(tr.clone(), ctx_urn.as_deref())
        } else if let Some(usr) = entry.get("user").filter(|v| v.is_object()) {
            map_home_artist(usr).map(HomeItem::Artist)
        } else {
            parse_generic_home_item(entry, ctx_urn.as_deref())
        };

        if let Some(item) = parsed {
            if seen_items.insert(home_item_dedup_key(&item)) {
                items.push(item);
            }
        }
    }

    if items.is_empty() {
        return None;
    }

    Some(HomeShelf {
        id: "play-history:contexts".to_string(),
        title: "Get back to it".to_string(),
        description: None,
        items,
    })
}

/// Parses `GET /me/play-history/tracks` into deduplicated recently played tracks.
fn parse_play_history_tracks(resp: PlayHistoryTracksResponse) -> Vec<Track> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for entry in resp.collection {
        if out.len() >= MAX_CLOUD_HISTORY {
            break;
        }
        let raw_opt = match entry {
            PlayHistoryTrackEntryDto::Wrapped { track } => track,
            PlayHistoryTrackEntryDto::Direct(t) => Some(t),
        };
        let Some(raw) = raw_opt else {
            continue;
        };
        if let Some(track) = map_raw_track(raw, false) {
            if seen.insert(track.id) {
                out.push(track);
            }
        }
    }
    out
}

impl SoundCloudClient {
    /// Fetches SoundCloud's native Home shelves (`/me/play-history/contexts` + `/mixed-selections`)
    /// and cloud play history (`/me/play-history/tracks`) strictly on demand.
    ///
    /// Requires a direct `oauth_token` (`2-...`).
    pub async fn fetch_recommendations(&self) -> Result<RecommendationsData, String> {
        if !self.has_direct_token().await {
            return Err("Direct oauth_token required for SoundCloud Home".to_string());
        }

        let contexts_url =
            format!("{SC_API_V2}/me/play-history/contexts?limit=20&access=playable,preview,blocked");
        let selections_url = format!(
            "{SC_API_V2}/mixed-selections?variant_ids=&limit=20&app_locale=en&access=playable,preview,blocked"
        );
        let history_url =
            format!("{SC_API_V2}/me/play-history/tracks?limit=50&access=playable,preview,blocked");

        let (contexts_res, selections_res, history_res) = tokio::join!(
            self.api_request_json::<PlayHistoryContextsResponse>(Method::GET, &contexts_url),
            self.api_request_json::<MixedSelectionsResponse>(Method::GET, &selections_url),
            self.api_request_json::<PlayHistoryTracksResponse>(Method::GET, &history_url),
        );

        let mut shelves = Vec::with_capacity(MAX_HOME_SHELVES);

        if let Ok(ctx_resp) = contexts_res {
            if let Some(history_shelf) = parse_play_history_contexts_shelf(ctx_resp) {
                shelves.push(history_shelf);
            }
        }

        let selections_err = match selections_res {
            Ok(sel_resp) => {
                let remaining = MAX_HOME_SHELVES.saturating_sub(shelves.len());
                shelves.extend(parse_mixed_selections_shelves(sel_resp, remaining));
                None
            }
            Err(e) => Some(e),
        };

        let mut recent_tracks = match history_res {
            Ok(h_resp) => parse_play_history_tracks(h_resp),
            Err(_) => Vec::new(),
        };
        if !recent_tracks.is_empty() {
            self.hydrate_stub_or_preview_tracks(&mut recent_tracks).await;
        }

        if shelves.is_empty() && recent_tracks.is_empty() {
            if let Some(err) = selections_err {
                return Err(err);
            }
        }

        Ok(RecommendationsData {
            shelves,
            recent_tracks,
        })
    }

    /// Fetches an official SoundCloud Discover system playlist (`/system-playlists/{urn}`)
    /// and batch-hydrates any stub track entries.
    async fn fetch_system_playlist_tracks(&self, urn: &str) -> Result<Vec<Track>, String> {
        let encoded_urn = urlencoding::encode(urn);
        let url =
            format!("{SC_API_V2}/system-playlists/{encoded_urn}?access=playable,preview,blocked");
        let resp: SystemPlaylistResponse = self.api_request_json(Method::GET, &url).await?;

        let ordered_ids: Vec<u64> = resp.tracks.iter().map(|t| t.id).collect();
        let mut by_id: HashMap<u64, Track> = HashMap::with_capacity(ordered_ids.len());
        let mut missing_ids = Vec::new();
        for raw in resp.tracks {
            let id = raw.id;
            if let Some(t) = map_raw_track(raw, false) {
                by_id.insert(id, t);
            } else if id > 0 {
                missing_ids.push(id);
            }
        }
        for chunk in missing_ids.chunks(50) {
            let ids_csv = chunk
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let batch_url =
                format!("{SC_API_V2}/tracks?ids={ids_csv}&access=playable,preview,blocked");
            if let Ok(hydrated) = self
                .api_request_json::<Vec<RawTrackDto>>(Method::GET, &batch_url)
                .await
            {
                for item in hydrated {
                    let id = item.id;
                    if let Some(t) = map_raw_track(item, false) {
                        by_id.insert(id, t);
                    }
                }
            }
        }
        let mut tracks: Vec<Track> = ordered_ids
            .into_iter()
            .filter_map(|id| by_id.remove(&id))
            .collect();
        self.hydrate_stub_or_preview_tracks(&mut tracks).await;
        Ok(tracks)
    }

    /// Resolves full hydrated tracks for a native SoundCloud system playlist, playlist, or album.
    pub async fn fetch_recommended_playlist_tracks(
        &self,
        playlist_id: u64,
        source: &RecommendedPlaylistSource,
    ) -> Result<Vec<Track>, String> {
        match source {
            RecommendedPlaylistSource::SoundCloudPlaylist => {
                self.fetch_playlist_tracks(playlist_id).await
            }
            RecommendedPlaylistSource::SystemPlaylist { urn } => {
                let tracks = self.fetch_system_playlist_tracks(urn).await?;
                if tracks.is_empty() {
                    return Err("Could not load tracks for this SoundCloud mix".to_string());
                }
                Ok(tracks)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_selections_preserves_all_shelves_albums_and_exact_order() {
        let json = r#"{
            "collection": [
                {
                    "urn": "soundcloud:selections:mixed-for-wellymode",
                    "title": "Mixed for wellymode",
                    "items": {
                        "collection": [
                            {
                                "kind": "system-playlist",
                                "urn": "soundcloud:system-playlists:personalized-tracks::99:0",
                                "title": "Daily Drops",
                                "calculated_artwork_url": "https://i1.sndcdn.com/artworks-daily-large.jpg",
                                "permalink_url": "https://soundcloud.com/discover/sets/personalized-tracks::99:0",
                                "track_count": 30
                            },
                            {
                                "kind": "playlist",
                                "id": 555123,
                                "title": "Night Drive LP",
                                "is_album": true,
                                "set_type": "album",
                                "artwork_url": "https://i1.sndcdn.com/artworks-album-large.jpg",
                                "permalink_url": "https://soundcloud.com/artist/sets/night-drive",
                                "track_count": 12,
                                "user": { "id": 42, "username": "SynthArtist" }
                            }
                        ]
                    }
                },
                {
                    "urn": "soundcloud:selections:charts",
                    "title": "Charts: Top 50",
                    "items": {
                        "collection": [
                            {
                                "kind": "playlist",
                                "id": 777,
                                "title": "Top 50: All music genres",
                                "track_count": 50
                            }
                        ]
                    }
                },
                {
                    "urn": "soundcloud:selections:artists",
                    "title": "Artists to watch",
                    "items": {
                        "collection": [
                            {
                                "kind": "user",
                                "id": 9001,
                                "username": "Burial",
                                "avatar_url": "https://i1.sndcdn.com/avatars-burial-large.jpg"
                            }
                        ]
                    }
                }
            ]
        }"#;

        let resp: MixedSelectionsResponse = serde_json::from_str(json).unwrap();
        let shelves = parse_mixed_selections_shelves(resp, MAX_HOME_SHELVES);
        assert_eq!(shelves.len(), 3);
        assert_eq!(shelves[0].title, "Mixed for wellymode");
        assert_eq!(shelves[1].title, "Charts: Top 50");
        assert_eq!(shelves[2].title, "Artists to watch");

        assert_eq!(shelves[0].items.len(), 2);
        match &shelves[0].items[0] {
            HomeItem::Playlist(rp) => {
                assert_eq!(rp.playlist.title, "Daily Drops");
                assert!(!rp.playlist.is_album);
                assert!(matches!(
                    rp.source,
                    RecommendedPlaylistSource::SystemPlaylist { .. }
                ));
                assert!(rp
                    .playlist
                    .artwork_url
                    .as_deref()
                    .is_some_and(|u| u.contains("-t200x200")));
            }
            _ => panic!("expected system playlist"),
        }
        match &shelves[0].items[1] {
            HomeItem::Playlist(rp) => {
                assert_eq!(rp.playlist.id, 555123);
                assert_eq!(rp.playlist.title, "Night Drive LP");
                assert!(rp.playlist.is_album);
                assert_eq!(rp.playlist.creator, "SynthArtist");
                assert_eq!(rp.source, RecommendedPlaylistSource::SoundCloudPlaylist);
            }
            _ => panic!("expected album"),
        }
        match &shelves[2].items[0] {
            HomeItem::Artist(a) => {
                assert_eq!(a.id, 9001);
                assert_eq!(a.username, "Burial");
            }
            _ => panic!("expected artist"),
        }
    }

    #[test]
    fn play_history_contexts_builds_get_back_to_it_and_skips_likes() {
        let json = r#"{
            "collection": [
                {
                    "context_type": "likes",
                    "context_urn": "soundcloud:users:1"
                },
                {
                    "context_type": "system-playlist",
                    "context_urn": "soundcloud:system-playlists:discovery:1",
                    "system_playlist": {
                        "urn": "soundcloud:system-playlists:discovery:1",
                        "title": "Discovery Mix",
                        "track_count": 25
                    }
                },
                {
                    "context_type": "playlist",
                    "playlist": {
                        "id": 888,
                        "title": "Late Night Album",
                        "is_album": true,
                        "track_count": 9,
                        "user": { "id": 10, "username": "Nocturne" }
                    }
                },
                {
                    "context_type": "user",
                    "user": {
                        "id": 55,
                        "username": "Four Tet"
                    }
                }
            ]
        }"#;

        let resp: PlayHistoryContextsResponse = serde_json::from_str(json).unwrap();
        let shelf = parse_play_history_contexts_shelf(resp).expect("shelf");
        assert_eq!(shelf.title, "Get back to it");
        assert_eq!(shelf.items.len(), 3);
    }

    #[test]
    fn play_history_tracks_parses_wrapped_entries_and_dedups() {
        let json = r#"{
            "collection": [
                {
                    "played_at": 1700000001000,
                    "track": {
                        "id": 101,
                        "title": "Archangel",
                        "duration": 238000,
                        "user": { "id": 1, "username": "Burial" }
                    }
                },
                {
                    "played_at": 1700000000000,
                    "track": {
                        "id": 101,
                        "title": "Archangel",
                        "duration": 238000,
                        "user": { "id": 1, "username": "Burial" }
                    }
                },
                {
                    "played_at": 1699999999000,
                    "track": {
                        "id": 202,
                        "title": "Baby Again..",
                        "duration": 318000,
                        "user": { "id": 2, "username": "Fred again.." }
                    }
                }
            ]
        }"#;

        let resp: PlayHistoryTracksResponse = serde_json::from_str(json).unwrap();
        let tracks = parse_play_history_tracks(resp);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id, 101);
        assert_eq!(tracks[1].id, 202);
    }
}
