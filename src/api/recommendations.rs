//! Native SoundCloud Home / Discover client supporting BOTH:
//! - Direct `oauth_token` (`api-v2.soundcloud.com`)
//! - Durable OAuth 2.1 Gateway sessions (`motlysuana.org`: `/discover/selections`,
//!   `/discover/system-playlists/{urn}`, `/discover/play-history`) + optional read-only
//!   `web_discover_token` ("Web Discover Boost") + guaranteed 100% personal taste fallback
//!   anchored strictly on the user's own cloud play history & likes (never generic charts).
//!
//! Strictly on demand (zero background timers) and strictly bounded (`MAX_HOME_SHELVES`,
//! `MAX_ITEMS_PER_SHELF`, `MAX_CLOUD_HISTORY`).

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::Method;
use serde::Deserialize;

use crate::api::catalog::{
    compact_artwork_url, map_raw_track, normalize_nfc, RawTrackDto, RawUserDto,
};
use crate::api::{SoundCloudClient, WebDiscoverRequestError, SC_API_V2};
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
const MAX_SEEDED_MIX_TRACKS: usize = 40;
const MAX_TRACKS_PER_ARTIST_IN_MIX: usize = 2;

/// Synthetic ID namespace for SoundCloud system playlists and track-seeded mixes
/// (distinct from regular SoundCloud numeric IDs).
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
struct RelatedTracksResponse {
    #[serde(default, deserialize_with = "crate::api::deserialize_null_default")]
    collection: Vec<RawTrackDto>,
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

/// Strictly validates a SoundCloud `system-playlist` URN before it can ever be interpolated into a URL.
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

fn unix_days_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400)
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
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

struct ParsedShelves {
    personalized: Vec<HomeShelf>,
    editorial: Vec<HomeShelf>,
}

/// Parses `GET /mixed-selections` (or OAuth gateway `GET /discover/selections`),
/// separating genuine account-personalized shelves from global editorial shelves.
fn parse_mixed_selections_shelves(
    resp: MixedSelectionsResponse,
    max_shelves: usize,
) -> ParsedShelves {
    let mut personalized = Vec::new();
    let mut editorial = Vec::new();
    let mut seen_shelf_ids = HashSet::new();

    for (idx, sel) in resp.collection.into_iter().enumerate() {
        if personalized.len() + editorial.len() >= max_shelves {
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
            } else {
                editorial.push(shelf);
            }
        }
    }

    ParsedShelves {
        personalized,
        editorial,
    }
}

/// Parses `GET /me/play-history/contexts` into the top "Get back to it" shelf.
fn parse_play_history_contexts_shelf(
    resp: PlayHistoryContextsResponse,
    lang: Language,
) -> Option<HomeShelf> {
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
            map_home_artist(usr).map(|a| (HomeItem::Artist(a), false))
        } else {
            parse_generic_home_item(entry, ctx_urn.as_deref())
        };

        if let Some((item, _)) = parsed {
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
        title: tr(lang, "Get back to it", "Вернуться к прослушиванию").to_string(),
        description: None,
        items,
    })
}

/// Parses `GET /me/play-history/tracks` (or OAuth gateway `/discover/play-history`)
/// into deduplicated recently played tracks.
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

/// Deterministically picks up to `max_seeds` distinct tracks from `pool` rotated by `epoch`
/// (`0` keeps most recent order; day/week epochs rotate daily/weekly).
fn pick_seed_tracks(pool: &[Track], max_seeds: usize, epoch: u64) -> Vec<Track> {
    if pool.is_empty() || max_seeds == 0 {
        return Vec::new();
    }
    let mut seen = HashSet::with_capacity(pool.len().min(64));
    let mut unique: Vec<&Track> = Vec::new();
    for t in pool {
        if t.id > 0 && seen.insert(t.id) {
            unique.push(t);
            if unique.len() >= 48 {
                break;
            }
        }
    }
    if epoch > 0 {
        unique.sort_by_key(|t| splitmix64(t.id ^ epoch.wrapping_mul(0x9E37_79B9_7F4A_7C15)));
    }
    let mut chosen = Vec::with_capacity(max_seeds);
    let mut seen_artists = HashSet::with_capacity(max_seeds);
    for t in &unique {
        if chosen.len() >= max_seeds {
            break;
        }
        let artist_key = t.artist.to_ascii_lowercase();
        if seen_artists.insert(artist_key) {
            chosen.push((*t).clone());
        }
    }
    if chosen.len() < max_seeds {
        for t in &unique {
            if chosen.len() >= max_seeds {
                break;
            }
            if !chosen.iter().any(|c| c.id == t.id) {
                chosen.push((*t).clone());
            }
        }
    }
    chosen
}

/// Builds 100% user-taste shelves strictly from the authenticated user's own cloud play history
/// and likes (zero generic charts or editorial filler). Tracks inside each mix are hydrated
/// lazily on click via SoundCloud's `/tracks/{seed}/related` or `/system-playlists/{urn}`.
fn build_personal_taste_shelves(
    recent_tracks: &[Track],
    liked_tracks: &[Track],
    username: Option<&str>,
    lang: Language,
) -> Vec<HomeShelf> {
    let mut pool: Vec<Track> = Vec::with_capacity(recent_tracks.len() + liked_tracks.len());
    let mut seen_pool = HashSet::new();
    for t in recent_tracks.iter().chain(liked_tracks.iter()) {
        if t.id > 0 && seen_pool.insert(t.id) {
            pool.push(t.clone());
        }
    }
    if pool.is_empty() {
        return Vec::new();
    }

    let mut shelves = Vec::new();
    let day_epoch = unix_days_now();
    let week_epoch = day_epoch / 7;

    // Shelf 1: "Mixed for <username>" (Daily Mix, Weekly Mix, Discovery Mix + Artist Stations)
    let mut mixed_items: Vec<HomeItem> = Vec::new();
    let daily_seeds = pick_seed_tracks(&pool, 3, day_epoch.max(1));
    if !daily_seeds.is_empty() {
        let artists: Vec<&str> = daily_seeds.iter().map(|t| t.artist.as_str()).collect();
        mixed_items.push(HomeItem::Playlist(RecommendedPlaylist {
            playlist: Playlist {
                id: synthetic_system_playlist_id(&format!("personal:daily:{day_epoch}")),
                title: tr(lang, "Daily Mix", "Микс дня").to_string(),
                creator: artists.join(", "),
                creator_id: None,
                is_album: false,
                permalink_url: None,
                artwork_url: daily_seeds.iter().find_map(|t| t.artwork_url.clone()),
                track_count: 35,
                tracks: Vec::new(),
            },
            source: RecommendedPlaylistSource::TrackSeededMix {
                seed_tracks: daily_seeds,
            },
            subtitle: Some(
                tr(
                    lang,
                    "Updated daily from your plays & likes",
                    "Обновляется ежедневно по вашим трекам и лайкам",
                )
                .to_string(),
            ),
        }));
    }

    let weekly_seeds = pick_seed_tracks(&pool, 3, week_epoch.wrapping_add(10_000));
    if !weekly_seeds.is_empty() {
        let artists: Vec<&str> = weekly_seeds.iter().map(|t| t.artist.as_str()).collect();
        mixed_items.push(HomeItem::Playlist(RecommendedPlaylist {
            playlist: Playlist {
                id: synthetic_system_playlist_id(&format!("personal:weekly:{week_epoch}")),
                title: tr(lang, "Weekly Mix", "Микс недели").to_string(),
                creator: artists.join(", "),
                creator_id: None,
                is_album: false,
                permalink_url: None,
                artwork_url: weekly_seeds.iter().find_map(|t| t.artwork_url.clone()),
                track_count: 35,
                tracks: Vec::new(),
            },
            source: RecommendedPlaylistSource::TrackSeededMix {
                seed_tracks: weekly_seeds,
            },
            subtitle: Some(
                tr(
                    lang,
                    "Fresh picks matched to your taste",
                    "Свежие треки под ваш вкус",
                )
                .to_string(),
            ),
        }));
    }

    let taste_seeds = pick_seed_tracks(&pool, 3, 0);
    if !taste_seeds.is_empty() {
        let artists: Vec<&str> = taste_seeds.iter().map(|t| t.artist.as_str()).collect();
        mixed_items.push(HomeItem::Playlist(RecommendedPlaylist {
            playlist: Playlist {
                id: synthetic_system_playlist_id("personal:discovery"),
                title: tr(lang, "Discovery Mix", "Микс открытий").to_string(),
                creator: artists.join(", "),
                creator_id: None,
                is_album: false,
                permalink_url: None,
                artwork_url: taste_seeds.iter().find_map(|t| t.artwork_url.clone()),
                track_count: 35,
                tracks: Vec::new(),
            },
            source: RecommendedPlaylistSource::TrackSeededMix {
                seed_tracks: taste_seeds,
            },
            subtitle: Some(
                tr(
                    lang,
                    "Based on what you listened to most recently",
                    "На основе ваших последних прослушиваний",
                )
                .to_string(),
            ),
        }));
    }

    // Add official SoundCloud Artist Stations for the user's top artists.
    let mut artist_counts: HashMap<u64, (usize, String, Option<String>)> = HashMap::new();
    for (idx, t) in pool.iter().enumerate() {
        if let Some(aid) = t.artist_id.filter(|&id| id > 0) {
            let weight = if idx < 12 { 3 } else { 1 };
            let entry = artist_counts.entry(aid).or_insert_with(|| {
                (
                    0,
                    t.artist.clone(),
                    t.artist_avatar_url
                        .clone()
                        .or_else(|| t.artwork_url.clone()),
                )
            });
            entry.0 += weight;
        }
    }
    let mut top_artists: Vec<(u64, usize, String, Option<String>)> = artist_counts
        .into_iter()
        .map(|(id, (w, name, art))| (id, w, name, art))
        .collect();
    top_artists.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    for (artist_id, _, artist_name, artwork_url) in top_artists.into_iter().take(6) {
        let urn = format!("soundcloud:system-playlists:artist-stations:{artist_id}");
        mixed_items.push(HomeItem::Playlist(RecommendedPlaylist {
            playlist: Playlist {
                id: synthetic_system_playlist_id(&urn),
                title: format!("{artist_name} Radio"),
                creator: artist_name,
                creator_id: Some(artist_id),
                is_album: false,
                permalink_url: Some(format!(
                    "https://soundcloud.com/discover/sets/artist-stations:{artist_id}"
                )),
                artwork_url,
                track_count: 50,
                tracks: Vec::new(),
            },
            source: RecommendedPlaylistSource::SystemPlaylist { urn },
            subtitle: Some(tr(lang, "SoundCloud Artist Station", "Радио артиста SoundCloud").to_string()),
        }));
    }

    if !mixed_items.is_empty() {
        let shelf_title = match username.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => match lang {
                Language::En => format!("Mixed for {name}"),
                Language::Ru => format!("Миксы для {name}"),
            },
            None => tr(lang, "Mixed for you", "Миксы для вас").to_string(),
        };
        shelves.push(HomeShelf {
            id: "personal:mixed-for-you".to_string(),
            title: shelf_title,
            description: Some(
                tr(
                    lang,
                    "Built from your SoundCloud listening history and likes",
                    "Собрано на основе вашей истории прослушиваний и лайков SoundCloud",
                )
                .to_string(),
            ),
            items: mixed_items,
        });
    }

    // Shelf 2: "More of what you like" — individual track-seeded stations from the user's own tracks.
    let mut more_like_items: Vec<HomeItem> = Vec::new();
    let mut seen_artists = HashSet::new();
    for track in &pool {
        if more_like_items.len() >= 12 {
            break;
        }
        let artist_key = track.artist.to_ascii_lowercase();
        if !seen_artists.insert(artist_key) {
            continue;
        }
        let mix_id = synthetic_system_playlist_id(&format!("personal:more-like:{}", track.id));
        more_like_items.push(HomeItem::Playlist(RecommendedPlaylist {
            playlist: Playlist {
                id: mix_id,
                title: track.title.clone(),
                creator: track.artist.clone(),
                creator_id: track.artist_id,
                is_album: false,
                permalink_url: Some(format!(
                    "https://soundcloud.com/discover/sets/track-stations:{}",
                    track.id
                )),
                artwork_url: track.artwork_url.clone(),
                track_count: 35,
                tracks: Vec::new(),
            },
            source: RecommendedPlaylistSource::TrackSeededMix {
                seed_tracks: vec![track.clone()],
            },
            subtitle: Some(
                tr(
                    lang,
                    "More tracks like this",
                    "Похожие треки на этот",
                )
                .to_string(),
            ),
        }));
    }

    if !more_like_items.is_empty() {
        shelves.push(HomeShelf {
            id: "personal:more-of-what-you-like".to_string(),
            title: tr(lang, "More of what you like", "Больше того, что вам нравится").to_string(),
            description: Some(
                tr(
                    lang,
                    "Personalized stations seeded from tracks in your library",
                    "Персональные станции на основе треков из вашей медиатеки",
                )
                .to_string(),
            ),
            items: more_like_items,
        });
    }

    shelves
}

/// Assembles a deduplicated, artist-balanced tracklist with user seed track(s) at the top.
pub(crate) fn assemble_seeded_mix_tracks(
    seeds: &[Track],
    related_buckets: Vec<Vec<Track>>,
    max_tracks: usize,
) -> Vec<Track> {
    let mut out = Vec::with_capacity(max_tracks);
    let mut seen_ids = HashSet::with_capacity(max_tracks * 2);
    let mut artist_counts: HashMap<String, usize> = HashMap::new();

    for seed in seeds {
        if out.len() >= max_tracks {
            break;
        }
        if seed.id > 0 && seen_ids.insert(seed.id) {
            *artist_counts
                .entry(seed.artist.to_ascii_lowercase())
                .or_insert(0) += 1;
            out.push(seed.clone());
        }
    }

    let max_bucket_len = related_buckets.iter().map(Vec::len).max().unwrap_or(0);
    for idx in 0..max_bucket_len {
        if out.len() >= max_tracks {
            break;
        }
        for bucket in &related_buckets {
            if out.len() >= max_tracks {
                break;
            }
            let Some(track) = bucket.get(idx) else {
                continue;
            };
            if track.id == 0 || !seen_ids.insert(track.id) {
                continue;
            }
            let artist_key = track.artist.to_ascii_lowercase();
            let count = artist_counts.entry(artist_key).or_insert(0);
            if *count >= MAX_TRACKS_PER_ARTIST_IN_MIX {
                continue;
            }
            *count += 1;
            out.push(track.clone());
        }
    }

    out
}

impl SoundCloudClient {
    /// Fetches SoundCloud's Home shelves & cloud play history strictly on demand.
    ///
    /// Supports:
    /// 1. Direct `oauth_token` (`api-v2/me/play-history/contexts`, `/mixed-selections`, `/me/play-history/tracks`)
    /// 2. OAuth 2.1 Gateway (`session_id`, 90-day auto-refresh):
    ///    - Optional `web_discover_token` ("Web Discover Boost") if configured (auto-clears on 401 without touching OAuth)
    ///    - Gateway `/discover/selections` + `/discover/play-history`
    ///    - Guaranteed 100% personal taste shelves from user's own history & likes if upstream returns only generic editorial shelves
    pub async fn fetch_recommendations(
        &self,
        lang: Language,
        username: Option<&str>,
        liked_seed_tracks: &[Track],
    ) -> Result<RecommendationsData, String> {
        let has_direct = self.has_direct_token().await;
        let has_oauth = self.has_oauth_session().await;
        if !has_direct && !has_oauth {
            return Err("Sign in to load your SoundCloud recommendations".to_string());
        }

        let locale = app_locale_for_language(lang);
        let app_ver = self.current_app_version().await;
        let contexts_url =
            format!("{SC_API_V2}/me/play-history/contexts?limit=20&access=playable,preview,blocked");
        let selections_url = format!(
            "{SC_API_V2}/mixed-selections?limit=16&app_locale={locale}&app_version={app_ver}"
        );
        let history_url =
            format!("{SC_API_V2}/me/play-history/tracks?limit=50&access=playable,preview,blocked");

        let mut shelves: Vec<HomeShelf> = Vec::with_capacity(MAX_HOME_SHELVES);
        let mut recent_tracks: Vec<Track> = Vec::new();
        let mut web_discover_token_expired = false;
        let mut has_native_personalized = false;
        let mut editorial_fallback: Vec<HomeShelf> = Vec::new();
        let mut last_err: Option<String> = None;

        if has_direct {
            let (contexts_res, selections_res, history_res) = tokio::join!(
                self.api_request_json::<PlayHistoryContextsResponse>(Method::GET, &contexts_url),
                self.api_request_json::<MixedSelectionsResponse>(Method::GET, &selections_url),
                self.api_request_json::<PlayHistoryTracksResponse>(Method::GET, &history_url),
            );

            if let Ok(ctx_resp) = contexts_res {
                if let Some(history_shelf) = parse_play_history_contexts_shelf(ctx_resp, lang) {
                    shelves.push(history_shelf);
                }
            }

            match selections_res {
                Ok(sel_resp) => {
                    let remaining = MAX_HOME_SHELVES.saturating_sub(shelves.len());
                    let parsed = parse_mixed_selections_shelves(sel_resp, remaining);
                    if !parsed.personalized.is_empty() {
                        has_native_personalized = true;
                        shelves.extend(parsed.personalized);
                    }
                    editorial_fallback = parsed.editorial;
                }
                Err(e) => last_err = Some(e),
            }

            if let Ok(h_resp) = history_res {
                recent_tracks = parse_play_history_tracks(h_resp);
            }
        } else {
            // OAuth 2.1 Gateway mode (90-day auto-refreshing session).
            // Step 1: If optional Web Discover Boost token is paired, try SoundCloud Web endpoints first.
            if self.has_web_discover_token().await {
                let (contexts_res, selections_res, history_res) = tokio::join!(
                    self.api_request_web_discover_json::<PlayHistoryContextsResponse>(&contexts_url),
                    self.api_request_web_discover_json::<MixedSelectionsResponse>(&selections_url),
                    self.api_request_web_discover_json::<PlayHistoryTracksResponse>(&history_url),
                );

                match contexts_res {
                    Ok(ctx_resp) => {
                        if let Some(history_shelf) =
                            parse_play_history_contexts_shelf(ctx_resp, lang)
                        {
                            shelves.push(history_shelf);
                        }
                    }
                    Err(WebDiscoverRequestError::Unauthorized) => {
                        web_discover_token_expired = true;
                    }
                    Err(WebDiscoverRequestError::Other(_)) => {}
                }

                match selections_res {
                    Ok(sel_resp) => {
                        let remaining = MAX_HOME_SHELVES.saturating_sub(shelves.len());
                        let parsed = parse_mixed_selections_shelves(sel_resp, remaining);
                        if !parsed.personalized.is_empty() {
                            has_native_personalized = true;
                            shelves.extend(parsed.personalized);
                        }
                        editorial_fallback = parsed.editorial;
                    }
                    Err(WebDiscoverRequestError::Unauthorized) => {
                        web_discover_token_expired = true;
                    }
                    Err(WebDiscoverRequestError::Other(e)) => last_err = Some(e),
                }

                match history_res {
                    Ok(h_resp) => {
                        recent_tracks = parse_play_history_tracks(h_resp);
                    }
                    Err(WebDiscoverRequestError::Unauthorized) => {
                        web_discover_token_expired = true;
                    }
                    Err(WebDiscoverRequestError::Other(_)) => {}
                }
            }

            // Step 2: Query OAuth Gateway's native `/discover/selections` & `/discover/play-history`
            // (using the server-side auto-refreshed OAuth 2.1 token — zero cookies required).
            if !has_native_personalized || recent_tracks.is_empty() {
                let gw_sel_path = format!("/discover/selections?limit=16&app_locale={locale}");
                let gw_hist_path = "/discover/play-history?limit=50";

                let (gw_sel_res, gw_hist_res) = tokio::join!(
                    async {
                        if has_native_personalized {
                            Err("already_loaded".to_string())
                        } else {
                            self.gateway_request_json::<MixedSelectionsResponse>(
                                Method::GET,
                                &gw_sel_path,
                                None,
                            )
                            .await
                        }
                    },
                    async {
                        if !recent_tracks.is_empty() {
                            Err("already_loaded".to_string())
                        } else {
                            self.gateway_request_json::<PlayHistoryTracksResponse>(
                                Method::GET,
                                gw_hist_path,
                                None,
                            )
                            .await
                        }
                    },
                );

                if let Ok(sel_resp) = gw_sel_res {
                    let remaining = MAX_HOME_SHELVES.saturating_sub(shelves.len());
                    let parsed = parse_mixed_selections_shelves(sel_resp, remaining);
                    if !parsed.personalized.is_empty() {
                        has_native_personalized = true;
                        shelves.extend(parsed.personalized);
                    }
                    if editorial_fallback.is_empty() {
                        editorial_fallback = parsed.editorial;
                    }
                } else if let Err(e) = gw_sel_res {
                    if e != "already_loaded" && last_err.is_none() {
                        last_err = Some(e);
                    }
                }

                if let Ok(h_resp) = gw_hist_res {
                    recent_tracks = parse_play_history_tracks(h_resp);
                }
            }
        }

        if !recent_tracks.is_empty() {
            self.hydrate_stub_or_preview_tracks(&mut recent_tracks).await;
        }

        // Step 3: Guaranteed 100% Personal Taste Shelves!
        // Never dump random generic global SoundCloud editorial/chart shelves on the user
        // when we have their real cloud play history or likes.
        if !has_native_personalized {
            let mut owned_likes: Vec<Track> = Vec::new();
            let likes_slice: &[Track] = if !liked_seed_tracks.is_empty() {
                liked_seed_tracks
            } else if let Some(uid) = self.current_user_id().await {
                if let Ok((fetched, _)) = self.fetch_likes(uid, None).await {
                    owned_likes = fetched;
                }
                &owned_likes
            } else {
                &[]
            };

            let personal_shelves =
                build_personal_taste_shelves(&recent_tracks, likes_slice, username, lang);
            if !personal_shelves.is_empty() {
                let remaining = MAX_HOME_SHELVES.saturating_sub(shelves.len());
                shelves.extend(personal_shelves.into_iter().take(remaining));
            } else if shelves.is_empty() && !editorial_fallback.is_empty() {
                // Brand-new account with zero plays and zero likes: show editorial as last resort.
                let remaining = MAX_HOME_SHELVES.saturating_sub(shelves.len());
                shelves.extend(editorial_fallback.into_iter().take(remaining));
            }
        }

        if shelves.is_empty() && recent_tracks.is_empty() {
            if let Some(err) = last_err {
                return Err(err);
            }
        }

        Ok(RecommendationsData {
            shelves,
            recent_tracks,
            web_discover_token_expired,
        })
    }

    async fn fetch_related_tracks(&self, track_id: u64, limit: usize) -> Result<Vec<Track>, String> {
        let url = format!(
            "{SC_API_V2}/tracks/{track_id}/related?limit={limit}&access=playable,preview,blocked"
        );
        let resp: RelatedTracksResponse = self.api_request_json(Method::GET, &url).await?;
        Ok(resp
            .collection
            .into_iter()
            .filter_map(|raw| map_raw_track(raw, false))
            .collect())
    }

    /// Fetches an official SoundCloud Discover system playlist (`/system-playlists/{urn}`)
    /// via direct token, optional Web Discover Boost, OAuth gateway (`/discover/system-playlists/{urn}`),
    /// or public `api-v2` (for public `artist-stations:` / `track-stations:`) and batch-hydrates stubs.
    async fn fetch_system_playlist_tracks(&self, urn: &str) -> Result<Vec<Track>, String> {
        let clean_urn = sanitize_system_playlist_urn(urn)
            .ok_or_else(|| "Invalid SoundCloud system-playlist URN".to_string())?;
        let encoded_urn = urlencoding::encode(&clean_urn);
        let direct_url =
            format!("{SC_API_V2}/system-playlists/{encoded_urn}?access=playable,preview,blocked");

        let resp: SystemPlaylistResponse = if self.has_direct_token().await {
            self.api_request_json(Method::GET, &direct_url).await?
        } else {
            let mut got: Option<SystemPlaylistResponse> = None;
            let mut first_err: Option<String> = None;

            if self.has_web_discover_token().await {
                match self
                    .api_request_web_discover_json::<SystemPlaylistResponse>(&direct_url)
                    .await
                {
                    Ok(r) => got = Some(r),
                    Err(WebDiscoverRequestError::Unauthorized) => {}
                    Err(WebDiscoverRequestError::Other(e)) => first_err = Some(e),
                }
            }

            if got.is_none() && self.has_oauth_session().await {
                let gw_path = format!("/discover/system-playlists/{encoded_urn}");
                match self
                    .gateway_request_json::<SystemPlaylistResponse>(Method::GET, &gw_path, None)
                    .await
                {
                    Ok(r) => got = Some(r),
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
            }

            // Public fallback for official public stations (`artist-stations:`, `track-stations:`).
            if got.is_none() {
                match self
                    .api_request_json::<SystemPlaylistResponse>(Method::GET, &direct_url)
                    .await
                {
                    Ok(r) => got = Some(r),
                    Err(e) => {
                        return Err(first_err.unwrap_or(e));
                    }
                }
            }

            got.ok_or_else(|| first_err.unwrap_or_else(|| "Failed to load mix".to_string()))?
        };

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

    async fn fetch_seeded_mix_tracks(&self, seed_tracks: &[Track]) -> Result<Vec<Track>, String> {
        let valid_seeds: Vec<Track> = seed_tracks
            .iter()
            .filter(|t| t.id > 0)
            .take(3)
            .cloned()
            .collect();
        if valid_seeds.is_empty() {
            return Err("No seed tracks available for this mix".to_string());
        }

        // For single-track mixes, also try SoundCloud's official track-station first.
        if valid_seeds.len() == 1 {
            let seed = &valid_seeds[0];
            let station_urn = format!("soundcloud:system-playlists:track-stations:{}", seed.id);
            if let Ok(station_tracks) = self.fetch_system_playlist_tracks(&station_urn).await {
                if !station_tracks.is_empty() {
                    let mut combined = assemble_seeded_mix_tracks(
                        &valid_seeds,
                        vec![station_tracks],
                        MAX_SEEDED_MIX_TRACKS,
                    );
                    self.hydrate_stub_or_preview_tracks(&mut combined).await;
                    return Ok(combined);
                }
            }
        }

        let per_seed_limit = if valid_seeds.len() == 1 { 38 } else { 20 };
        let mut buckets: Vec<Vec<Track>> = Vec::with_capacity(valid_seeds.len());
        for seed in &valid_seeds {
            if let Ok(rel) = self.fetch_related_tracks(seed.id, per_seed_limit).await {
                if !rel.is_empty() {
                    buckets.push(rel);
                }
            }
        }

        let mut tracks = assemble_seeded_mix_tracks(&valid_seeds, buckets, MAX_SEEDED_MIX_TRACKS);
        self.hydrate_stub_or_preview_tracks(&mut tracks).await;
        if tracks.is_empty() {
            return Err("Could not load related tracks for this mix".to_string());
        }
        Ok(tracks)
    }

    /// Resolves full hydrated tracks for a native SoundCloud system playlist, playlist, album,
    /// or personalized track-seeded mix.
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
            RecommendedPlaylistSource::TrackSeededMix { seed_tracks } => {
                self.fetch_seeded_mix_tracks(seed_tracks).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: u64, title: &str, artist: &str, artist_id: u64) -> Track {
        Track {
            id,
            urn: format!("soundcloud:tracks:{id}"),
            title: title.to_string(),
            artist: artist.to_string(),
            artist_id: Some(artist_id),
            artist_urn: Some(format!("soundcloud:users:{artist_id}")),
            artist_avatar_url: None,
            duration_ms: 190_000,
            artwork_url: Some(format!("https://i1.sndcdn.com/artworks-{id}-t200x200.jpg")),
            permalink_url: None,
            track_authorization: None,
            is_go_plus: false,
            liked: true,
            created_at: None,
        }
    }

    #[test]
    fn mixed_selections_parses_string_id_system_playlists_and_separates_editorial() {
        // Mirrors SoundCloud's REAL live payload where system-playlists have a STRING `id`!
        let json = r#"{
            "collection": [
                {
                    "urn": "soundcloud:selections:personalised-curated-global",
                    "title": "Curated by SoundCloud",
                    "items": {
                        "collection": [
                            {
                                "kind": "playlist",
                                "id": 734469195,
                                "title": "Emerging Indie: Dreams",
                                "track_count": 30
                            }
                        ]
                    }
                },
                {
                    "urn": "soundcloud:selections:mixed-for-wellymode",
                    "title": "Mixed for wellymode",
                    "items": {
                        "collection": [
                            {
                                "kind": "system-playlist",
                                "id": "soundcloud:system-playlists:personalized-tracks::wellymode:99",
                                "urn": "soundcloud:system-playlists:personalized-tracks::wellymode:99",
                                "title": "Daily Drops",
                                "made_for": { "id": 1, "username": "wellymode" },
                                "calculated_artwork_url": "https://i1.sndcdn.com/artworks-daily-large.jpg",
                                "permalink_url": "https://soundcloud.com/discover/sets/personalized-tracks::wellymode:99",
                                "track_count": 30
                            },
                            {
                                "kind": "system-playlist",
                                "id": "soundcloud:system-playlists:discovery:1",
                                "title": "Mix 1",
                                "track_count": 25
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
                }
            ]
        }"#;

        let resp: MixedSelectionsResponse = serde_json::from_str(json).unwrap();
        let parsed = parse_mixed_selections_shelves(resp, MAX_HOME_SHELVES);

        assert_eq!(parsed.personalized.len(), 1);
        assert_eq!(parsed.editorial.len(), 1);
        assert_eq!(parsed.personalized[0].title, "Mixed for wellymode");
        assert_eq!(parsed.personalized[0].items.len(), 3);

        match &parsed.personalized[0].items[0] {
            HomeItem::Playlist(rp) => {
                assert_eq!(rp.playlist.title, "Daily Drops");
                assert_eq!(rp.subtitle.as_deref(), Some("Made for wellymode"));
                assert!(matches!(
                    rp.source,
                    RecommendedPlaylistSource::SystemPlaylist { ref urn }
                        if urn == "soundcloud:system-playlists:personalized-tracks::wellymode:99"
                ));
            }
            _ => panic!("expected system playlist with string id"),
        }

        // System playlist with ONLY string `id` and NO `urn` field must still parse!
        match &parsed.personalized[0].items[1] {
            HomeItem::Playlist(rp) => {
                assert_eq!(rp.playlist.title, "Mix 1");
                assert!(matches!(
                    rp.source,
                    RecommendedPlaylistSource::SystemPlaylist { ref urn }
                        if urn == "soundcloud:system-playlists:discovery:1"
                ));
            }
            _ => panic!("expected system playlist using string id as urn fallback"),
        }

        match &parsed.personalized[0].items[2] {
            HomeItem::Playlist(rp) => {
                assert_eq!(rp.playlist.id, 555123);
                assert!(rp.playlist.is_album);
                assert!(rp.source.is_regular_soundcloud_playlist());
            }
            _ => panic!("expected album"),
        }
    }

    #[test]
    fn play_history_contexts_handles_string_id_system_playlists_and_skips_likes() {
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
                        "id": "soundcloud:system-playlists:discovery:1",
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
        let shelf = parse_play_history_contexts_shelf(resp, Language::En).expect("shelf");
        assert_eq!(shelf.title, "Get back to it");
        assert_eq!(shelf.items.len(), 3);
    }

    #[test]
    fn sanitize_system_playlist_urn_blocks_traversal_and_query_injection() {
        assert_eq!(
            sanitize_system_playlist_urn(
                "soundcloud:system-playlists:personalized-tracks::user-123:456"
            )
            .as_deref(),
            Some("soundcloud:system-playlists:personalized-tracks::user-123:456")
        );
        assert!(sanitize_system_playlist_urn("soundcloud:system-playlists:").is_none());
        assert!(sanitize_system_playlist_urn("soundcloud:system-playlists:../me").is_none());
        assert!(sanitize_system_playlist_urn("soundcloud:system-playlists:a?x=1").is_none());
        assert!(sanitize_system_playlist_urn("https://evil.test/x").is_none());
    }

    #[test]
    fn personal_taste_shelves_build_from_user_history_and_likes_without_charts() {
        let recent = vec![
            sample_track(10, "Archangel", "Burial", 100),
            sample_track(20, "Two Thousand and Seventeen", "Four Tet", 200),
        ];
        let likes = vec![sample_track(30, "Windowlicker", "Aphex Twin", 300)];
        let shelves = build_personal_taste_shelves(&recent, &likes, Some("wellymode"), Language::En);
        assert_eq!(shelves.len(), 2);
        assert_eq!(shelves[0].title, "Mixed for wellymode");
        assert_eq!(shelves[1].title, "More of what you like");
        assert!(shelves[0].items.len() >= 4); // Daily, Weekly, Discovery + artist stations
        assert_eq!(shelves[1].items.len(), 3);
    }

    #[test]
    fn assemble_seeded_mix_places_seeds_first_and_caps_artist_repeats() {
        let s1 = sample_track(1, "Seed", "ArtistA", 1);
        let bucket = vec![
            sample_track(1, "Dup Seed", "ArtistA", 1),
            sample_track(2, "Rel 1", "ArtistB", 2),
            sample_track(3, "Rel 2", "ArtistB", 2),
            sample_track(4, "Rel 3 (capped)", "ArtistB", 2),
            sample_track(5, "Rel 4", "ArtistC", 3),
        ];
        let out = assemble_seeded_mix_tracks(&[s1], vec![bucket], 10);
        let ids: Vec<u64> = out.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![1, 2, 3, 5]);
    }
}
