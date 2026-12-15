//! Pure SoundCloud on-demand recommendations & cloud listening history fetcher.
//!
//! Fetches directly from SoundCloud's own authenticated `api-v2` endpoints:
//! - `/mixed-selections`: SoundCloud's personal "More of what you like" / "Mixed for you"
//!   shelves (filtering out generic global Charts / Trending / Mood shelves).
//! - `/system-playlists/{urn}` & `/playlists/{id}`: full tracklists of SoundCloud's mixes.
//! - `/me/play-history/tracks`: SoundCloud's own Library -> Recently played history.
//!
//! Never sends unauthenticated requests to `/mixed-selections` (which would return
//! anonymous global picks), never uses custom scoring heuristics, and never falls back
//! to global charts. Strictly on demand (zero background timers) and strictly bounded.

use std::collections::{HashMap, HashSet};

use reqwest::Method;
use serde::Deserialize;

use crate::api::catalog::{
    compact_artwork_url, map_raw_track, normalize_nfc, RawTrackDto, RawUserDto,
};
use crate::api::{SoundCloudClient, SC_API_V2};
use crate::models::{Playlist, RecommendationsData, RecommendedPlaylist, Track};

pub const MAX_REC_PLAYLISTS: usize = 16;
pub const MAX_REC_TRACKS: usize = 40;

/// Synthetic ID namespace for SoundCloud system playlists lacking a numeric `id`
/// (distinct from regular SoundCloud IDs and `LOCAL_PLAYLIST_ID_BASE`).
const SYSTEM_PLAYLIST_ID_TAG: u64 = 1u64 << 62;

#[derive(Debug, Deserialize)]
struct MixedSelectionsResponse {
    #[serde(default)]
    collection: Vec<SelectionDto>,
}

#[derive(Debug, Deserialize)]
struct SelectionDto {
    urn: Option<String>,
    title: Option<String>,
    short_title: Option<String>,
    style: Option<String>,
    tracking_feature_name: Option<String>,
    items: Option<SelectionItemsDto>,
}

#[derive(Debug, Deserialize)]
struct SelectionItemsDto {
    #[serde(default)]
    collection: Vec<MixedPlaylistItemDto>,
}

#[derive(Debug, Deserialize)]
struct MixedPlaylistItemDto {
    kind: Option<String>,
    id: Option<u64>,
    urn: Option<String>,
    title: Option<String>,
    short_title: Option<String>,
    description: Option<String>,
    artwork_url: Option<String>,
    calculated_artwork_url: Option<String>,
    track_count: Option<usize>,
    user: Option<RawUserDto>,
    #[serde(default)]
    tracks: Vec<RawTrackDto>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum PlayHistoryEntryDto {
    Wrapped { track: RawTrackDto },
    Direct(RawTrackDto),
    #[allow(dead_code)]
    Skipped(serde_json::Value),
}

#[derive(Debug, Deserialize)]
struct PlayHistoryResponse {
    #[serde(default)]
    collection: Vec<PlayHistoryEntryDto>,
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

fn is_generic_shelf_text(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    [
        "charts",
        "top 50",
        "top-50",
        "new & hot",
        "new-and-hot",
        "trending",
        "buzzing",
        "mood",
        "chill",
        "study",
        "sleep",
        "workout",
        "party",
        "focus",
        "gaming",
        "driving",
        "at home",
        "editorial",
        "featured",
        "curated by soundcloud",
    ]
    .iter()
    .any(|kw| l.contains(kw))
}

fn is_personalized_text(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    [
        "more of what you like",
        "more-of-what-you-like",
        "mixed for",
        "mixed-for",
        "personalized",
        "for you",
        "for-you",
        "based on",
        "listening history",
        "daily drop",
        "daily-drop",
        "weekly",
        "the upload",
        "the-upload",
        "stations",
        "track-stations",
        "artist-stations",
        "related",
        "similar",
        "recently played",
        "because you",
        "made for",
        "your ",
    ]
    .iter()
    .any(|kw| l.contains(kw))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShelfClass {
    Personalized,
    Other,
    Generic,
}

fn classify_selection(sel: &SelectionDto) -> ShelfClass {
    let fields = [
        sel.urn.as_deref().unwrap_or(""),
        sel.tracking_feature_name.as_deref().unwrap_or(""),
        sel.style.as_deref().unwrap_or(""),
        sel.title.as_deref().unwrap_or(""),
        sel.short_title.as_deref().unwrap_or(""),
    ];
    if fields.iter().any(|f| is_generic_shelf_text(f)) {
        return ShelfClass::Generic;
    }
    if fields.iter().any(|f| is_personalized_text(f)) {
        return ShelfClass::Personalized;
    }
    ShelfClass::Other
}

fn is_personalized_item(item: &MixedPlaylistItemDto) -> bool {
    item.urn.as_deref().is_some_and(|u| {
        let l = u.to_ascii_lowercase();
        l.contains("personalized-tracks")
            || l.contains("track-stations")
            || l.contains("artist-stations")
            || l.contains("daily-drop")
            || l.contains("weekly")
            || l.contains("the-upload")
            || l.contains("more-of-what-you-like")
    })
}

fn map_mixed_playlist_item(
    raw: MixedPlaylistItemDto,
    section_title: Option<&str>,
) -> Option<RecommendedPlaylist> {
    let kind = raw.kind.as_deref().unwrap_or("");
    let is_system = kind.eq_ignore_ascii_case("system-playlist")
        || raw
            .urn
            .as_deref()
            .is_some_and(|u| u.contains("system-playlists"));

    let urn_clean = raw
        .urn
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let id = match (raw.id, urn_clean.as_deref()) {
        (Some(id), _) if !is_system => id,
        (_, Some(urn)) => synthetic_system_playlist_id(urn),
        (Some(id), None) => id,
        (None, None) => return None,
    };

    let title = raw
        .title
        .as_deref()
        .or(raw.short_title.as_deref())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty())?;

    let creator_id = raw.user.as_ref().and_then(|u| u.id);
    let creator = raw
        .user
        .as_ref()
        .and_then(|u| u.username.as_deref())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "SoundCloud".to_string());

    let first_track_art = raw
        .tracks
        .iter()
        .find_map(|t| t.artwork_url.as_deref())
        .or_else(|| raw.user.as_ref().and_then(|u| u.avatar_url.as_deref()));

    let artwork_url = compact_artwork_url(
        raw.artwork_url
            .as_deref()
            .or(raw.calculated_artwork_url.as_deref())
            .or(first_track_art),
    );

    let track_count = raw.track_count.unwrap_or(raw.tracks.len());
    let tracks: Vec<Track> = raw
        .tracks
        .into_iter()
        .filter_map(|t| map_raw_track(t, false))
        .collect();

    let subtitle = section_title
        .map(normalize_nfc)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&title))
        .or_else(|| {
            raw.description
                .as_deref()
                .map(normalize_nfc)
                .filter(|s| !s.is_empty() && s.chars().count() <= 42)
        });

    Some(RecommendedPlaylist {
        playlist: Playlist {
            id,
            title,
            creator,
            creator_id,
            is_album: false,
            is_local: false,
            artwork_url,
            track_count: track_count.max(tracks.len()),
            tracks,
        },
        system_urn: if is_system { urn_clean } else { None },
        subtitle,
    })
}

/// Parses SoundCloud's `/mixed-selections` response:
/// - Drops generic global shelves (Charts, Top 50, Trending, Moods).
/// - Places SoundCloud's personal shelves ("More of what you like", "Mixed for you",
///   "Daily Drop", "The Upload", etc.) first, followed by any other non-generic shelves.
fn parse_soundcloud_mixed_selections(
    resp: MixedSelectionsResponse,
    max_playlists: usize,
) -> Vec<RecommendedPlaylist> {
    let mut primary = Vec::new();
    let mut secondary = Vec::new();

    for selection in resp.collection {
        let class = classify_selection(&selection);
        let sec_title = selection
            .short_title
            .as_deref()
            .or(selection.title.as_deref());
        let Some(items) = selection.items else {
            continue;
        };
        for item in items.collection {
            let item_personal = is_personalized_item(&item);
            match class {
                ShelfClass::Generic if !item_personal => continue,
                ShelfClass::Personalized => {
                    if let Some(rec) = map_mixed_playlist_item(item, sec_title) {
                        primary.push(rec);
                    }
                }
                _ => {
                    if let Some(rec) = map_mixed_playlist_item(item, sec_title) {
                        if item_personal {
                            primary.push(rec);
                        } else {
                            secondary.push(rec);
                        }
                    }
                }
            }
        }
    }

    let mut out = Vec::with_capacity(max_playlists.min(primary.len() + secondary.len()));
    let mut seen_ids = HashSet::with_capacity(max_playlists);
    let mut seen_urns = HashSet::with_capacity(max_playlists);

    for rec in primary.into_iter().chain(secondary) {
        if out.len() >= max_playlists {
            break;
        }
        if let Some(ref urn) = rec.system_urn {
            if !seen_urns.insert(urn.clone()) {
                continue;
            }
        }
        if !seen_ids.insert(rec.playlist.id) {
            continue;
        }
        out.push(rec);
    }

    out
}

fn parse_play_history(resp: PlayHistoryResponse) -> Vec<Track> {
    let mut seen = HashSet::with_capacity(resp.collection.len());
    let mut out = Vec::with_capacity(resp.collection.len());
    for entry in resp.collection {
        let raw = match entry {
            PlayHistoryEntryDto::Wrapped { track } | PlayHistoryEntryDto::Direct(track) => {
                Some(track)
            }
            PlayHistoryEntryDto::Skipped(_) => None,
        };
        if let Some(track) = raw.and_then(|r| map_raw_track(r, false)) {
            if seen.insert(track.id) {
                out.push(track);
            }
        }
    }
    out
}

impl SoundCloudClient {
    /// Fetches SoundCloud's own cloud listening history (`/me/play-history/tracks`).
    /// Requires a direct SoundCloud `oauth_token`.
    pub async fn fetch_remote_play_history(&self, limit: usize) -> Result<Vec<Track>, String> {
        if !self.has_direct_token().await {
            return Err(
                "Direct SoundCloud token required for SoundCloud listening history".to_string(),
            );
        }
        let lim = limit.clamp(5, 50);
        let url = format!(
            "{SC_API_V2}/me/play-history/tracks?limit={lim}&access=playable,preview,blocked"
        );
        let resp: PlayHistoryResponse = self.api_request_json(Method::GET, &url).await?;
        let mut tracks = parse_play_history(resp);
        self.hydrate_stub_or_preview_tracks(&mut tracks).await;
        Ok(tracks)
    }

    /// Fetches SoundCloud's own personal recommendations (`/mixed-selections`) and
    /// cloud listening history (`/me/play-history/tracks`) strictly on demand.
    ///
    /// Requires a direct `oauth_token` so SoundCloud returns the user's real personalized
    /// mixes rather than anonymous global picks.
    pub async fn fetch_recommendations(&self) -> Result<RecommendationsData, String> {
        if !self.has_direct_token().await {
            return Err(
                "Direct SoundCloud token required for personal SoundCloud recommendations"
                    .to_string(),
            );
        }

        let mixed_url = format!(
            "{SC_API_V2}/mixed-selections?variant_ids=&limit=20&linked_partitioning=1&app_locale=en"
        );
        let hist_url = format!(
            "{SC_API_V2}/me/play-history/tracks?limit=40&access=playable,preview,blocked"
        );

        let (mixed_res, hist_res) = tokio::join!(
            self.api_request_json::<MixedSelectionsResponse>(Method::GET, &mixed_url),
            self.api_request_json::<PlayHistoryResponse>(Method::GET, &hist_url),
        );

        let mut last_err: Option<String> = None;

        let mut playlists = match mixed_res {
            Ok(resp) => parse_soundcloud_mixed_selections(resp, MAX_REC_PLAYLISTS),
            Err(e) => {
                last_err = Some(e);
                Vec::new()
            }
        };

        let mut play_history = match hist_res {
            Ok(resp) => parse_play_history(resp),
            Err(e) => {
                if last_err.is_none() {
                    last_err = Some(e);
                }
                Vec::new()
            }
        };

        if playlists.is_empty() && play_history.is_empty() {
            return Err(last_err.unwrap_or_else(|| {
                "SoundCloud returned no personal recommendations yet".to_string()
            }));
        }

        // Collect tracks directly from SoundCloud's own personalized mixes.
        let mut tracks = Vec::with_capacity(MAX_REC_TRACKS);
        let mut seen_tracks = HashSet::with_capacity(MAX_REC_TRACKS);
        for rp in &playlists {
            for t in &rp.playlist.tracks {
                if tracks.len() >= MAX_REC_TRACKS {
                    break;
                }
                if seen_tracks.insert(t.id) {
                    tracks.push(t.clone());
                }
            }
            if tracks.len() >= MAX_REC_TRACKS {
                break;
            }
        }

        // `/mixed-selections` often only embeds 0..5 preview tracks per mix.
        // Hydrate the top 1..2 SoundCloud mixes directly from SoundCloud so the bottom
        // tracks list is populated with SoundCloud's own recommended tracks.
        if tracks.len() < 20 && !playlists.is_empty() {
            let p0 = playlists
                .first()
                .map(|r| (r.playlist.id, r.system_urn.clone()));
            let p1 = playlists
                .get(1)
                .map(|r| (r.playlist.id, r.system_urn.clone()));

            let (t0, t1) = tokio::join!(
                async {
                    if let Some((id, urn)) = p0 {
                        self.fetch_recommended_playlist_tracks(id, urn.as_deref())
                            .await
                            .ok()
                    } else {
                        None
                    }
                },
                async {
                    if let Some((id, urn)) = p1 {
                        self.fetch_recommended_playlist_tracks(id, urn.as_deref())
                            .await
                            .ok()
                    } else {
                        None
                    }
                },
            );

            for (idx, fetched) in [t0, t1].into_iter().enumerate() {
                if let Some(full) = fetched {
                    if let Some(rp) = playlists.get_mut(idx) {
                        if full.len() > rp.playlist.tracks.len() {
                            rp.playlist.track_count = rp.playlist.track_count.max(full.len());
                            rp.playlist.tracks = full.clone();
                        }
                    }
                    for t in full {
                        if tracks.len() >= MAX_REC_TRACKS {
                            break;
                        }
                        if seen_tracks.insert(t.id) {
                            tracks.push(t);
                        }
                    }
                }
            }
        }

        self.hydrate_stub_or_preview_tracks(&mut tracks).await;
        self.hydrate_stub_or_preview_tracks(&mut play_history).await;

        Ok(RecommendationsData {
            playlists,
            tracks,
            play_history,
        })
    }

    /// Loads full hydrated tracks for either a regular SoundCloud playlist or a system playlist URN.
    pub async fn fetch_recommended_playlist_tracks(
        &self,
        playlist_id: u64,
        system_urn: Option<&str>,
    ) -> Result<Vec<Track>, String> {
        let Some(urn) = system_urn.map(str::trim).filter(|s| !s.is_empty()) else {
            return self.fetch_playlist_tracks(playlist_id).await;
        };

        let encoded = urlencoding::encode(urn);
        let url = format!(
            "{SC_API_V2}/system-playlists/{encoded}?representation=full&access=playable,preview,blocked"
        );
        let raw: MixedPlaylistItemDto = self.api_request_json(Method::GET, &url).await?;

        let ordered_ids: Vec<u64> = raw.tracks.iter().map(|t| t.id).collect();
        let mut by_id: HashMap<u64, Track> = HashMap::with_capacity(ordered_ids.len());
        let mut missing_ids = Vec::new();

        for entry in raw.tracks {
            let id = entry.id;
            if let Some(track) = map_raw_track(entry, false) {
                by_id.insert(id, track);
            } else {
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
                    if let Some(track) = map_raw_track(item, false) {
                        by_id.insert(id, track);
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_selections_prioritizes_more_of_what_you_like_and_drops_charts_and_moods() {
        let json = r#"{
            "collection": [
                {
                    "urn": "soundcloud:selections:charts-top",
                    "title": "Charts: Top 50",
                    "items": {
                        "collection": [
                            { "kind": "playlist", "id": 111, "title": "Top 50: All music genres" }
                        ]
                    }
                },
                {
                    "urn": "soundcloud:selections:mood-chill",
                    "title": "Chill",
                    "items": {
                        "collection": [
                            { "kind": "playlist", "id": 222, "title": "Lo-Fi Chill" }
                        ]
                    }
                },
                {
                    "urn": "soundcloud:selections:other-curated",
                    "title": "Fresh Finds",
                    "items": {
                        "collection": [
                            { "kind": "playlist", "id": 333, "title": "Underground Gems" }
                        ]
                    }
                },
                {
                    "urn": "soundcloud:selections:more-of-what-you-like",
                    "title": "More of what you like",
                    "short_title": "More of what you like",
                    "items": {
                        "collection": [
                            {
                                "kind": "system-playlist",
                                "urn": "soundcloud:system-playlists:personalized-tracks::123:0",
                                "title": "Daily Drop",
                                "calculated_artwork_url": "https://i1.sndcdn.com/artworks-abc-t500x500.jpg",
                                "track_count": 20,
                                "tracks": [
                                    {
                                        "id": 501,
                                        "title": "Night Drive",
                                        "duration": 210000,
                                        "user": { "id": 10, "username": "SynthLab" }
                                    }
                                ]
                            },
                            {
                                "kind": "system-playlist",
                                "urn": "soundcloud:system-playlists:personalized-tracks::123:0",
                                "title": "Daily Drop Duplicate"
                            }
                        ]
                    }
                }
            ]
        }"#;

        let parsed: MixedSelectionsResponse = serde_json::from_str(json).expect("valid json");
        let playlists = parse_soundcloud_mixed_selections(parsed, MAX_REC_PLAYLISTS);

        assert_eq!(playlists.len(), 2);
        // Personalized shelf ("More of what you like") must come before other shelves.
        assert_eq!(playlists[0].playlist.title, "Daily Drop");
        assert_eq!(
            playlists[0].subtitle.as_deref(),
            Some("More of what you like")
        );
        assert_eq!(
            playlists[0].system_urn.as_deref(),
            Some("soundcloud:system-playlists:personalized-tracks::123:0")
        );
        assert_eq!(
            playlists[0].playlist.artwork_url.as_deref(),
            Some("https://i1.sndcdn.com/artworks-abc-t200x200.jpg")
        );
        assert_eq!(playlists[0].playlist.tracks.len(), 1);
        assert_eq!(playlists[1].playlist.id, 333);
    }

    #[test]
    fn parses_play_history_wrapped_null_and_direct_entries() {
        let raw = r#"{
            "collection": [
                {"played_at": 1700000000000, "track": {"id": 500, "title": "One", "duration": 180000}},
                {"played_at": 1699999999500, "track": null},
                {"played_at": 1699999999000, "track": {"id": 500, "title": "One Dup", "duration": 180000}},
                {"id": 501, "title": "Two", "duration": 200000}
            ]
        }"#;
        let parsed: PlayHistoryResponse = serde_json::from_str(raw).unwrap();
        let tracks = parse_play_history(parsed);
        assert_eq!(
            tracks.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![500, 501]
        );
    }
}
