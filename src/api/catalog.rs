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
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<RawTrackDto>,
    next_href: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LikeItemDto {
    track: Option<RawTrackDto>,
}

#[derive(Debug, Deserialize)]
struct TrackLikesResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<LikeItemDto>,
    next_href: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TrackLikeIdsResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<u64>,
    next_href: Option<String>,
}

pub const MAX_LIKED_TRACK_IDS: usize = 20_000;

fn parse_liked_ids_page(
    out: &mut HashSet<u64>,
    resp: TrackLikeIdsResponse,
    cap: usize,
) -> Option<String> {
    for id in resp.collection {
        if out.len() >= cap {
            return None;
        }
        if id > 0 {
            out.insert(id);
        }
    }
    if out.len() >= cap {
        None
    } else {
        resp.next_href.filter(|h| !h.trim().is_empty())
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawPlaylistDto {
    #[serde(default)]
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
        self.urn
            .as_deref()
            .and_then(|u| u.rsplit(':').next())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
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
    pub next_href: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GatewayPagedTracksResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<RawTrackDto>,
    #[serde(default)]
    page: usize,
    #[serde(default)]
    has_more: bool,
}

#[derive(Debug, Deserialize)]
struct GatewayPagedPlaylistsResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<RawPlaylistDto>,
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
        let creator_id = raw
            .user
            .as_ref()
            .and_then(|u| u.id)
            .or_else(|| {
                raw.user
                    .as_ref()
                    .and_then(|u| u.urn.as_deref())
                    .and_then(|urn| urn.rsplit(':').next())
                    .and_then(|s| s.parse::<u64>().ok())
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
        let use_gateway = !self.has_direct_token().await && self.has_oauth_session().await;
        for chunk in ids.chunks(50) {
            let ids_csv = chunk
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let batch_res = if use_gateway {
                let gw_path = format!("/tracks?ids={ids_csv}");
                match self
                    .gateway_request_json::<Vec<RawTrackDto>>(Method::GET, &gw_path, None)
                    .await
                {
                    Ok(items) => Ok(items),
                    Err(_) => {
                        let batch_url = format!(
                            "{SC_API_V2}/tracks?ids={ids_csv}&access=playable,preview,blocked"
                        );
                        self.api_request_json::<Vec<RawTrackDto>>(Method::GET, &batch_url)
                            .await
                    }
                }
            } else {
                let batch_url =
                    format!("{SC_API_V2}/tracks?ids={ids_csv}&access=playable,preview,blocked");
                self.api_request_json::<Vec<RawTrackDto>>(Method::GET, &batch_url)
                    .await
            };
            if let Ok(items) = batch_res {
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
        if !self.has_direct_token().await && self.has_oauth_session().await {
            let page = next_href
                .and_then(|h| h.strip_prefix("gw_likes_page:"))
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let path = format!("/me/likes/tracks?limit=50&page={page}");
            let resp: GatewayPagedTracksResponse =
                self.gateway_request_json(Method::GET, &path, None).await?;
            let mut tracks: Vec<Track> = resp
                .collection
                .into_iter()
                .filter_map(|t| map_raw_track(t, true))
                .collect();
            self.hydrate_stub_or_preview_tracks(&mut tracks).await;
            let next = resp
                .has_more
                .then(|| format!("gw_likes_page:{}", resp.page + 1));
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

    pub async fn fetch_liked_track_ids(&self) -> Result<HashSet<u64>, String> {
        if !self.has_direct_token().await {
            return Ok(HashSet::new());
        }
        let mut ids = HashSet::new();
        let mut next_url = Some(format!(
            "{SC_API_V2}/me/track_likes/ids?limit=5000&linked_partitioning=1"
        ));
        let mut pages = 0usize;
        while let Some(url) = next_url {
            if pages >= 6 || ids.len() >= MAX_LIKED_TRACK_IDS {
                break;
            }
            let resp: TrackLikeIdsResponse = self.api_request_json(Method::GET, &url).await?;
            next_url = parse_liked_ids_page(&mut ids, resp, MAX_LIKED_TRACK_IDS);
            pages += 1;
        }
        Ok(ids)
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
        if self.has_oauth_session().await {
            let path = format!("/likes/tracks/soundcloud%3Atracks%3A{track_id}");
            let method = if liked { Method::POST } else { Method::DELETE };
            return self.gateway_send_empty(method, &path).await;
        }
        Err("Sign in to like tracks".to_string())
    }

    /// Likes or unlikes another user's SoundCloud playlist/album so it syncs natively into
    /// `/users/{user_id}/playlists/liked_and_owned` without cloning via `POST /playlists`.
    pub async fn set_playlist_liked(
        &self,
        user_id: u64,
        playlist_id: u64,
        liked: bool,
    ) -> Result<(), String> {
        if self.has_direct_token().await {
            let url = format!("{SC_API_V2}/users/{user_id}/playlist_likes/{playlist_id}");
            let method = if liked { Method::PUT } else { Method::DELETE };
            return self.api_send_empty(method, &url).await;
        }
        if self.has_oauth_session().await {
            let path = format!("/likes/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
            let method = if liked { Method::POST } else { Method::DELETE };
            return self.gateway_send_empty(method, &path).await.map_err(|e| {
                if e.contains("404") {
                    "Saving playlists via this OAuth gateway is not supported; use direct cookie mode to save third-party playlists".to_string()
                } else {
                    e
                }
            });
        }
        Err("Sign in to save playlists".to_string())
    }

    pub async fn fetch_playlists(&self, user_id: u64) -> Result<Vec<Playlist>, String> {
        if !self.has_direct_token().await && self.has_oauth_session().await {
            let (own, liked) = tokio::join!(
                self.gateway_request_json::<GatewayPagedPlaylistsResponse>(
                    Method::GET,
                    "/me/playlists?limit=50&page=0",
                    None,
                ),
                self.gateway_request_json::<GatewayPagedPlaylistsResponse>(
                    Method::GET,
                    "/me/likes/playlists?limit=50&page=0",
                    None,
                ),
            );
            let mut combined: Vec<(RawPlaylistDto, bool)> = Vec::new();
            let mut last_err: Option<String> = None;
            match own {
                Ok(r) => combined.extend(r.collection.into_iter().map(|p| (p, false))),
                Err(e) => last_err = Some(e),
            }
            match liked {
                Ok(r) => combined.extend(r.collection.into_iter().map(|p| (p, false))),
                Err(e) => {
                    if last_err.is_none() {
                        last_err = Some(e);
                    }
                }
            }
            if combined.is_empty() {
                if let Some(err) = last_err {
                    return Err(err);
                }
            }
            return Ok(map_playlists_from_dtos(combined));
        }

        const MAX_PLAYLIST_PAGES: usize = 4;
        const MAX_PLAYLISTS: usize = 200;

        let url = format!(
            "{SC_API_V2}/users/{user_id}/playlists/liked_and_owned?limit=50&linked_partitioning=1"
        );
        let first = match self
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

        let mut raw_items: Vec<(RawPlaylistDto, bool)> =
            first.collection.into_iter().map(|p| (p, false)).collect();
        let mut next_href = first.next_href.filter(|h| !h.trim().is_empty());
        let mut pages = 1usize;

        while let Some(next_url) = next_href {
            if pages >= MAX_PLAYLIST_PAGES || raw_items.len() >= MAX_PLAYLISTS {
                break;
            }
            let Ok(page) = self
                .api_request_json::<PlaylistsResponse>(Method::GET, &next_url)
                .await
            else {
                break;
            };
            if page.collection.is_empty() {
                break;
            }
            for p in page.collection {
                if raw_items.len() >= MAX_PLAYLISTS {
                    break;
                }
                raw_items.push((p, false));
            }
            next_href = page.next_href.filter(|h| !h.trim().is_empty());
            pages += 1;
        }

        Ok(map_playlists_from_dtos(raw_items))
    }

    /// Loads a playlist and batch-hydrates SoundCloud stub tracks (`/tracks?ids=...`)
    /// because api-v2 only includes full metadata for the first ~5 tracks.
    pub async fn fetch_playlist_tracks(&self, playlist_id: u64) -> Result<Vec<Track>, String> {
        let url = format!(
            "{SC_API_V2}/playlists/{playlist_id}?representation=full&access=playable,preview,blocked"
        );
        let raw: RawPlaylistDto = match self.api_request_json::<RawPlaylistDto>(Method::GET, &url).await {
            Ok(r) => r,
            Err(first_err) if !self.has_direct_token().await && self.has_oauth_session().await => {
                let urn_path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
                let id_path = format!("/playlists/{playlist_id}");
                match self
                    .gateway_request_json::<SinglePlaylistResponse>(Method::GET, &urn_path, None)
                    .await
                {
                    Ok(r) => r.into_raw(),
                    Err(_) => self
                        .gateway_request_json::<SinglePlaylistResponse>(Method::GET, &id_path, None)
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

    fn format_gateway_playlist_write_err(err: String) -> String {
        if err.contains("404") {
            "Editing SoundCloud playlists is not supported by this OAuth gateway (use direct cookie sign-in for playlist editing)".to_string()
        } else {
            err
        }
    }

    /// Creates a cloud SoundCloud playlist via direct `api-v2` or OAuth gateway (if supported).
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
        if self.has_oauth_session().await {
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
                .map_err(Self::format_gateway_playlist_write_err)?;
            return map_playlists_from_dtos(vec![(resp.into_raw(), false)])
                .into_iter()
                .next()
                .ok_or_else(|| "SoundCloud returned an empty playlist response".to_string());
        }
        Err("Sign in to create SoundCloud playlists".to_string())
    }

    /// Replaces the track list of an owned cloud SoundCloud playlist.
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
        if self.has_oauth_session().await {
            let track_urns: Vec<serde_json::Value> = track_ids
                .iter()
                .map(|id| serde_json::json!({ "urn": format!("soundcloud:tracks:{id}") }))
                .collect();
            let body = serde_json::json!({ "playlist": { "tracks": track_urns } });
            let urn_path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
            if self
                .gateway_request_json::<serde_json::Value>(Method::PUT, &urn_path, Some(body.clone()))
                .await
                .is_ok()
            {
                return Ok(());
            }
            let id_path = format!("/playlists/{playlist_id}");
            return self
                .gateway_request_json::<serde_json::Value>(Method::PUT, &id_path, Some(body))
                .await
                .map(|_| ())
                .map_err(Self::format_gateway_playlist_write_err);
        }
        Err("Sign in to edit SoundCloud playlists".to_string())
    }

    /// Renames an owned cloud SoundCloud playlist.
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
        if self.has_oauth_session().await {
            let urn_path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
            if self
                .gateway_request_json::<serde_json::Value>(Method::PUT, &urn_path, Some(body.clone()))
                .await
                .is_ok()
            {
                return Ok(());
            }
            let id_path = format!("/playlists/{playlist_id}");
            return self
                .gateway_request_json::<serde_json::Value>(Method::PUT, &id_path, Some(body))
                .await
                .map(|_| ())
                .map_err(Self::format_gateway_playlist_write_err);
        }
        Err("Sign in to rename SoundCloud playlists".to_string())
    }

    /// Deletes an owned cloud SoundCloud playlist.
    pub async fn delete_soundcloud_playlist(&self, playlist_id: u64) -> Result<(), String> {
        if self.has_direct_token().await {
            let url = format!("{SC_API_V2}/playlists/{playlist_id}");
            return self.api_send_empty(Method::DELETE, &url).await;
        }
        if self.has_oauth_session().await {
            let urn_path = format!("/playlists/soundcloud%3Aplaylists%3A{playlist_id}");
            if self.gateway_send_empty(Method::DELETE, &urn_path).await.is_ok() {
                return Ok(());
            }
            let id_path = format!("/playlists/{playlist_id}");
            return self
                .gateway_send_empty(Method::DELETE, &id_path)
                .await
                .map_err(Self::format_gateway_playlist_write_err);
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

/// Detects DataDome anti-bot CAPTCHA responses returned by SoundCloud on restricted writes.
pub fn is_captcha_blocked_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("captcha-delivery.com")
        || lower.contains("datadome")
        || (lower.contains("403") && lower.contains("captcha"))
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
    fn parse_liked_ids_page_dedups_and_enforces_cap() {
        let mut out = HashSet::new();
        let p1: TrackLikeIdsResponse = serde_json::from_str(
            r#"{"collection": [10, 20, 0, 20], "next_href": "https://api-v2.soundcloud.com/me/track_likes/ids?offset=1"}"#,
        )
        .unwrap();
        let next = parse_liked_ids_page(&mut out, p1, 3);
        assert!(next.is_some());
        assert_eq!(out.len(), 2);
        assert!(out.contains(&10) && out.contains(&20));

        let p2: TrackLikeIdsResponse = serde_json::from_str(
            r#"{"collection": [30, 40], "next_href": "https://api-v2.soundcloud.com/me/track_likes/ids?offset=2"}"#,
        )
        .unwrap();
        let next2 = parse_liked_ids_page(&mut out, p2, 3);
        assert!(next2.is_none());
        assert_eq!(out.len(), 3);
        assert!(out.contains(&30));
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
    fn captcha_error_detector_matches_datadome_403() {
        assert!(is_captcha_blocked_error(
            r#"HTTP 403 Forbidden: {"url":"https://geo.captcha-delivery.com/captcha/?initialCid=abc"}"#
        ));
        assert!(!is_captcha_blocked_error("HTTP 500 Internal Server Error"));
    }
}
