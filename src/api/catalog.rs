use std::collections::{HashMap, HashSet};

use reqwest::Method;
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;

use crate::api::{SoundCloudClient, SC_API_V2};
use crate::models::{Playlist, Track};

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
    pub id: u64,
    pub urn: Option<String>,
    pub title: Option<String>,
    pub duration: Option<u64>,
    pub full_duration: Option<u64>,
    pub artwork_url: Option<String>,
    pub permalink_url: Option<String>,
    pub track_authorization: Option<String>,
    pub policy: Option<String>,
    pub monetization_model: Option<String>,
    pub access: Option<String>,
    pub created_at: Option<String>,
    pub display_date: Option<String>,
    #[serde(default)]
    pub user_favorite: bool,
    pub publisher_metadata: Option<RawPublisherMetaDto>,
    pub user: Option<RawUserDto>,
}

#[derive(Debug, Deserialize)]
struct SearchTracksResponse {
    #[serde(default)]
    collection: Vec<RawTrackDto>,
    next_href: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LikeItemDto {
    track: Option<RawTrackDto>,
}

#[derive(Debug, Deserialize)]
struct TrackLikesResponse {
    #[serde(default)]
    collection: Vec<LikeItemDto>,
    next_href: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum PagedTrackEntryDto {
    Wrapped { track: RawTrackDto },
    Direct(RawTrackDto),
}

impl PagedTrackEntryDto {
    fn into_raw(self) -> RawTrackDto {
        match self {
            Self::Wrapped { track } | Self::Direct(track) => track,
        }
    }
}

#[derive(Debug, Deserialize)]
struct PagedTrackPageResponse {
    #[serde(default)]
    collection: Vec<PagedTrackEntryDto>,
    #[serde(default)]
    page: usize,
    #[serde(default)]
    has_more: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum PagedPlaylistEntryDto {
    Wrapped { playlist: RawPlaylistDto },
    Direct(RawPlaylistDto),
}

impl PagedPlaylistEntryDto {
    fn into_raw(self) -> RawPlaylistDto {
        match self {
            Self::Wrapped { playlist } | Self::Direct(playlist) => playlist,
        }
    }
}

#[derive(Debug, Deserialize)]
struct PagedPlaylistPageResponse {
    #[serde(default)]
    collection: Vec<PagedPlaylistEntryDto>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawPlaylistDto {
    #[serde(default)]
    pub id: u64,
    pub urn: Option<String>,
    pub title: Option<String>,
    pub permalink_url: Option<String>,
    pub artwork_url: Option<String>,
    pub track_count: Option<usize>,
    pub user: Option<RawUserDto>,
    #[serde(default)]
    pub tracks: Vec<RawTrackDto>,
}

impl RawPlaylistDto {
    pub(crate) fn resolved_id(&self) -> u64 {
        if self.id > 0 {
            return self.id;
        }
        self.urn
            .as_deref()
            .and_then(|u| u.rsplit(':').next())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
    }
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
            Self::Wrapped { playlist } | Self::Direct(playlist) => playlist,
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct PlaylistsResponse {
    #[serde(default)]
    pub collection: Vec<RawPlaylistDto>,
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
            .and_then(|urn| urn.rsplit(':').next())
            .and_then(|s| s.parse::<u64>().ok())
    });
    let artist_urn = raw
        .user
        .as_ref()
        .and_then(|u| u.urn.clone())
        .or_else(|| artist_id.map(|id| format!("soundcloud:users:{id}")));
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
        id: raw.id,
        urn: raw
            .urn
            .unwrap_or_else(|| format!("soundcloud:tracks:{}", raw.id)),
        title,
        artist,
        artist_id,
        artist_urn,
        artist_avatar_url,
        duration_ms,
        artwork_url,
        permalink_url: raw.permalink_url,
        track_authorization: raw.track_authorization,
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
        let creator_id = raw.user.as_ref().and_then(|u| u.id).or_else(|| {
            raw.user
                .as_ref()
                .and_then(|u| u.urn.as_deref())
                .and_then(|urn| urn.rsplit(':').next())
                .and_then(|s| s.parse::<u64>().ok())
        });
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
            is_local: false,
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
            target.artist_urn = hydrated.artist_urn.clone();
        }
        if target.artwork_url.is_none() {
            target.artwork_url = hydrated.artwork_url.clone();
        }
        if target.permalink_url.is_none() {
            target.permalink_url = hydrated.permalink_url.clone();
        }
        if target.track_authorization.is_none() {
            target.track_authorization = hydrated.track_authorization.clone();
        }
        if target.created_at.is_none() {
            target.created_at = hydrated.created_at.clone();
        }
        target.is_go_plus |= hydrated.is_go_plus;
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

        let mut hydrated_map: HashMap<u64, Track> = HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(50) {
            let ids_csv = chunk
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let batch_url =
                format!("{SC_API_V2}/tracks?ids={ids_csv}&access=playable,preview,blocked");
            if let Ok(items) = self
                .api_request_json::<Vec<RawTrackDto>>(Method::GET, &batch_url)
                .await
            {
                for raw in items {
                    let id = raw.id;
                    if let Some(track) = map_raw_track(raw, false) {
                        hydrated_map.insert(id, track);
                    }
                }
            }
        }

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

    pub async fn fetch_likes(
        &self,
        user_id: u64,
        next_href: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>), String> {
        if !self.has_direct_token().await && self.current_session_id().await.is_some() {
            let page = next_href
                .and_then(|h| h.strip_prefix("scnative_page:"))
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let path = format!("/me/likes/tracks?limit=50&page={page}");
            let resp: PagedTrackPageResponse =
                self.scnative_request_json(Method::GET, &path, None).await?;
            let mut tracks: Vec<Track> = resp
                .collection
                .into_iter()
                .filter_map(|item| map_raw_track(item.into_raw(), true))
                .collect();
            self.hydrate_stub_or_preview_tracks(&mut tracks).await;
            let next = resp
                .has_more
                .then(|| format!("scnative_page:{}", resp.page + 1));
            return Ok((tracks, next));
        }

        let url = match next_href {
            Some(next) if !next.is_empty() => next.to_string(),
            _ => format!(
                "{SC_API_V2}/users/{user_id}/track_likes?limit=50&access=playable,preview,blocked&linked_partitioning=1"
            ),
        };
        let resp: TrackLikesResponse = self.api_request_json(Method::GET, &url).await?;
        let tracks = resp
            .collection
            .into_iter()
            .filter_map(|item| item.track.and_then(|t| map_raw_track(t, true)))
            .collect();
        Ok((tracks, resp.next_href))
    }

    pub async fn set_track_liked(
        &self,
        user_id: u64,
        track_id: u64,
        liked: bool,
    ) -> Result<(), String> {
        if self.has_direct_token().await {
            let url = format!("{SC_API_V2}/users/{user_id}/track_likes/{track_id}");
            let method = if liked { Method::PUT } else { Method::DELETE };
            return self.api_send_empty(method, &url).await;
        }
        if self.current_session_id().await.is_some() {
            let path = format!("/likes/tracks/soundcloud%3Atracks%3A{track_id}");
            let method = if liked { Method::POST } else { Method::DELETE };
            return self.scnative_send_empty(method, &path).await;
        }
        Err("Sign in to like tracks".to_string())
    }

    pub async fn fetch_playlists(&self, user_id: u64) -> Result<Vec<Playlist>, String> {
        if !self.has_direct_token().await && self.current_session_id().await.is_some() {
            let (own, liked) = tokio::join!(
                self.scnative_request_json::<PagedPlaylistPageResponse>(
                    Method::GET,
                    "/me/playlists?limit=50&page=0",
                    None,
                ),
                self.scnative_request_json::<PagedPlaylistPageResponse>(
                    Method::GET,
                    "/me/likes/playlists?limit=50&page=0",
                    None,
                ),
            );
            let mut items = Vec::new();
            if let Ok(r) = own {
                items.extend(r.collection.into_iter().map(|p| (p.into_raw(), false)));
            }
            if let Ok(r) = liked {
                items.extend(r.collection.into_iter().map(|p| (p.into_raw(), false)));
            }
            if !items.is_empty() {
                let mut pls = map_playlists_from_dtos(items);
                for pl in &mut pls {
                    if !pl.tracks.is_empty() && pl.tracks.len() <= 50 {
                        self.hydrate_stub_or_preview_tracks(&mut pl.tracks).await;
                    }
                }
                return Ok(pls);
            }
        }

        let url = format!(
            "{SC_API_V2}/users/{user_id}/playlists/liked_and_owned?limit=50&linked_partitioning=1"
        );
        let resp = match self
            .api_request_json::<PlaylistsResponse>(Method::GET, &url)
            .await
        {
            Ok(r) => r,
            Err(_) => {
                let fallback = format!(
                    "{SC_API_V2}/users/{user_id}/playlists_without_albums?limit=50&linked_partitioning=1"
                );
                self.api_request_json(Method::GET, &fallback).await?
            }
        };

        Ok(map_playlists_from_dtos(
            resp.collection.into_iter().map(|p| (p, false)).collect(),
        ))
    }

    /// Loads a playlist and batch-hydrates SoundCloud stub tracks (`/tracks?ids=...`)
    /// because api-v2 only includes full metadata for the first ~5 tracks.
    /// Falls back to the authenticated OAuth gateway for private playlists when needed.
    pub async fn fetch_playlist_tracks(&self, playlist_id: u64) -> Result<Vec<Track>, String> {
        let url = format!("{SC_API_V2}/playlists/{playlist_id}?representation=full&access=playable,preview,blocked");
        let raw: RawPlaylistDto = match self.api_request_json::<RawPlaylistDto>(Method::GET, &url).await {
            Ok(r) => r,
            Err(first_err) if !self.has_direct_token().await && self.current_session_id().await.is_some() => {
                let urn_path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
                let id_path = format!("/playlists/{playlist_id}");
                match self
                    .scnative_request_json::<SinglePlaylistResponse>(Method::GET, &urn_path, None)
                    .await
                {
                    Ok(r) => r.into_raw(),
                    Err(_) => self
                        .scnative_request_json::<SinglePlaylistResponse>(Method::GET, &id_path, None)
                        .await
                        .map(SinglePlaylistResponse::into_raw)
                        .map_err(|_| first_err)?,
                }
            }
            Err(e) => return Err(e),
        };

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
            let batch_url = format!("{SC_API_V2}/tracks?ids={ids_csv}&access=playable,preview,blocked");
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

    fn format_cloud_playlist_write_err(&self, err: String) -> String {
        if err.contains("404") || err.contains("405") {
            "Sign out and sign in again in Settings to enable cloud playlist editing".to_string()
        } else {
            err
        }
    }

    /// Creates a cloud SoundCloud playlist via `api-v2` (direct token) or OAuth gateway.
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

        if self.has_direct_token().await {
            let body = serde_json::json!({
                "playlist": {
                    "title": clean_title,
                    "sharing": sharing,
                    "tracks": track_ids,
                }
            });
            let url = format!("{SC_API_V2}/playlists");
            let raw: RawPlaylistDto = self
                .api_request_json_with_body(Method::POST, &url, &body)
                .await?;
            return map_playlists_from_dtos(vec![(raw, false)])
                .into_iter()
                .next()
                .ok_or_else(|| "SoundCloud returned an empty playlist response".to_string());
        }

        if self.current_session_id().await.is_some() {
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
                .scnative_request_json(Method::POST, "/playlists", Some(body))
                .await
                .map_err(|e| self.format_cloud_playlist_write_err(e))?;
            return map_playlists_from_dtos(vec![(resp.into_raw(), false)])
                .into_iter()
                .next()
                .ok_or_else(|| "SoundCloud returned an empty playlist response".to_string());
        }

        Err("Sign in to create SoundCloud playlists".to_string())
    }

    /// Replaces the track list of an owned cloud SoundCloud playlist (direct token or OAuth gateway).
    pub async fn update_soundcloud_playlist_tracks(
        &self,
        playlist_id: u64,
        track_ids: &[u64],
    ) -> Result<(), String> {
        if self.has_direct_token().await {
            let body = serde_json::json!({
                "playlist": {
                    "tracks": track_ids,
                }
            });
            let url = format!("{SC_API_V2}/playlists/{playlist_id}");
            let _: serde_json::Value = self
                .api_request_json_with_body(Method::PUT, &url, &body)
                .await?;
            return Ok(());
        }

        if self.current_session_id().await.is_some() {
            let track_urns: Vec<serde_json::Value> = track_ids
                .iter()
                .map(|id| serde_json::json!({ "urn": format!("soundcloud:tracks:{id}") }))
                .collect();
            let body = serde_json::json!({
                "playlist": {
                    "tracks": track_urns,
                }
            });
            let urn_path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
            let res = self
                .scnative_request_json::<serde_json::Value>(Method::PUT, &urn_path, Some(body.clone()))
                .await;
            if res.is_ok() {
                return Ok(());
            }
            let id_path = format!("/playlists/{playlist_id}");
            self.scnative_request_json::<serde_json::Value>(Method::PUT, &id_path, Some(body))
                .await
                .map(|_| ())
                .map_err(|e| self.format_cloud_playlist_write_err(e))?;
            return Ok(());
        }

        Err("Sign in to edit SoundCloud playlists".to_string())
    }

    /// Renames an owned cloud SoundCloud playlist (direct token or OAuth gateway).
    pub async fn rename_soundcloud_playlist(
        &self,
        playlist_id: u64,
        new_title: &str,
    ) -> Result<(), String> {
        let clean = new_title.trim();
        if clean.is_empty() {
            return Err("Playlist name cannot be empty".to_string());
        }
        let body = serde_json::json!({
            "playlist": {
                "title": clean,
            }
        });
        if self.has_direct_token().await {
            let url = format!("{SC_API_V2}/playlists/{playlist_id}");
            let _: serde_json::Value = self
                .api_request_json_with_body(Method::PUT, &url, &body)
                .await?;
            return Ok(());
        }
        if self.current_session_id().await.is_some() {
            let urn_path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
            if self
                .scnative_request_json::<serde_json::Value>(Method::PUT, &urn_path, Some(body.clone()))
                .await
                .is_ok()
            {
                return Ok(());
            }
            let id_path = format!("/playlists/{playlist_id}");
            self.scnative_request_json::<serde_json::Value>(Method::PUT, &id_path, Some(body))
                .await
                .map(|_| ())
                .map_err(|e| self.format_cloud_playlist_write_err(e))?;
            return Ok(());
        }
        Err("Sign in to rename SoundCloud playlists".to_string())
    }

    /// Deletes an owned cloud SoundCloud playlist (direct token or OAuth gateway).
    pub async fn delete_soundcloud_playlist(&self, playlist_id: u64) -> Result<(), String> {
        if self.has_direct_token().await {
            let url = format!("{SC_API_V2}/playlists/{playlist_id}");
            return self.api_send_empty(Method::DELETE, &url).await;
        }
        if self.current_session_id().await.is_some() {
            let urn_path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
            if self.scnative_send_empty(Method::DELETE, &urn_path).await.is_ok() {
                return Ok(());
            }
            let id_path = format!("/playlists/{playlist_id}");
            return self
                .scnative_send_empty(Method::DELETE, &id_path)
                .await
                .map_err(|e| self.format_cloud_playlist_write_err(e));
        }
        Err("Sign in to delete SoundCloud playlists".to_string())
    }

    /// Safely toggles a track inside an owned cloud playlist by hydrating the full tracklist
    /// first if needed, ensuring we never truncate unloaded stub tracks.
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
        let added = if let Some(pos) = tracks.iter().position(|t| t.id == track.id) {
            tracks.remove(pos);
            false
        } else {
            tracks.push(track);
            true
        };
        let ids: Vec<u64> = tracks.iter().map(|t| t.id).collect();
        self.update_soundcloud_playlist_tracks(playlist_id, &ids)
            .await?;
        Ok((tracks, added))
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
    fn paged_oauth_dtos_deserialize_direct_and_wrapped_entries() {
        let tracks_json = r#"{
            "collection": [
                {"id": 1, "title": "Direct Track"},
                {"created_at": "2026-01-01", "track": {"id": 2, "title": "Wrapped Track"}}
            ],
            "page": 0,
            "has_more": true
        }"#;
        let parsed_tracks: PagedTrackPageResponse =
            serde_json::from_str(tracks_json).expect("paged tracks");
        assert_eq!(parsed_tracks.collection.len(), 2);
        let mut items = parsed_tracks.collection.into_iter();
        assert_eq!(items.next().unwrap().into_raw().id, 1);
        assert_eq!(items.next().unwrap().into_raw().id, 2);

        let pls_json = r#"{
            "collection": [
                {"id": 10, "title": "Direct Playlist"},
                {"created_at": "2026-01-01", "playlist": {"id": 20, "title": "Wrapped Playlist"}}
            ]
        }"#;
        let parsed_pls: PagedPlaylistPageResponse =
            serde_json::from_str(pls_json).expect("paged playlists");
        assert_eq!(parsed_pls.collection.len(), 2);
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
                "permalink_url": "https://soundcloud.com/dj/sets/late-night-cloud",
                "user": {"urn": "soundcloud:users:42", "username": "DJ"}
            }"#,
        )
        .expect("urn playlist");
        let pls = map_playlists_from_dtos(vec![(dto, false)]);
        assert_eq!(pls.len(), 1);
        assert_eq!(pls[0].id, 778899);
        assert_eq!(pls[0].creator_id, Some(42));
        assert_eq!(
            pls[0].share_url().as_deref(),
            Some("https://soundcloud.com/dj/sets/late-night-cloud")
        );
    }
}
