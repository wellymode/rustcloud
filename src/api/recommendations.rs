//! Pure direct SoundCloud `api-v2` Home / Discover client.
//!
//! Fetches the user's real SoundCloud Home shelves and cloud play history directly from
//! SoundCloud (`api-v2.soundcloud.com`) with zero third-party gateways and zero synthetic
//! fallback mixes:
//! - `GET /me/play-history/contexts` -> "Get back to it" shelf
//! - `GET /mixed-selections`         -> Personalized SoundCloud Home shelves
//!   (*Mixed for <username>*, *More of what you like*, *Daily Drops*, *Discover Weekly*, etc.)
//! - `GET /me/play-history/tracks`   -> Cloud "Recently played" track history
//! - `GET /system-playlists/{urn}`   -> System playlist tracks on demand
//!
//! Strictly on demand (zero background timers) and strictly bounded (`MAX_HOME_SHELVES`,
//! `MAX_ITEMS_PER_SHELF`, `MAX_CLOUD_HISTORY`).

use std::collections::{HashMap, HashSet};

use reqwest::Method;
use serde::Deserialize;

use crate::api::catalog::{
    compact_artwork_url, map_raw_track, normalize_nfc, RawTrackDto, RawUserDto,
};
use crate::api::{SoundCloudClient, SC_API_V2};
use crate::config::Language;
use crate::i18n::tr;
use crate::models::{
    HomeArtist, HomeItem, HomeShelf, Playlist, RecommendationsData, RecommendedPlaylist,
    RecommendedPlaylistSource, Track,
};

pub const MAX_HOME_SHELVES: usize = 20;
pub const MAX_ITEMS_PER_SHELF: usize = 24;
pub const MAX_CLOUD_HISTORY: usize = 50;

const SYSTEM_PLAYLIST_URN_PREFIX: &str = "soundcloud:system-playlists:";
const MAX_SYSTEM_URN_LEN: usize = 160;

/// Synthetic ID namespace for SoundCloud system playlists (distinct from numeric playlist IDs).
const SYSTEM_PLAYLIST_ID_TAG: u64 = 1u64 << 62;

/// Deserializes SoundCloud playlist IDs which are numeric (`u64`) for regular playlists
/// and URN strings (`"soundcloud:system-playlists:..."`) for system playlists.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum StringOrU64 {
    Num(u64),
    Str(String),
}

impl StringOrU64 {
    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) if *n > 0 => Some(*n),
            Self::Str(s) => s.trim().parse::<u64>().ok().filter(|&n| n > 0),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => {
                let t = s.trim();
                (!t.is_empty()).then_some(t)
            }
            Self::Num(_) => None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct SystemPlaylistResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    tracks: Vec<RawTrackDto>,
}

#[derive(Debug, Deserialize)]
struct MixedSelectionsResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<SelectionDto>,
    next_href: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SelectionDto {
    id: Option<String>,
    urn: Option<String>,
    tracking_feature_name: Option<String>,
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
    collection: Vec<PlayHistoryContextEntryDto>,
}

#[derive(Debug, Deserialize)]
struct PlayHistoryContextEntryDto {
    context_urn: Option<String>,
    playlist: Option<serde_json::Value>,
    system_playlist: Option<serde_json::Value>,
    station: Option<serde_json::Value>,
    track: Option<serde_json::Value>,
    artist: Option<serde_json::Value>,
    user: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct PlayHistoryTracksResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<PlayHistoryTrackEntryDto>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum PlayHistoryTrackEntryDto {
    Wrapped { track: RawTrackDto },
    Direct(RawTrackDto),
    Ignored(#[allow(dead_code)] serde_json::Value),
}

#[derive(Debug, Deserialize)]
struct RawShelfPlaylistDto {
    id: Option<StringOrU64>,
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
    made_for: Option<RawUserDto>,
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    tracks: Vec<RawTrackDto>,
}

/// Strictly validates a SoundCloud `system-playlist` URN before interpolating into a URL.
pub fn sanitize_system_playlist_urn(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() <= SYSTEM_PLAYLIST_URN_PREFIX.len() || trimmed.len() > MAX_SYSTEM_URN_LEN {
        return None;
    }
    if !trimmed.starts_with(SYSTEM_PLAYLIST_URN_PREFIX) {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_'))
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn app_locale_for_language(lang: Language) -> &'static str {
    match lang {
        Language::Ru => "ru",
        Language::En => "en",
    }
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
    set_type.map(str::trim).is_some_and(|st| {
        st.eq_ignore_ascii_case("album")
            || st.eq_ignore_ascii_case("ep")
            || st.eq_ignore_ascii_case("single")
            || st.eq_ignore_ascii_case("compilation")
    })
}

fn is_generic_editorial_marker(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    [
        "personalised-curated-global",
        "curated-by",
        "curated by soundcloud",
        "trending-by-genre",
        "trending by genre",
        "promo-campaign",
        "voicenotes",
        "voice notes",
        "buzzing",
        "artists to watch",
        "editor's latest",
        "editors latest",
        "charts:",
        "top 50",
        "new & hot",
    ]
    .iter()
    .any(|kw| l.contains(kw))
}

fn is_personalized_marker(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    if is_generic_editorial_marker(&l) {
        return false;
    }
    [
        "mixed-for",
        "mixed for",
        "made-for",
        "made for",
        "more-of-what-you-like",
        "more of what you like",
        "more-like",
        "personalized",
        "personalised",
        "daily-drops",
        "daily drops",
        "discover-weekly",
        "discover weekly",
        "weekly",
        "your-playback",
        "playback",
        "based-on",
        "based on",
        "recently",
        "listening-history",
        "play-history",
        "for-you",
        "for you",
        "the-upload",
        "the upload",
        "stations",
        "discovery",
        "artists you should know",
        "because you",
        "миксы для",
        "для вас",
        "больше того",
    ]
    .iter()
    .any(|kw| l.contains(kw))
}

fn is_personalized_system_urn(urn: &str) -> bool {
    let l = urn.to_ascii_lowercase();
    if l.contains("trending-by-genre") || l.contains("charts") {
        return false;
    }
    l.contains("personalized-tracks")
        || l.contains("discovery")
        || l.contains("daily")
        || l.contains("weekly")
        || l.contains("your-playback")
        || l.contains("artist-stations")
        || l.contains("track-stations")
        || l.contains("mixes-for-you")
        || l.contains("related")
}

fn map_shelf_playlist(
    raw: RawShelfPlaylistDto,
    fallback_urn: Option<&str>,
) -> Option<(RecommendedPlaylist, bool)> {
    let id_str = raw.id.as_ref().and_then(StringOrU64::as_str);
    let urn_clean = raw
        .urn
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| id_str.filter(|s| s.starts_with("soundcloud:")))
        .or_else(|| fallback_urn.map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_string);

    let kind_is_system = raw
        .kind
        .as_deref()
        .is_some_and(|k| k.eq_ignore_ascii_case("system-playlist"));
    let urn_is_system = urn_clean
        .as_deref()
        .is_some_and(|u| u.starts_with(SYSTEM_PLAYLIST_URN_PREFIX));
    let is_system = kind_is_system || urn_is_system;

    let numeric_id = raw.id.as_ref().and_then(StringOrU64::as_u64).or_else(|| {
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

    let sanitized_system_urn = if is_system {
        urn_clean
            .as_deref()
            .and_then(sanitize_system_playlist_urn)
    } else {
        None
    };

    let id = match (is_system, numeric_id, sanitized_system_urn.as_deref()) {
        (true, _, Some(u)) => synthetic_system_playlist_id(u),
        (true, _, None) => return None,
        (false, Some(i), _) => i,
        (false, None, _) => return None,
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

    let first_track_art = raw.tracks.iter().find_map(|t| t.artwork_url.as_deref());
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

    let made_for_name = raw
        .made_for
        .as_ref()
        .and_then(|m| m.username.as_deref())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty());

    let subtitle = raw
        .short_description
        .as_deref()
        .or(raw.description.as_deref())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty() && s.chars().count() <= 56)
        .or_else(|| made_for_name.as_ref().map(|u| format!("Made for {u}")));

    let item_is_personalized = raw.made_for.is_some()
        || sanitized_system_urn
            .as_deref()
            .is_some_and(is_personalized_system_urn);

    let source = if is_system {
        let urn = sanitized_system_urn?;
        RecommendedPlaylistSource::SystemPlaylist { urn }
    } else {
        RecommendedPlaylistSource::SoundCloudPlaylist
    };

    Some((
        RecommendedPlaylist {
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
        },
        item_is_personalized,
    ))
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

fn parse_generic_home_item(
    val: serde_json::Value,
    fallback_urn: Option<&str>,
) -> Option<(HomeItem, bool)> {
    let kind = val
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if kind == "track" {
        let raw: RawTrackDto = serde_json::from_value(val).ok()?;
        let track = map_raw_track(raw, false)?;
        return Some((HomeItem::Track(track), false));
    }

    if kind == "user" {
        return map_home_artist(&val).map(|a| (HomeItem::Artist(a), false));
    }

    if kind == "playlist"
        || kind == "system-playlist"
        || val.get("tracks").is_some()
        || val.get("track_count").is_some()
        || val.get("calculated_artwork_url").is_some()
        || val
            .get("urn")
            .and_then(|v| v.as_str())
            .is_some_and(|u| u.starts_with(SYSTEM_PLAYLIST_URN_PREFIX))
        || fallback_urn.is_some_and(|u| u.starts_with(SYSTEM_PLAYLIST_URN_PREFIX))
    {
        let raw: RawShelfPlaylistDto = serde_json::from_value(val).ok()?;
        return map_shelf_playlist(raw, fallback_urn).map(|(rp, p)| (HomeItem::Playlist(rp), p));
    }

    if val.get("title").is_some() && (val.get("duration").is_some() || val.get("media").is_some()) {
        if let Ok(raw) = serde_json::from_value::<RawTrackDto>(val.clone()) {
            if let Some(track) = map_raw_track(raw, false) {
                return Some((HomeItem::Track(track), false));
            }
        }
    }
    if val.get("username").is_some() {
        return map_home_artist(&val).map(|a| (HomeItem::Artist(a), false));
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

/// Parses `GET /me/play-history/contexts` into the native "Get back to it" shelf.
fn parse_play_history_contexts_shelf(
    resp: PlayHistoryContextsResponse,
    lang: Language,
) -> Option<HomeShelf> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();

    for entry in resp.collection {
        if items.len() >= MAX_ITEMS_PER_SHELF {
            break;
        }
        let ctx_urn = entry.context_urn.as_deref();
        let candidate = entry
            .system_playlist
            .or(entry.playlist)
            .or(entry.station)
            .or(entry.track)
            .or(entry.artist)
            .or(entry.user);

        if let Some(val) = candidate {
            if let Some((item, _)) = parse_generic_home_item(val, ctx_urn) {
                if seen.insert(home_item_dedup_key(&item)) {
                    items.push(item);
                }
            }
        }
    }

    if items.is_empty() {
        return None;
    }

    Some(HomeShelf {
        id: "play-history-contexts".to_string(),
        title: tr(lang, "Get back to it", "Недавно слушали").to_string(),
        description: None,
        items,
    })
}

struct ParsedShelves {
    personalized: Vec<HomeShelf>,
    other: Vec<HomeShelf>,
    editorial_promo: Vec<HomeShelf>,
}

/// Parses `GET /mixed-selections`, preserving SoundCloud's own personalized shelves first
/// and separating global editorial promo shelves so they never crowd out personal mixes.
fn parse_mixed_selections_shelves(
    selections: Vec<SelectionDto>,
    max_shelves: usize,
) -> ParsedShelves {
    let mut personalized = Vec::new();
    let mut other = Vec::new();
    let mut editorial_promo = Vec::new();
    let mut seen_shelf_ids = HashSet::new();

    for (idx, sel) in selections.into_iter().enumerate() {
        if personalized.len() + other.len() + editorial_promo.len() >= max_shelves {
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

        let explicit_generic = is_generic_editorial_marker(&shelf_id)
            || is_generic_editorial_marker(&title)
            || sel
                .tracking_feature_name
                .as_deref()
                .is_some_and(is_generic_editorial_marker);

        let mut shelf_is_personalized = !explicit_generic
            && (is_personalized_marker(&shelf_id)
                || is_personalized_marker(&title)
                || sel
                    .tracking_feature_name
                    .as_deref()
                    .is_some_and(is_personalized_marker));

        let mut items = Vec::new();
        let mut seen_items = HashSet::new();
        for raw_val in items_dto.collection {
            if items.len() >= MAX_ITEMS_PER_SHELF {
                break;
            }
            if let Some((item, item_personal)) = parse_generic_home_item(raw_val, None) {
                if item_personal && !explicit_generic {
                    shelf_is_personalized = true;
                }
                if seen_items.insert(home_item_dedup_key(&item)) {
                    items.push(item);
                }
            }
        }

        if !items.is_empty() {
            let shelf = HomeShelf {
                id: shelf_id,
                title,
                description,
                items,
            };
            if shelf_is_personalized {
                personalized.push(shelf);
            } else if explicit_generic {
                editorial_promo.push(shelf);
            } else {
                other.push(shelf);
            }
        }
    }

    ParsedShelves {
        personalized,
        other,
        editorial_promo,
    }
}

/// Parses `GET /me/play-history/tracks` into deduplicated recently played tracks.
fn parse_play_history_tracks(resp: PlayHistoryTracksResponse) -> Vec<Track> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for entry in resp.collection {
        if out.len() >= MAX_CLOUD_HISTORY {
            break;
        }
        let raw = match entry {
            PlayHistoryTrackEntryDto::Wrapped { track } => track,
            PlayHistoryTrackEntryDto::Direct(t) => t,
            PlayHistoryTrackEntryDto::Ignored(_) => continue,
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
    async fn fetch_mixed_selections_direct(
        &self,
        lang: Language,
    ) -> Result<Vec<SelectionDto>, String> {
        let locale = app_locale_for_language(lang);
        let app_ver = self.current_app_version().await;
        let url = format!(
            "{SC_API_V2}/mixed-selections?limit=20&app_locale={locale}&app_version={app_ver}"
        );
        let first: MixedSelectionsResponse = self.api_request_json(Method::GET, &url).await?;
        let mut selections = first.collection;

        // Follow one pagination page if SoundCloud split Home shelves across pages.
        if selections.len() < 8 {
            if let Some(next_href) = first.next_href.filter(|h| !h.trim().is_empty()) {
                if let Ok(page2) = self
                    .api_request_json::<MixedSelectionsResponse>(Method::GET, &next_href)
                    .await
                {
                    selections.extend(page2.collection);
                }
            }
        }
        Ok(selections)
    }

    /// Fetches the user's real SoundCloud Home shelves and cloud play history directly from
    /// SoundCloud `api-v2` (strictly on demand, zero synthetic mixes).
    pub async fn fetch_recommendations(
        &self,
        lang: Language,
    ) -> Result<RecommendationsData, String> {
        if !self.has_direct_token().await && !self.has_refresh_token().await {
            return Err("Sign in with SoundCloud cookie to load recommendations".to_string());
        }

        let ctx_url = format!(
            "{SC_API_V2}/me/play-history/contexts?limit=20&access=playable,preview,blocked"
        );
        let hist_url = format!(
            "{SC_API_V2}/me/play-history/tracks?limit={MAX_CLOUD_HISTORY}&access=playable,preview,blocked"
        );

        let (ctx_res, mixed_res, hist_res) = tokio::join!(
            self.api_request_json::<PlayHistoryContextsResponse>(Method::GET, &ctx_url),
            self.fetch_mixed_selections_direct(lang),
            self.api_request_json::<PlayHistoryTracksResponse>(Method::GET, &hist_url),
        );

        let mut shelves = Vec::new();
        let mut first_err: Option<String> = None;

        if let Ok(ctx_resp) = ctx_res {
            if let Some(shelf) = parse_play_history_contexts_shelf(ctx_resp, lang) {
                shelves.push(shelf);
            }
        } else if let Err(e) = ctx_res {
            first_err = Some(e);
        }

        match mixed_res {
            Ok(raw_selections) => {
                let remaining = MAX_HOME_SHELVES.saturating_sub(shelves.len());
                let parsed = parse_mixed_selections_shelves(raw_selections, remaining);
                let has_personal_or_other =
                    !parsed.personalized.is_empty() || !parsed.other.is_empty();
                shelves.extend(parsed.personalized);
                shelves.extend(parsed.other);
                // Only show global editorial promo shelves if SoundCloud returned nothing else.
                if !has_personal_or_other {
                    shelves.extend(parsed.editorial_promo);
                }
                shelves.truncate(MAX_HOME_SHELVES);
            }
            Err(e) => {
                first_err = Some(e);
            }
        }

        let mut recent_tracks = match hist_res {
            Ok(resp) => parse_play_history_tracks(resp),
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
                Vec::new()
            }
        };
        if !recent_tracks.is_empty() {
            self.hydrate_stub_or_preview_tracks(&mut recent_tracks)
                .await;
        }

        if shelves.is_empty() && recent_tracks.is_empty() {
            if let Some(err) = first_err {
                return Err(err);
            }
        }

        Ok(RecommendationsData {
            shelves,
            recent_tracks,
        })
    }

    /// Loads tracks for a clicked shelf playlist, album, or SoundCloud `system-playlist` on demand.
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
                let clean_urn = sanitize_system_playlist_urn(urn)
                    .ok_or_else(|| "Invalid SoundCloud system-playlist URN".to_string())?;
                let encoded = urlencoding::encode(&clean_urn);
                let url = format!(
                    "{SC_API_V2}/system-playlists/{encoded}?access=playable,preview,blocked"
                );
                let resp: SystemPlaylistResponse =
                    self.api_request_json(Method::GET, &url).await?;

                let ordered_ids: Vec<u64> = resp
                    .tracks
                    .iter()
                    .map(RawTrackDto::resolved_id)
                    .filter(|&id| id > 0)
                    .collect();
                let mut by_id: HashMap<u64, Track> = HashMap::with_capacity(ordered_ids.len());
                let mut missing_ids = Vec::new();

                for entry in resp.tracks {
                    let id = entry.resolved_id();
                    if id == 0 {
                        continue;
                    }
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
                            let id = item.resolved_id();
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_system_playlist_urn_validates_strictly() {
        assert_eq!(
            sanitize_system_playlist_urn(
                "soundcloud:system-playlists:personalized-tracks::wellymode:123456"
            )
            .as_deref(),
            Some("soundcloud:system-playlists:personalized-tracks::wellymode:123456")
        );
        assert_eq!(
            sanitize_system_playlist_urn("soundcloud:system-playlists:discovery:123?evil=1"),
            None
        );
        assert_eq!(
            sanitize_system_playlist_urn("soundcloud:playlists:12345"),
            None
        );
    }

    #[test]
    fn parses_system_playlists_with_string_ids_in_mixed_selections_and_filters_promos() {
        let raw = r#"{
            "collection": [
                {
                    "urn": "soundcloud:selections:personalised-curated-global",
                    "title": "Curated by SoundCloud",
                    "items": {
                        "collection": [
                            {
                                "id": 9001,
                                "kind": "playlist",
                                "title": "Global Editorial",
                                "track_count": 20
                            }
                        ]
                    }
                },
                {
                    "urn": "soundcloud:selections:mixed-for-you",
                    "title": "Mixed for wellymode",
                    "items": {
                        "collection": [
                            {
                                "id": "soundcloud:system-playlists:personalized-tracks::wellymode:1",
                                "urn": "soundcloud:system-playlists:personalized-tracks::wellymode:1",
                                "kind": "system-playlist",
                                "title": "Daily Drops",
                                "made_for": { "username": "wellymode" },
                                "calculated_artwork_url": "https://i1.sndcdn.com/artworks-abc-t500x500.jpg",
                                "tracks": [
                                    { "id": 101, "title": "Track A", "duration": 180000 }
                                ]
                            },
                            {
                                "id": "soundcloud:system-playlists:discovery:discover-weekly-1",
                                "kind": "system-playlist",
                                "title": "Discover Weekly",
                                "track_count": 30
                            }
                        ]
                    }
                }
            ]
        }"#;
        let resp: MixedSelectionsResponse = serde_json::from_str(raw).unwrap();
        let parsed = parse_mixed_selections_shelves(resp.collection, MAX_HOME_SHELVES);

        assert_eq!(parsed.personalized.len(), 1);
        assert_eq!(parsed.editorial_promo.len(), 1);
        let shelf = &parsed.personalized[0];
        assert_eq!(shelf.title, "Mixed for wellymode");
        assert_eq!(shelf.items.len(), 2);

        match &shelf.items[0] {
            HomeItem::Playlist(rp) => {
                assert_eq!(rp.playlist.title, "Daily Drops");
                assert_eq!(rp.subtitle.as_deref(), Some("Made for wellymode"));
                assert_eq!(
                    rp.source,
                    RecommendedPlaylistSource::SystemPlaylist {
                        urn: "soundcloud:system-playlists:personalized-tracks::wellymode:1"
                            .to_string()
                    }
                );
            }
            _ => panic!("expected playlist item"),
        }
        match &shelf.items[1] {
            HomeItem::Playlist(rp) => {
                assert_eq!(rp.playlist.title, "Discover Weekly");
                assert_eq!(
                    rp.source,
                    RecommendedPlaylistSource::SystemPlaylist {
                        urn: "soundcloud:system-playlists:discovery:discover-weekly-1".to_string()
                    }
                );
            }
            _ => panic!("expected second system playlist item"),
        }
    }

    #[test]
    fn parses_play_history_contexts_with_string_id_system_playlists() {
        let raw = r#"{
            "collection": [
                {
                    "context_urn": "soundcloud:system-playlists:personalized-tracks::wellymode:99",
                    "system_playlist": {
                        "id": "soundcloud:system-playlists:personalized-tracks::wellymode:99",
                        "kind": "system-playlist",
                        "title": "Mix 1",
                        "track_count": 25
                    }
                },
                {
                    "context_urn": "soundcloud:playlists:555",
                    "playlist": {
                        "id": 555,
                        "kind": "playlist",
                        "title": "Night Drive",
                        "track_count": 12
                    }
                }
            ]
        }"#;
        let resp: PlayHistoryContextsResponse = serde_json::from_str(raw).unwrap();
        let shelf = parse_play_history_contexts_shelf(resp, Language::En).expect("shelf");
        assert_eq!(shelf.title, "Get back to it");
        assert_eq!(shelf.items.len(), 2);
    }

    #[test]
    fn parses_play_history_tracks_deduplicated() {
        let raw = r#"{
            "collection": [
                { "track": { "id": 11, "title": "First", "duration": 200000 } },
                { "track": null },
                { "track": { "id": 11, "title": "First Dup", "duration": 200000 } },
                { "id": 22, "title": "Second Direct", "duration": 150000 }
            ]
        }"#;
        let resp: PlayHistoryTracksResponse = serde_json::from_str(raw).unwrap();
        let tracks = parse_play_history_tracks(resp);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id, 11);
        assert_eq!(tracks[1].id, 22);
    }
}
