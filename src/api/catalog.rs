use std::collections::{HashMap, HashSet};

use futures_util::{stream, StreamExt};
use reqwest::Method;
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;

use crate::api::{SoundCloudClient, SC_API_V2};
use crate::models::{Playlist, Track};

const MAX_PARALLEL_BATCHES: usize = 3;
/// 2000 likes; older ones are still marked once their page is opened.
const MAX_LIKED_ID_PAGES: usize = 10;
const MAX_PLAYLIST_PAGES: usize = 4;
const MAX_PLAYLIST_TRACK_PAGES: usize = 10;

/// Normalizes text to Unicode NFC so Vietnamese combining diacritics render
/// cleanly on precomposed glyphs in `egui` without drifting off base letters.
pub fn normalize_nfc(raw: &str) -> String {
    raw.trim().nfc().collect()
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawUserDto {
    pub id: Option<u64>,
    pub urn: Option<String>,
    pub username: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawPublisherMetaDto {
    pub artist: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawTrackDto {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    pub id: u64,
    pub urn: Option<String>,
    pub title: Option<String>,
    pub duration: Option<u64>,
    pub full_duration: Option<u64>,
    pub artwork_url: Option<String>,
    pub permalink_url: Option<String>,
    pub policy: Option<String>,
    pub monetization_model: Option<String>,
    pub access: Option<String>,
    pub created_at: Option<String>,
    pub display_date: Option<String>,
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    pub user_favorite: bool,
    pub publisher_metadata: Option<RawPublisherMetaDto>,
    pub user: Option<RawUserDto>,
}

impl RawTrackDto {
    pub(crate) fn resolved_id(&self) -> u64 {
        if self.id > 0 {
            return self.id;
        }
        self.urn.as_deref().and_then(id_from_urn).unwrap_or(0)
    }
}

#[derive(Debug, Deserialize)]
struct SearchTracksResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<RawTrackDto>,
    next_href: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawPlaylistDto {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    pub id: u64,
    pub urn: Option<String>,
    pub title: Option<String>,
    pub user_id: Option<u64>,
    pub is_album: Option<bool>,
    pub set_type: Option<String>,
    pub permalink_url: Option<String>,
    pub artwork_url: Option<String>,
    pub track_count: Option<usize>,
    pub user: Option<RawUserDto>,
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    pub tracks: Vec<RawTrackDto>,
}

impl RawPlaylistDto {
    pub(crate) fn resolved_id(&self) -> u64 {
        if self.id > 0 {
            return self.id;
        }
        self.urn.as_deref().and_then(id_from_urn).unwrap_or(0)
    }

    pub(crate) fn is_album_effective(&self) -> bool {
        if self.is_album == Some(true) {
            return true;
        }
        self.set_type.as_deref().map(str::trim).is_some_and(|st| {
            st.eq_ignore_ascii_case("album")
                || st.eq_ignore_ascii_case("ep")
                || st.eq_ignore_ascii_case("single")
                || st.eq_ignore_ascii_case("compilation")
        })
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct PlaylistsResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    pub collection: Vec<RawPlaylistDto>,
}

/// One `?limit=&page=` page of a gateway list.
#[derive(Debug, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct GatewayPage<T> {
    #[serde(default = "Vec::new", deserialize_with = "null_as_empty")]
    collection: Vec<T>,
    #[serde(default)]
    has_more: bool,
}

fn null_as_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// Just enough of a liked track to know its id.
#[derive(Debug, Deserialize)]
struct LikedIdDto {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    id: u64,
    urn: Option<String>,
    track: Option<Box<LikedIdDto>>,
}

impl LikedIdDto {
    fn resolved_id(&self) -> u64 {
        if let Some(ref inner) = self.track {
            return inner.resolved_id();
        }
        if self.id > 0 {
            return self.id;
        }
        self.urn.as_deref().and_then(id_from_urn).unwrap_or(0)
    }
}

fn id_from_urn(urn: &str) -> Option<u64> {
    urn.rsplit(':').next()?.parse().ok()
}

fn parse_gateway_track_entry(val: serde_json::Value) -> Option<RawTrackDto> {
    let inner = val
        .get("track")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(val);
    serde_json::from_value::<RawTrackDto>(inner).ok()
}

fn parse_gateway_playlist_entry(val: serde_json::Value) -> Option<RawPlaylistDto> {
    let inner = val
        .get("playlist")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(val);
    serde_json::from_value::<RawPlaylistDto>(inner).ok()
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum SinglePlaylistResponse {
    Wrapped { playlist: RawPlaylistDto },
    Direct(RawPlaylistDto),
}

impl SinglePlaylistResponse {
    fn into_raw(self) -> RawPlaylistDto {
        match self {
            Self::Wrapped { playlist } => playlist,
            Self::Direct(raw) => raw,
        }
    }
}

/// Rewrites SoundCloud artwork URLs to `-t200x200.jpg` so thumbnails stay tiny (~10 KB).
pub fn compact_artwork_url(url: Option<&str>) -> Option<String> {
    let raw = url?.trim();
    if raw.is_empty() {
        return None;
    }
    for size in [
        "-original.",
        "-t500x500.",
        "-crop.",
        "-large.",
        "-t300x300.",
    ] {
        if let Some(pos) = raw.find(size) {
            let mut out = String::with_capacity(raw.len() + 8);
            out.push_str(&raw[..pos]);
            out.push_str("-t200x200.");
            out.push_str(&raw[pos + size.len()..]);
            return Some(out);
        }
    }
    Some(raw.to_string())
}

pub(crate) fn map_raw_track(raw: RawTrackDto, force_liked: bool) -> Option<Track> {
    let id = raw.resolved_id();
    if id == 0 {
        return None;
    }
    let title = normalize_nfc(raw.title.as_deref()?);
    if title.is_empty() {
        return None;
    }

    let publisher_artist = raw
        .publisher_metadata
        .as_ref()
        .and_then(|p| p.artist.as_deref())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty());

    let uploader = raw
        .user
        .as_ref()
        .and_then(|u| u.username.as_deref())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty());

    let artist = publisher_artist
        .or(uploader)
        .unwrap_or_else(|| "Unknown Artist".to_string());

    let artist_id = raw.user.as_ref().and_then(|u| u.id).or_else(|| {
        raw.user
            .as_ref()
            .and_then(|u| u.urn.as_deref())
            .and_then(id_from_urn)
    });
    let artist_avatar_url = compact_artwork_url(raw.user.as_ref().and_then(|u| u.avatar_url.as_deref()));

    let avatar = raw.user.as_ref().and_then(|u| u.avatar_url.as_deref());
    let artwork_url = compact_artwork_url(raw.artwork_url.as_deref().or(avatar));

    let duration_ms = raw
        .full_duration
        .filter(|&d| d > 0)
        .or(raw.duration)
        .unwrap_or(0);

    let is_go_plus = matches!(raw.policy.as_deref(), Some("SNIP"))
        || matches!(
            raw.monetization_model.as_deref(),
            Some("SUB_HIGH_TIER" | "SUB_MID_TIER")
        )
        || matches!(raw.access.as_deref(), Some("preview" | "blocked"));

    let created_at = raw
        .display_date
        .as_deref()
        .or(raw.created_at.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    Some(Track {
        id,
        title,
        artist,
        artist_id,
        artist_avatar_url,
        duration_ms,
        artwork_url,
        permalink_url: raw.permalink_url,
        is_go_plus,
        liked: force_liked || raw.user_favorite,
        created_at,
    })
}

pub(crate) fn map_playlists_from_dtos(items: Vec<(RawPlaylistDto, bool)>) -> Vec<Playlist> {
    let mut seen = HashSet::new();
    let mut playlists = Vec::new();
    for (raw, is_album) in items {
        let id = raw.resolved_id();
        if id == 0 || !seen.insert(id) {
            continue;
        }
        let creator_id = raw
            .user
            .as_ref()
            .and_then(|u| u.id)
            .or_else(|| {
                raw.user
                    .as_ref()
                    .and_then(|u| u.urn.as_deref())
                    .and_then(id_from_urn)
            })
            .or(raw.user_id.filter(|&id| id > 0));
        let is_album = is_album || raw.is_album_effective();
        let creator = raw
            .user
            .as_ref()
            .and_then(|u| u.username.as_deref())
            .map(normalize_nfc)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown".to_string());
        let first_art = raw
            .tracks
            .first()
            .and_then(|t| t.artwork_url.as_deref())
            .or_else(|| raw.user.as_ref().and_then(|u| u.avatar_url.as_deref()));
        let artwork_url = compact_artwork_url(raw.artwork_url.as_deref().or(first_art));
        let track_count = raw.track_count.unwrap_or(raw.tracks.len());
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

        let pl_title = raw
            .title
            .as_deref()
            .map(normalize_nfc)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Untitled playlist".to_string());

        playlists.push(Playlist {
            id,
            title: pl_title,
            creator,
            creator_id,
            is_album,
            permalink_url,
            artwork_url,
            track_count,
            tracks,
        });
    }
    playlists
}

impl SoundCloudClient {
    fn needs_hydration(track: &Track) -> bool {
        track.duration_ms == 0
            || (track.is_go_plus && track.duration_ms <= 30_500)
            || (29_500..=30_500).contains(&track.duration_ms)
    }

    fn apply_hydrated_track(target: &mut Track, hydrated: &Track) {
        if hydrated.duration_ms > target.duration_ms {
            target.duration_ms = hydrated.duration_ms;
        }
        if !hydrated.artist.is_empty() && hydrated.artist != "Unknown Artist" {
            target.artist = hydrated.artist.clone();
        }
        if target.artist_id.is_none() {
            target.artist_id = hydrated.artist_id;
        }
        if target.artwork_url.is_none() {
            target.artwork_url = hydrated.artwork_url.clone();
        }
        if target.permalink_url.is_none() {
            target.permalink_url = hydrated.permalink_url.clone();
        }
        if target.created_at.is_none() {
            target.created_at = hydrated.created_at.clone();
        }
        target.is_go_plus |= hydrated.is_go_plus;
    }

    /// Looks up full track metadata in batches of 50, a few batches at a time. The gateway knows
    /// what this listener's plan unlocks; public `api-v2` has richer artist credits.
    pub(crate) async fn fetch_tracks_by_ids(
        &self,
        ids: &[u64],
        prefer_gateway: bool,
    ) -> HashMap<u64, Track> {
        let use_gateway = prefer_gateway && self.has_oauth_session().await;
        let batches: Vec<String> = ids
            .chunks(50)
            .map(|chunk| chunk.iter().map(u64::to_string).collect::<Vec<_>>().join(","))
            .collect();
        stream::iter(batches)
            .map(|csv| async move {
                if use_gateway {
                    let path = format!("/tracks?ids={csv}");
                    if let Ok(items) = self
                        .gateway_request_json::<Vec<RawTrackDto>>(Method::GET, &path, None)
                        .await
                    {
                        return items;
                    }
                }
                let url = format!("{SC_API_V2}/tracks?ids={csv}&access=playable,preview,blocked");
                self.api_request_json::<Vec<RawTrackDto>>(Method::GET, &url)
                    .await
                    .unwrap_or_default()
            })
            .buffer_unordered(MAX_PARALLEL_BATCHES)
            .fold(HashMap::with_capacity(ids.len()), |mut found, items| async move {
                for raw in items {
                    let id = raw.resolved_id();
                    if let Some(track) = map_raw_track(raw, false) {
                        found.insert(id, track);
                    }
                }
                found
            })
            .await
    }

    /// Turns a mixed list of full and stub entries into tracks, keeping the original order.
    pub(crate) async fn complete_stub_tracks(&self, entries: Vec<RawTrackDto>) -> Vec<Track> {
        let ordered_ids: Vec<u64> = entries.iter().map(RawTrackDto::resolved_id).collect();
        let mut by_id: HashMap<u64, Track> = HashMap::with_capacity(ordered_ids.len());
        let mut missing_ids = Vec::new();
        for entry in entries {
            let id = entry.resolved_id();
            if let Some(track) = map_raw_track(entry, false) {
                by_id.insert(id, track);
            } else if id > 0 {
                missing_ids.push(id);
            }
        }
        by_id.extend(self.fetch_tracks_by_ids(&missing_ids, false).await);
        let mut tracks: Vec<Track> = ordered_ids
            .into_iter()
            .filter_map(|id| by_id.remove(&id))
            .collect();
        self.hydrate_stub_or_preview_tracks(&mut tracks).await;
        tracks
    }

    /// Enriches unhydrated OAuth catalog entries (which often report a 30s preview duration
    /// without `full_duration` or `publisher_metadata`) via SoundCloud `api-v2/tracks?ids=`.
    pub(crate) async fn hydrate_stub_or_preview_tracks(&self, tracks: &mut [Track]) {
        let mut seen = HashSet::new();
        let ids: Vec<u64> = tracks
            .iter()
            .filter(|t| Self::needs_hydration(t) && seen.insert(t.id))
            .map(|t| t.id)
            .collect();
        if ids.is_empty() {
            return;
        }

        let hydrated_map = self.fetch_tracks_by_ids(&ids, true).await;
        for t in tracks.iter_mut() {
            if let Some(h) = hydrated_map.get(&t.id) {
                Self::apply_hydrated_track(t, h);
            }
        }
    }

    pub async fn search_tracks(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<Track>, bool), String> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok((Vec::new(), false));
        }
        let encoded_q = urlencoding::encode(trimmed);
        let url = format!(
            "{SC_API_V2}/search/tracks?q={encoded_q}&limit={limit}&offset={offset}&access=playable,preview,blocked&linked_partitioning=1"
        );
        let resp: SearchTracksResponse = self.api_request_json(Method::GET, &url).await?;
        let has_more = resp.next_href.is_some();
        let tracks = resp
            .collection
            .into_iter()
            .filter_map(|raw| map_raw_track(raw, false))
            .collect();
        Ok((tracks, has_more))
    }

    /// One page of the listener's likes, newest first. `cursor` comes from the previous page.
    pub async fn fetch_likes(
        &self,
        cursor: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>), String> {
        if self.is_direct() {
            return self.direct_likes(cursor).await;
        }
        let page = cursor.and_then(|c| c.parse::<usize>().ok()).unwrap_or(0);
        let path = format!("/me/likes/tracks?limit=50&page={page}");
        let resp: GatewayPage<serde_json::Value> =
            self.gateway_request_json(Method::GET, &path, None).await?;
        let mut tracks: Vec<Track> = resp
            .collection
            .into_iter()
            .filter_map(parse_gateway_track_entry)
            .filter_map(|t| map_raw_track(t, true))
            .collect();
        self.hydrate_stub_or_preview_tracks(&mut tracks).await;
        Ok((tracks, resp.has_more.then(|| (page + 1).to_string())))
    }

    /// Ids of the listener's likes beyond the loaded page, so hearts are right everywhere.
    pub async fn fetch_liked_track_ids(&self) -> Result<HashSet<u64>, String> {
        if self.is_direct() {
            return self.direct_liked_track_ids().await;
        }
        let mut ids = HashSet::new();
        for page in 0..MAX_LIKED_ID_PAGES {
            let path = format!("/me/likes/tracks?limit=200&page={page}");
            let resp: GatewayPage<LikedIdDto> =
                match self.gateway_request_json(Method::GET, &path, None).await {
                    Ok(resp) => resp,
                    Err(e) if ids.is_empty() => return Err(e),
                    Err(_) => break,
                };
            ids.extend(
                resp.collection
                    .iter()
                    .map(LikedIdDto::resolved_id)
                    .filter(|&id| id > 0),
            );
            if !resp.has_more {
                break;
            }
        }
        Ok(ids)
    }

    pub async fn set_track_liked(&self, track_id: u64, liked: bool) -> Result<(), String> {
        if self.is_direct() {
            return self.direct_set_track_liked(track_id, liked).await;
        }
        let path = format!("/likes/tracks/soundcloud%3Atracks%3A{track_id}");
        let method = if liked { Method::POST } else { Method::DELETE };
        self.gateway_send_empty(method, &path).await
    }

    /// Saves or removes someone else's playlist or album.
    pub async fn set_playlist_liked(&self, playlist_id: u64, liked: bool) -> Result<(), String> {
        if self.is_direct() {
            return self.direct_set_playlist_liked(playlist_id, liked).await;
        }
        let path = format!("/likes/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
        let method = if liked { Method::POST } else { Method::DELETE };
        self.gateway_send_empty(method, &path)
            .await
            .map_err(playlist_write_err)
    }

    async fn fetch_gateway_playlists(&self, path: &str) -> Result<Vec<RawPlaylistDto>, String> {
        let mut out = Vec::new();
        for page in 0..MAX_PLAYLIST_PAGES {
            let url = format!("{path}?limit=50&page={page}");
            let resp: GatewayPage<serde_json::Value> =
                match self.gateway_request_json(Method::GET, &url, None).await {
                    Ok(resp) => resp,
                    Err(e) if page == 0 => return Err(e),
                    Err(_) => break,
                };
            out.extend(
                resp.collection
                    .into_iter()
                    .filter_map(parse_gateway_playlist_entry),
            );
            if !resp.has_more {
                break;
            }
        }
        Ok(out)
    }

    /// The listener's own and saved playlists.
    pub async fn fetch_playlists(&self) -> Result<Vec<Playlist>, String> {
        if self.is_direct() {
            return self.direct_playlists().await;
        }
        let (own, liked) = tokio::join!(
            self.fetch_gateway_playlists("/me/playlists"),
            self.fetch_gateway_playlists("/me/likes/playlists"),
        );
        let raw = match (own, liked) {
            (Err(e), Err(_)) => return Err(e),
            (own, liked) => own
                .unwrap_or_default()
                .into_iter()
                .chain(liked.unwrap_or_default())
                .map(|p| (p, false))
                .collect(),
        };
        Ok(map_playlists_from_dtos(raw))
    }

    /// Loads a playlist with every track from api-v2: one request plus stub lookups. Behind a
    /// gateway, private playlists are only visible through that gateway.
    pub async fn fetch_playlist_tracks(&self, playlist_id: u64) -> Result<Vec<Track>, String> {
        let url = format!(
            "{SC_API_V2}/playlists/{playlist_id}?representation=full&access=playable,preview,blocked"
        );
        let entries = match self.api_request_json::<RawPlaylistDto>(Method::GET, &url).await {
            Ok(raw) => raw.tracks,
            Err(public_err) => self
                .fetch_gateway_playlist_entries(playlist_id)
                .await
                .map_err(|_| public_err)?,
        };
        Ok(self.complete_stub_tracks(entries).await)
    }

    async fn fetch_gateway_playlist_entries(
        &self,
        playlist_id: u64,
    ) -> Result<Vec<RawTrackDto>, String> {
        let mut out: Vec<RawTrackDto> = Vec::new();
        let mut seen = HashSet::new();
        for page in 0..MAX_PLAYLIST_TRACK_PAGES {
            let path = format!(
                "/playlists/soundcloud%3Aplaylists%3A{playlist_id}/tracks?limit=50&page={page}"
            );
            let resp: GatewayPage<serde_json::Value> =
                self.gateway_request_json(Method::GET, &path, None).await?;
            let before = out.len();
            out.extend(
                resp.collection
                    .into_iter()
                    .filter_map(parse_gateway_track_entry)
                    .filter(|t| seen.insert(t.resolved_id())),
            );
            if !resp.has_more || out.len() == before {
                break;
            }
        }
        Ok(out)
    }

    /// Creates a playlist on SoundCloud. Not every gateway supports this.
    pub async fn create_soundcloud_playlist(
        &self,
        title: &str,
        sharing: &str,
        track_ids: &[u64],
    ) -> Result<Playlist, String> {
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Err("Playlist name cannot be empty".to_string());
        }
        let sharing = if sharing == "public" { "public" } else { "private" };
        if self.is_direct() {
            return self
                .direct_create_playlist(clean_title, sharing, track_ids)
                .await;
        }
        let track_urns: Vec<serde_json::Value> = track_ids
            .iter()
            .map(|id| serde_json::json!({ "urn": format!("soundcloud:tracks:{id}") }))
            .collect();
        let body = serde_json::json!({
            "playlist": {
                "title": clean_title,
                "sharing": sharing,
                "tracks": track_urns,
            }
        });
        let resp: SinglePlaylistResponse = self
            .gateway_request_json(Method::POST, "/playlists", Some(body))
            .await
            .map_err(playlist_write_err)?;
        map_playlists_from_dtos(vec![(resp.into_raw(), false)])
            .into_iter()
            .next()
            .ok_or_else(|| "SoundCloud returned an empty playlist response".to_string())
    }

    /// Changes the track list of an owned playlist.
    pub async fn edit_playlist_tracks(
        &self,
        playlist_id: u64,
        edit: &PlaylistEdit,
    ) -> Result<(), String> {
        if self.is_direct() {
            return self.direct_edit_playlist_tracks(playlist_id, edit).await;
        }
        let path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}/tracks");
        self.gateway_send(Method::POST, &path, Some(&edit.body()))
            .await
            .map(|_| ())
            .map_err(playlist_write_err)
    }

    pub async fn rename_soundcloud_playlist(
        &self,
        playlist_id: u64,
        new_title: &str,
    ) -> Result<(), String> {
        let clean = new_title.trim();
        if clean.is_empty() {
            return Err("Playlist name cannot be empty".to_string());
        }
        let body = serde_json::json!({ "playlist": { "title": clean } });
        if self.is_direct() {
            return self.direct_update_playlist(playlist_id, &body).await;
        }
        let path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
        self.gateway_send(Method::PUT, &path, Some(&body))
            .await
            .map(|_| ())
            .map_err(playlist_write_err)
    }

    pub async fn delete_soundcloud_playlist(&self, playlist_id: u64) -> Result<(), String> {
        if self.is_direct() {
            return self.direct_delete_playlist(playlist_id).await;
        }
        let path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
        self.gateway_send_empty(Method::DELETE, &path)
            .await
            .map_err(playlist_write_err)
    }

    /// Toggles one track inside an owned playlist. The full list is loaded first if needed, to know
    /// whether the track is already there; only that track is sent, so nothing else can be lost.
    pub async fn toggle_track_in_cloud_playlist(
        &self,
        playlist_id: u64,
        cached_tracks: Vec<Track>,
        expected_count: usize,
        track: Track,
    ) -> Result<(Vec<Track>, bool), String> {
        let mut tracks = if cached_tracks.len() >= expected_count && (expected_count == 0 || !cached_tracks.is_empty()) {
            cached_tracks
        } else {
            self.fetch_playlist_tracks(playlist_id).await?
        };
        let position = tracks.iter().position(|t| t.id == track.id);
        let edit = match position {
            Some(_) => PlaylistEdit::Remove(track.id),
            None => PlaylistEdit::Add(track.id),
        };
        self.edit_playlist_tracks(playlist_id, &edit).await?;
        match position {
            Some(pos) => drop(tracks.remove(pos)),
            None => tracks.push(track),
        }
        Ok((tracks, position.is_none()))
    }
}

/// One change to an owned playlist, in the form the gateway's `/playlists/{urn}/tracks` takes.
#[derive(Debug, Clone, PartialEq)]
pub enum PlaylistEdit {
    Add(u64),
    Remove(u64),
    /// The complete list in its new order.
    Order(Vec<u64>),
}

impl PlaylistEdit {
    fn body(&self) -> serde_json::Value {
        let urn = |id: &u64| format!("soundcloud:tracks:{id}");
        match self {
            Self::Add(id) => serde_json::json!({ "add": urn(id) }),
            Self::Remove(id) => serde_json::json!({ "remove": urn(id) }),
            Self::Order(ids) => {
                serde_json::json!({ "order": ids.iter().map(urn).collect::<Vec<_>>() })
            }
        }
    }

    /// The whole list after this change. Tracks missing from a new order are kept at the end:
    /// the app does not see every track that is in the playlist.
    pub(crate) fn apply(&self, current: &[u64]) -> Vec<u64> {
        let mut ids = current.to_vec();
        match self {
            Self::Add(id) if ids.contains(id) => {}
            Self::Add(id) => ids.push(*id),
            Self::Remove(id) => ids.retain(|other| other != id),
            Self::Order(order) => {
                ids.retain(|id| !order.contains(id));
                ids.splice(0..0, order.iter().copied());
            }
        }
        ids
    }
}

/// Not every gateway has playlist write routes; the UI turns this into a readable hint.
pub const PLAYLIST_WRITE_UNSUPPORTED: &str = "Playlist editing is not supported by this gateway";
pub const PLAYLIST_WRITE_CAPTCHA: &str = "SoundCloud asked for a CAPTCHA";

fn playlist_write_err(err: String) -> String {
    if err.starts_with("HTTP 404") || err.starts_with("HTTP 405") {
        PLAYLIST_WRITE_UNSUPPORTED.to_string()
    } else {
        err
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_artwork_url_rewrites_large_variants_to_200px() {
        assert_eq!(
            compact_artwork_url(Some(
                "https://i1.sndcdn.com/artworks-0001-t500x500.jpg"
            ))
            .as_deref(),
            Some("https://i1.sndcdn.com/artworks-0001-t200x200.jpg")
        );
        assert_eq!(
            compact_artwork_url(Some("https://i1.sndcdn.com/avatars-0001-large.png")).as_deref(),
            Some("https://i1.sndcdn.com/avatars-0001-t200x200.png")
        );
        assert_eq!(compact_artwork_url(Some("")), None);
    }

    #[test]
    fn normalize_nfc_composes_vietnamese_diacritics() {
        let nfd = "  Gỡ choa\u{0301}ng ca\u{0301} đâ\u{0300}u - NGHE\u{0300}O THÌ  ";
        assert_eq!(normalize_nfc(nfd), "Gỡ choáng cá đầu - NGHÈO THÌ");
    }

    #[test]
    fn oauth_preview_and_blocked_access_flags_mark_track_as_go_plus() {
        let preview_dto: RawTrackDto = serde_json::from_str(
            r#"{"id": 91, "title": "Go+ Song", "duration": 30000, "access": "preview"}"#,
        )
        .expect("preview track");
        let blocked_dto: RawTrackDto = serde_json::from_str(
            r#"{"id": 92, "title": "Blocked Song", "duration": 30000, "access": "blocked"}"#,
        )
        .expect("blocked track");

        assert!(map_raw_track(preview_dto, false).unwrap().is_go_plus);
        assert!(map_raw_track(blocked_dto, false).unwrap().is_go_plus);
    }

    #[test]
    fn playlist_dto_resolves_urn_id_and_share_url() {
        let dto: RawPlaylistDto = serde_json::from_str(
            r#"{
                "urn": "soundcloud:playlists:778899",
                "title": "Late Night Cloud",
                "is_album": true,
                "user_id": 42,
                "permalink_url": "https://soundcloud.com/dj/sets/late-night-cloud",
                "user": {"username": "DJ"}
            }"#,
        )
        .expect("urn playlist");
        let pls = map_playlists_from_dtos(vec![(dto, false)]);
        assert_eq!(pls.len(), 1);
        assert_eq!(pls[0].id, 778899);
        assert_eq!(pls[0].creator_id, Some(42));
        assert!(pls[0].is_album);
        assert_eq!(
            pls[0].share_url().as_deref(),
            Some("https://soundcloud.com/dj/sets/late-night-cloud")
        );
    }

    #[test]
    fn playlist_edits_never_lose_tracks_the_app_cannot_see() {
        let current = [1, 2, 99, 3];
        assert_eq!(PlaylistEdit::Add(4).apply(&current), [1, 2, 99, 3, 4]);
        assert_eq!(PlaylistEdit::Add(2).apply(&current), current);
        assert_eq!(PlaylistEdit::Remove(2).apply(&current), [1, 99, 3]);
        assert_eq!(
            PlaylistEdit::Order(vec![3, 1, 2]).apply(&current),
            [3, 1, 2, 99]
        );
        // One of two copies removed: the order decides which one stays.
        assert_eq!(PlaylistEdit::Order(vec![2, 1]).apply(&[1, 2, 1]), [2, 1]);
    }

    #[test]
    fn gateway_track_parser_handles_null_user_favorite_urn_only_and_wrapped_entries() {
        let wrapped = serde_json::json!({
            "track": {
                "urn": "soundcloud:tracks:998877",
                "title": "OAuth Wrapped Track",
                "duration": 210000,
                "user_favorite": null,
                "user": { "urn": "soundcloud:users:55", "username": "Producer" }
            }
        });
        let raw = parse_gateway_track_entry(wrapped).expect("wrapped entry");
        let track = map_raw_track(raw, true).expect("mapped track");
        assert_eq!(track.id, 998877);
        assert_eq!(track.artist_id, Some(55));
        assert!(track.liked);

        let direct = serde_json::json!({
            "id": 112233,
            "title": "Direct OAuth Track",
            "duration": 180000,
            "user_favorite": null,
            "user": { "id": 77, "username": "Artist" }
        });
        let raw2 = parse_gateway_track_entry(direct).expect("direct entry");
        let track2 = map_raw_track(raw2, false).expect("mapped direct");
        assert_eq!(track2.id, 112233);
        assert!(!track2.liked);
    }

    #[test]
    fn liked_id_page_reads_direct_wrapped_and_null_shapes() {
        let page: GatewayPage<LikedIdDto> = serde_json::from_str(
            r#"{"collection":[{"id":5,"title":"x"},{"urn":"soundcloud:tracks:6"},
                {"track":{"id":null,"urn":"soundcloud:tracks:7"}}],"page":0,"has_more":true}"#,
        )
        .expect("page");
        let ids: Vec<u64> = page.collection.iter().map(LikedIdDto::resolved_id).collect();
        assert_eq!(ids, vec![5, 6, 7]);
        assert!(page.has_more);

        let empty: GatewayPage<LikedIdDto> =
            serde_json::from_str(r#"{"collection":null}"#).expect("null page");
        assert!(empty.collection.is_empty() && !empty.has_more);
    }

    #[test]
    fn playlist_edits_send_only_what_changed() {
        assert_eq!(
            PlaylistEdit::Add(5).body(),
            serde_json::json!({ "add": "soundcloud:tracks:5" })
        );
        assert_eq!(
            PlaylistEdit::Remove(5).body(),
            serde_json::json!({ "remove": "soundcloud:tracks:5" })
        );
        assert_eq!(
            PlaylistEdit::Order(vec![2, 1]).body(),
            serde_json::json!({ "order": ["soundcloud:tracks:2", "soundcloud:tracks:1"] })
        );
    }

    #[test]
    fn missing_playlist_routes_become_a_clear_error() {
        assert_eq!(
            playlist_write_err("HTTP 404 Not Found: 404 page not found".to_string()),
            PLAYLIST_WRITE_UNSUPPORTED
        );
        let other = "HTTP 502 Bad Gateway: SoundCloud returned HTTP 404".to_string();
        assert_eq!(playlist_write_err(other.clone()), other);
    }
}
