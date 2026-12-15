//! On-demand taste-based "More of what you like" & SoundCloud play-history fetcher.
//!
//! Designed so every recommendation genuinely reflects the listener's own tastes:
//! - Never falls back to random global charts or generic genre searches.
//! - Uses multi-seed consensus ranking across up to 4 diverse seeds drawn from recent
//!   plays and liked tracks (`/tracks/{seed}/related`), rewarding tracks that connect
//!   multiple seeds while excluding already-liked/just-played tracks and capping per-artist
//!   repeats for variety.
//! - When signed in with a direct `oauth_token`, pulls `/me/play-history/tracks` and
//!   strictly-filtered personalized shelves from `/mixed-selections` (rejecting generic
//!   Charts, Trending, and editorial mood shelves).
//! - Builds Track Stations and Artist Mixes directly from the listener's recent plays &
//!   likes so the top mixes shelf works equally well in OAuth Allow and direct-token modes,
//!   with automatic fallback resolution if a system-playlist URN is unavailable.
//! - Strictly on demand (zero background timers) and strictly bounded (`MAX_REC_PLAYLISTS`,
//!   `MAX_REC_TRACKS`).

use std::collections::{HashMap, HashSet};

use reqwest::Method;
use serde::Deserialize;

use crate::api::catalog::{
    compact_artwork_url, map_raw_track, normalize_nfc, RawTrackDto, RawUserDto,
};
use crate::api::{SoundCloudClient, SC_API_V2};
use crate::models::{
    Playlist, RecommendationsData, RecommendedPlaylist, RecommendedPlaylistSource, Track,
};

pub const MAX_REC_PLAYLISTS: usize = 16;
pub const MAX_REC_TRACKS: usize = 40;
const MAX_TRACK_SEEDS: usize = 4;
const MAX_TRACKS_PER_ARTIST: usize = 2;
const RECENT_EXCLUSION_WINDOW: usize = 20;

/// Synthetic ID namespace for SoundCloud system playlists & stations lacking a numeric `id`
/// (distinct from regular SoundCloud IDs and `LOCAL_PLAYLIST_ID_BASE`).
const SYSTEM_PLAYLIST_ID_TAG: u64 = 1u64 << 62;

/// Input snapshot from UI state describing the listener's taste profile.
#[derive(Debug, Clone, Default)]
pub struct RecommendationInput {
    pub user_id: Option<u64>,
    pub user_is_go_plus: bool,
    pub recent_tracks: Vec<Track>,
    pub liked_tracks: Vec<Track>,
    pub library_tracks: Vec<Track>,
    pub recent_only: bool,
    pub focus_track: Option<Track>,
    pub refresh_step: usize,
}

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
struct RelatedTracksResponse {
    #[serde(default)]
    collection: Vec<RawTrackDto>,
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

fn norm_artist_key(artist: &str) -> String {
    artist.trim().to_ascii_lowercase()
}

/// Returns true if a `/mixed-selections` shelf clearly represents generic global charts,
/// trending lists, or editorial mood playlists rather than personalized taste mixes.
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

fn is_personalized_selection(sel: &SelectionDto) -> bool {
    let fields = [
        sel.urn.as_deref().unwrap_or(""),
        sel.tracking_feature_name.as_deref().unwrap_or(""),
        sel.style.as_deref().unwrap_or(""),
        sel.title.as_deref().unwrap_or(""),
        sel.short_title.as_deref().unwrap_or(""),
    ];
    if fields.iter().any(|f| is_generic_shelf_text(f)) {
        return false;
    }
    fields.iter().any(|f| is_personalized_text(f))
}

fn is_personalized_item(item: &MixedPlaylistItemDto) -> bool {
    if let Some(urn) = item.urn.as_deref() {
        let l = urn.to_ascii_lowercase();
        if l.contains("personalized-tracks")
            || l.contains("track-stations")
            || l.contains("artist-stations")
            || l.contains("daily-drop")
            || l.contains("weekly")
            || l.contains("the-upload")
            || l.contains("more-of-what-you-like")
        {
            return true;
        }
    }
    false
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
        .unwrap_or_else(|| {
            if is_system {
                "SoundCloud".to_string()
            } else {
                "Mixed for you".to_string()
            }
        });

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

    let source = if is_system {
        if let Some(urn) = urn_clean {
            RecommendedPlaylistSource::SystemPlaylist {
                urn,
                fallback_track_id: tracks.first().map(|t| t.id),
                fallback_artist_id: creator_id,
            }
        } else {
            RecommendedPlaylistSource::SoundCloudPlaylist
        }
    } else {
        RecommendedPlaylistSource::SoundCloudPlaylist
    };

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
        source,
        subtitle,
    })
}

/// Parses `/mixed-selections` keeping ONLY genuinely personalized taste shelves/items
/// (rejecting global Charts, Trending, and generic mood/editorial shelves).
fn parse_personalized_mixed_selections(
    resp: MixedSelectionsResponse,
    max_playlists: usize,
) -> Vec<RecommendedPlaylist> {
    let mut playlists = Vec::with_capacity(max_playlists.min(16));
    let mut seen_pl_ids = HashSet::with_capacity(max_playlists);
    let mut seen_pl_urns = HashSet::with_capacity(max_playlists);

    for selection in resp.collection {
        let shelf_ok = is_personalized_selection(&selection);
        let sec_title = selection
            .short_title
            .as_deref()
            .or(selection.title.as_deref());
        let Some(items) = selection.items else {
            continue;
        };
        for item in items.collection {
            if playlists.len() >= max_playlists {
                break;
            }
            if !shelf_ok && !is_personalized_item(&item) {
                continue;
            }
            let Some(rec) = map_mixed_playlist_item(item, sec_title) else {
                continue;
            };
            if let RecommendedPlaylistSource::SystemPlaylist { ref urn, .. } = rec.source {
                if !seen_pl_urns.insert(urn.clone()) {
                    continue;
                }
            }
            if !seen_pl_ids.insert(rec.playlist.id) {
                continue;
            }
            playlists.push(rec);
        }
        if playlists.len() >= max_playlists {
            break;
        }
    }

    playlists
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

/// Picks up to `limit` tracks from `pool` starting at `offset` (wrapping around),
/// preferring artists not yet in `used_artists` and skipping tracks in `used_ids`.
fn pick_diverse_from_pool(
    pool: &[Track],
    offset: usize,
    limit: usize,
    used_ids: &mut HashSet<u64>,
    used_artists: &mut HashSet<String>,
    out: &mut Vec<Track>,
) {
    if pool.is_empty() || limit == 0 {
        return;
    }
    let len = pool.len();
    let start = offset % len;
    let mut added = 0usize;

    // Pass 1: distinct artists for breadth across user's taste.
    for step in 0..len {
        if added >= limit {
            break;
        }
        let t = &pool[(start + step) % len];
        if t.id == 0 || used_ids.contains(&t.id) {
            continue;
        }
        let artist_key = norm_artist_key(&t.artist);
        if !artist_key.is_empty() && used_artists.contains(&artist_key) {
            continue;
        }
        used_ids.insert(t.id);
        if !artist_key.is_empty() {
            used_artists.insert(artist_key);
        }
        out.push(t.clone());
        added += 1;
    }

    // Pass 2: if pool had fewer distinct artists than requested, allow same artist.
    if added < limit {
        for step in 0..len {
            if added >= limit {
                break;
            }
            let t = &pool[(start + step) % len];
            if t.id == 0 || !used_ids.insert(t.id) {
                continue;
            }
            out.push(t.clone());
            added += 1;
        }
    }
}

/// Selects up to `MAX_TRACK_SEEDS` diverse seed tracks from the user's recent plays,
/// liked tracks, and library, rotating cleanly across `refresh_step`.
fn select_taste_seeds(
    recent: &[Track],
    likes: &[Track],
    library: &[Track],
    recent_only: bool,
    focus_track: Option<&Track>,
    refresh_step: usize,
) -> Vec<Track> {
    if let Some(focus) = focus_track {
        if focus.id > 0 {
            return vec![focus.clone()];
        }
    }

    let mut seeds = Vec::with_capacity(MAX_TRACK_SEEDS);
    let mut used_ids = HashSet::with_capacity(MAX_TRACK_SEEDS);
    let mut used_artists = HashSet::with_capacity(MAX_TRACK_SEEDS);

    if recent_only {
        let off = refresh_step.saturating_mul(2);
        pick_diverse_from_pool(
            recent,
            off,
            MAX_TRACK_SEEDS,
            &mut used_ids,
            &mut used_artists,
            &mut seeds,
        );
        return seeds;
    }

    // Blended mode: up to 2 recent plays (so current vibe leads) + remaining from likes.
    let recent_quota = if likes.is_empty() && library.is_empty() {
        MAX_TRACK_SEEDS
    } else {
        2
    };
    let recent_window = recent.len().min(20);
    if recent_window > 0 {
        let recent_off = if refresh_step == 0 {
            0
        } else {
            refresh_step % recent_window
        };
        pick_diverse_from_pool(
            &recent[..recent_window],
            recent_off,
            recent_quota,
            &mut used_ids,
            &mut used_artists,
            &mut seeds,
        );
    }

    let likes_window = likes.len().min(60);
    if likes_window > 0 && seeds.len() < MAX_TRACK_SEEDS {
        let likes_off = (refresh_step.saturating_mul(3)) % likes_window;
        pick_diverse_from_pool(
            &likes[..likes_window],
            likes_off,
            MAX_TRACK_SEEDS - seeds.len(),
            &mut used_ids,
            &mut used_artists,
            &mut seeds,
        );
    }

    if seeds.len() < MAX_TRACK_SEEDS && !library.is_empty() {
        let lib_off = (refresh_step.saturating_mul(2)) % library.len();
        pick_diverse_from_pool(
            library,
            lib_off,
            MAX_TRACK_SEEDS - seeds.len(),
            &mut used_ids,
            &mut used_artists,
            &mut seeds,
        );
    }

    // If likes had fewer than needed, top up with additional recent plays.
    if seeds.len() < MAX_TRACK_SEEDS && recent.len() > seeds.len() {
        pick_diverse_from_pool(
            recent,
            refresh_step,
            MAX_TRACK_SEEDS - seeds.len(),
            &mut used_ids,
            &mut used_artists,
            &mut seeds,
        );
    }

    seeds
}

/// Multi-seed consensus ranker:
/// - Rewards tracks independently recommended by 2+ of the user's seeds.
/// - Excludes seed tracks, already-liked tracks, and very recent plays so results are
///   fresh discoveries within the user's taste.
/// - Gives a modest boost to new tracks by familiar artists while capping at
///   `MAX_TRACKS_PER_ARTIST` for variety.
/// - Deprioritizes 30s Go+ previews for non-Go+ listeners and very short clips.
fn rank_related_tracks(
    related_lists: Vec<Vec<Track>>,
    seed_ids: &HashSet<u64>,
    liked_ids: &HashSet<u64>,
    recent_ids: &HashSet<u64>,
    familiar_artists: &HashSet<String>,
    user_is_go_plus: bool,
    cap: usize,
) -> Vec<Track> {
    struct Candidate {
        track: Track,
        score: i32,
        seed_mask: u8,
        best_rank: usize,
    }

    let build_ranked = |exclude_likes_and_recent: bool| -> Vec<Track> {
        let mut map: HashMap<u64, Candidate> = HashMap::new();

        for (seed_idx, list) in related_lists.iter().enumerate() {
            let bit = 1u8 << (seed_idx.min(7));
            for (rank, track) in list.iter().enumerate() {
                if track.id == 0 || seed_ids.contains(&track.id) {
                    continue;
                }
                if exclude_likes_and_recent
                    && (liked_ids.contains(&track.id) || recent_ids.contains(&track.id))
                {
                    continue;
                }
                if track.duration_ms > 0 && track.duration_ms < 35_000 && !track.is_go_plus {
                    continue;
                }

                let rank_pts = (28usize.saturating_sub(rank)) as i32;
                map.entry(track.id)
                    .and_modify(|c| {
                        c.score += rank_pts;
                        c.seed_mask |= bit;
                        c.best_rank = c.best_rank.min(rank);
                    })
                    .or_insert_with(|| Candidate {
                        track: track.clone(),
                        score: rank_pts,
                        seed_mask: bit,
                        best_rank: rank,
                    });
            }
        }

        let mut scored: Vec<(i32, usize, Track)> = map
            .into_values()
            .map(|c| {
                let seed_hits = c.seed_mask.count_ones() as i32;
                let mut total = c.score + (seed_hits - 1) * 40;
                let artist_key = norm_artist_key(&c.track.artist);
                if !artist_key.is_empty() && familiar_artists.contains(&artist_key) {
                    total += 10;
                }
                if c.track.is_go_plus && !user_is_go_plus {
                    total -= 28;
                }
                if c.track.duration_ms > 20 * 60_000 {
                    total -= 12;
                }
                (total, c.best_rank, c.track)
            })
            .collect();

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.id.cmp(&b.2.id))
        });

        let mut out = Vec::with_capacity(cap.min(scored.len()));
        let mut artist_counts: HashMap<String, usize> = HashMap::new();
        for (_, _, track) in scored {
            if out.len() >= cap {
                break;
            }
            let key = norm_artist_key(&track.artist);
            let cnt = artist_counts.entry(key).or_insert(0);
            if *cnt >= MAX_TRACKS_PER_ARTIST {
                continue;
            }
            *cnt += 1;
            out.push(track);
        }
        out
    };

    let strict = build_ranked(true);
    if strict.len() >= 10 {
        return strict;
    }

    // If user already liked nearly every related track, top up from the relaxed pass
    // (still strictly inside their related graph and never including seed tracks).
    let mut out = strict;
    let mut seen: HashSet<u64> = out.iter().map(|t| t.id).collect();
    for track in build_ranked(false) {
        if out.len() >= cap {
            break;
        }
        if seen.insert(track.id) {
            out.push(track);
        }
    }
    out
}

/// Builds personalized Track Station and Artist Mix cards directly from the user's
/// seeds and most-listened/liked artists.
fn build_taste_stations(
    seeds: &[Track],
    recent: &[Track],
    likes: &[Track],
    existing: Vec<RecommendedPlaylist>,
    max_playlists: usize,
) -> Vec<RecommendedPlaylist> {
    let mut out = Vec::with_capacity(max_playlists);
    let mut seen_ids = HashSet::with_capacity(max_playlists);
    let mut seen_urns = HashSet::with_capacity(max_playlists);

    for rec in existing {
        if out.len() >= max_playlists {
            break;
        }
        if let RecommendedPlaylistSource::SystemPlaylist { ref urn, .. } = rec.source {
            if !seen_urns.insert(urn.clone()) {
                continue;
            }
        }
        if seen_ids.insert(rec.playlist.id) {
            out.push(rec);
        }
    }

    // 1. Track Stations for each chosen seed track.
    for seed in seeds {
        if out.len() >= max_playlists {
            break;
        }
        let urn = format!("soundcloud:system-playlists:track-stations:{}", seed.id);
        if !seen_urns.insert(urn.clone()) {
            continue;
        }
        let id = synthetic_system_playlist_id(&urn);
        if !seen_ids.insert(id) {
            continue;
        }
        out.push(RecommendedPlaylist {
            playlist: Playlist {
                id,
                title: seed.title.clone(),
                creator: seed.artist.clone(),
                creator_id: seed.artist_id,
                is_album: false,
                is_local: false,
                artwork_url: seed.artwork_url.clone(),
                track_count: 0,
                tracks: Vec::new(),
            },
            source: RecommendedPlaylistSource::SystemPlaylist {
                urn,
                fallback_track_id: Some(seed.id),
                fallback_artist_id: seed.artist_id,
            },
            subtitle: Some(format!("Station · {}", seed.artist)),
        });
    }

    // 2. Artist Mixes for top recurring artists across recent plays (2x weight) & likes (1x).
    struct ArtistStat {
        id: u64,
        name: String,
        score: usize,
        artwork_url: Option<String>,
        seed_track_id: u64,
    }
    let mut artist_stats: HashMap<u64, ArtistStat> = HashMap::new();
    let mut accumulate = |tracks: &[Track], weight: usize| {
        for t in tracks {
            let Some(aid) = t.artist_id else {
                continue;
            };
            if t.artist.trim().is_empty() || t.artist == "Unknown Artist" {
                continue;
            }
            artist_stats
                .entry(aid)
                .and_modify(|s| {
                    s.score += weight;
                    if s.artwork_url.is_none() {
                        s.artwork_url = t.artist_avatar_url.clone().or_else(|| t.artwork_url.clone());
                    }
                })
                .or_insert_with(|| ArtistStat {
                    id: aid,
                    name: t.artist.clone(),
                    score: weight,
                    artwork_url: t.artist_avatar_url.clone().or_else(|| t.artwork_url.clone()),
                    seed_track_id: t.id,
                });
        }
    };
    accumulate(recent, 2);
    accumulate(likes, 1);

    let mut top_artists: Vec<ArtistStat> = artist_stats.into_values().collect();
    top_artists.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.id.cmp(&b.id)));

    for artist in top_artists.into_iter().take(6) {
        if out.len() >= max_playlists {
            break;
        }
        let urn = format!("soundcloud:system-playlists:artist-stations:{}", artist.id);
        if !seen_urns.insert(urn.clone()) {
            continue;
        }
        let id = synthetic_system_playlist_id(&urn);
        if !seen_ids.insert(id) {
            continue;
        }
        out.push(RecommendedPlaylist {
            playlist: Playlist {
                id,
                title: format!("{} Mix", artist.name),
                creator: artist.name.clone(),
                creator_id: Some(artist.id),
                is_album: false,
                is_local: false,
                artwork_url: artist.artwork_url,
                track_count: 0,
                tracks: Vec::new(),
            },
            source: RecommendedPlaylistSource::SystemPlaylist {
                urn,
                fallback_track_id: Some(artist.seed_track_id),
                fallback_artist_id: Some(artist.id),
            },
            subtitle: Some(format!("More like {}", artist.name)),
        });
    }

    out
}

fn format_basis_label(seeds: &[Track], focus_track: Option<&Track>, recent_only: bool) -> Option<String> {
    if let Some(focus) = focus_track {
        return Some(format!("Based on \"{}\" by {}", focus.title, focus.artist));
    }
    let mut names: Vec<&str> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for s in seeds {
        let clean = s.artist.trim();
        if clean.is_empty() || clean == "Unknown Artist" {
            continue;
        }
        if seen.insert(clean.to_ascii_lowercase()) {
            names.push(clean);
        }
    }
    if names.is_empty() {
        return None;
    }
    let prefix = if recent_only {
        "From recent plays · "
    } else {
        "Based on "
    };
    let body = match names.len() {
        1 => names[0].to_string(),
        2 => format!("{} and {}", names[0], names[1]),
        3 => format!("{}, {}, and {}", names[0], names[1], names[2]),
        n => format!("{}, {}, and {} more", names[0], names[1], n - 2),
    };
    Some(format!("{prefix}{body}"))
}

impl SoundCloudClient {
    /// Fetches the signed-in user's SoundCloud cloud play history (`/me/play-history/tracks`).
    /// Only works with a direct `oauth_token`; returns empty `Ok(Vec::new())` otherwise.
    pub async fn fetch_remote_play_history(&self, limit: usize) -> Result<Vec<Track>, String> {
        if !self.has_direct_token().await {
            return Ok(Vec::new());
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

    /// Fetches taste-accurate "More of what you like" playlists/stations (top) and
    /// multi-seed consensus ranked tracks (bottom) strictly on demand.
    pub async fn fetch_recommendations(
        &self,
        mut input: RecommendationInput,
    ) -> Result<RecommendationsData, String> {
        let has_direct = self.has_direct_token().await;

        // 1. Direct token: concurrently pull SoundCloud's own personalized `/mixed-selections`
        //    (strictly filtered!) and `/me/play-history/tracks`.
        let (mixed_playlists, remote_history) = if has_direct {
            let mixed_url = format!(
                "{SC_API_V2}/mixed-selections?variant_ids=&limit=20&linked_partitioning=1"
            );
            let hist_url = format!(
                "{SC_API_V2}/me/play-history/tracks?limit=25&access=playable,preview,blocked"
            );
            let (mixed_res, hist_res) = tokio::join!(
                self.api_request_json::<MixedSelectionsResponse>(Method::GET, &mixed_url),
                self.api_request_json::<PlayHistoryResponse>(Method::GET, &hist_url),
            );
            let pls = mixed_res
                .map(|r| parse_personalized_mixed_selections(r, 8))
                .unwrap_or_default();
            let hist = hist_res.map(parse_play_history).unwrap_or_default();
            (pls, hist)
        } else {
            (Vec::new(), Vec::new())
        };

        // Merge cloud play history into the recent pool so web/mobile listens immediately shape seeds.
        if !remote_history.is_empty() {
            let mut seen_recent: HashSet<u64> =
                input.recent_tracks.iter().map(|t| t.id).collect();
            for t in &remote_history {
                if seen_recent.insert(t.id) {
                    input.recent_tracks.push(t.clone());
                }
            }
        }

        // 2. Cold-start protection: if local likes haven't finished loading yet when the user
        //    opens this tab, fetch their first page of SoundCloud likes right now so we NEVER
        //    fall back to unpersonalized content.
        if input.focus_track.is_none()
            && input.liked_tracks.is_empty()
            && input.recent_tracks.is_empty()
            && input.library_tracks.is_empty()
        {
            if let Some(uid) = input.user_id {
                if let Ok((likes_page, _)) = self.fetch_likes(uid, None).await {
                    input.liked_tracks = likes_page;
                }
            }
        }

        // 3. Pick up to 4 diverse seeds reflecting current listening + likes.
        let seeds = select_taste_seeds(
            &input.recent_tracks,
            &input.liked_tracks,
            &input.library_tracks,
            input.recent_only,
            input.focus_track.as_ref(),
            input.refresh_step,
        );

        let playlists = build_taste_stations(
            &seeds,
            &input.recent_tracks,
            &input.liked_tracks,
            mixed_playlists,
            MAX_REC_PLAYLISTS,
        );

        if seeds.is_empty() {
            return Ok(RecommendationsData {
                playlists,
                tracks: Vec::new(),
                basis_label: None,
                remote_history,
            });
        }

        // 4. Concurrently fetch SoundCloud's `/tracks/{seed}/related` for each chosen seed.
        let per_seed_limit = if seeds.len() == 1 { 40 } else { 24 };
        let fetch_one = |seed_opt: Option<u64>| async move {
            let id = seed_opt?;
            let url = format!(
                "{SC_API_V2}/tracks/{id}/related?limit={per_seed_limit}&access=playable,preview,blocked"
            );
            Some(
                self.api_request_json::<RelatedTracksResponse>(Method::GET, &url)
                    .await,
            )
        };

        let s0 = seeds.first().map(|t| t.id);
        let s1 = seeds.get(1).map(|t| t.id);
        let s2 = seeds.get(2).map(|t| t.id);
        let s3 = seeds.get(3).map(|t| t.id);

        let (r0, r1, r2, r3) =
            tokio::join!(fetch_one(s0), fetch_one(s1), fetch_one(s2), fetch_one(s3));

        let mut last_err: Option<String> = None;
        let mut related_lists: Vec<Vec<Track>> = Vec::with_capacity(seeds.len());
        for res_opt in [r0, r1, r2, r3] {
            if let Some(res) = res_opt {
                match res {
                    Ok(resp) => {
                        let mapped: Vec<Track> = resp
                            .collection
                            .into_iter()
                            .filter_map(|raw| map_raw_track(raw, false))
                            .collect();
                        if !mapped.is_empty() {
                            related_lists.push(mapped);
                        }
                    }
                    Err(e) => {
                        if last_err.is_none() {
                            last_err = Some(e);
                        }
                    }
                }
            }
        }

        if related_lists.is_empty() && playlists.is_empty() {
            return Err(last_err.unwrap_or_else(|| "Could not load recommendations".to_string()));
        }

        let seed_ids: HashSet<u64> = seeds.iter().map(|t| t.id).collect();
        let liked_ids: HashSet<u64> = input.liked_tracks.iter().map(|t| t.id).collect();
        let recent_ids: HashSet<u64> = input
            .recent_tracks
            .iter()
            .take(RECENT_EXCLUSION_WINDOW)
            .map(|t| t.id)
            .collect();
        let familiar_artists: HashSet<String> = input
            .recent_tracks
            .iter()
            .chain(input.liked_tracks.iter())
            .map(|t| norm_artist_key(&t.artist))
            .filter(|a| !a.is_empty() && a != "unknown artist")
            .collect();

        let mut tracks = rank_related_tracks(
            related_lists,
            &seed_ids,
            &liked_ids,
            &recent_ids,
            &familiar_artists,
            input.user_is_go_plus,
            MAX_REC_TRACKS,
        );

        self.hydrate_stub_or_preview_tracks(&mut tracks).await;

        let basis_label = format_basis_label(&seeds, input.focus_track.as_ref(), input.recent_only);

        Ok(RecommendationsData {
            playlists,
            tracks,
            basis_label,
            remote_history,
        })
    }

    async fn fetch_related_tracks_flat(&self, track_id: u64, limit: usize) -> Result<Vec<Track>, String> {
        let url = format!(
            "{SC_API_V2}/tracks/{track_id}/related?limit={limit}&access=playable,preview,blocked"
        );
        let resp: RelatedTracksResponse = self.api_request_json(Method::GET, &url).await?;
        let mut tracks: Vec<Track> = resp
            .collection
            .into_iter()
            .filter_map(|raw| map_raw_track(raw, false))
            .collect();
        self.hydrate_stub_or_preview_tracks(&mut tracks).await;
        Ok(tracks)
    }

    /// Loads full hydrated tracks for a recommended playlist or station card,
    /// seamlessly falling back to `/tracks/{seed}/related` or artist top tracks
    /// if SoundCloud's `/system-playlists/{urn}` endpoint is unavailable.
    pub async fn fetch_recommended_playlist_tracks(
        &self,
        playlist_id: u64,
        source: &RecommendedPlaylistSource,
    ) -> Result<Vec<Track>, String> {
        let RecommendedPlaylistSource::SystemPlaylist {
            urn,
            fallback_track_id,
            fallback_artist_id,
        } = source
        else {
            return self.fetch_playlist_tracks(playlist_id).await;
        };

        let encoded = urlencoding::encode(urn);
        let url = format!(
            "{SC_API_V2}/system-playlists/{encoded}?representation=full&access=playable,preview,blocked"
        );

        let sys_res = self
            .api_request_json::<MixedPlaylistItemDto>(Method::GET, &url)
            .await;

        if let Ok(raw) = sys_res {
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
            if !tracks.is_empty() {
                self.hydrate_stub_or_preview_tracks(&mut tracks).await;
                return Ok(tracks);
            }
        }

        // Seamless station fallback: build the mix from artist top tracks + related graph.
        let is_artist_station = urn.contains("artist-stations");
        if is_artist_station {
            if let Some(aid) = *fallback_artist_id {
                let (top_res, rel_res) = tokio::join!(
                    self.fetch_user_top_tracks(aid),
                    async {
                        if let Some(tid) = *fallback_track_id {
                            self.fetch_related_tracks_flat(tid, 24).await.ok()
                        } else {
                            None
                        }
                    }
                );
                let top = top_res.unwrap_or_default();
                let rel = rel_res.unwrap_or_default();
                let mut combined = Vec::with_capacity(35);
                let mut seen = HashSet::with_capacity(35);
                let max_len = top.len().max(rel.len());
                for i in 0..max_len {
                    if combined.len() >= 35 {
                        break;
                    }
                    if let Some(t) = top.get(i) {
                        if seen.insert(t.id) {
                            combined.push(t.clone());
                        }
                    }
                    if combined.len() >= 35 {
                        break;
                    }
                    if let Some(t) = rel.get(i) {
                        if seen.insert(t.id) {
                            combined.push(t.clone());
                        }
                    }
                }
                if !combined.is_empty() {
                    self.hydrate_stub_or_preview_tracks(&mut combined).await;
                    return Ok(combined);
                }
            }
        }

        if let Some(tid) = *fallback_track_id {
            let tracks = self.fetch_related_tracks_flat(tid, 35).await?;
            if !tracks.is_empty() {
                return Ok(tracks);
            }
        }

        Err("Could not load tracks for this mix".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_track(id: u64, artist: &str, artist_id: u64) -> Track {
        Track {
            id,
            urn: format!("soundcloud:tracks:{id}"),
            title: format!("Track {id}"),
            artist: artist.to_string(),
            artist_id: Some(artist_id),
            artist_urn: Some(format!("soundcloud:users:{artist_id}")),
            artist_avatar_url: None,
            duration_ms: 180_000,
            artwork_url: None,
            permalink_url: None,
            track_authorization: None,
            is_go_plus: false,
            liked: false,
            created_at: None,
        }
    }

    #[test]
    fn mixed_selections_filter_keeps_personalized_and_rejects_global_charts_and_moods() {
        let json = r#"{
            "collection": [
                {
                    "urn": "soundcloud:selections:charts-top",
                    "title": "Charts: Top 50",
                    "items": {
                        "collection": [
                            {
                                "kind": "playlist",
                                "id": 111,
                                "title": "Top 50: All music genres"
                            }
                        ]
                    }
                },
                {
                    "urn": "soundcloud:selections:mood-chill",
                    "title": "Chill",
                    "items": {
                        "collection": [
                            {
                                "kind": "playlist",
                                "id": 222,
                                "title": "Lo-Fi Chill"
                            }
                        ]
                    }
                },
                {
                    "urn": "soundcloud:selections:more-of-what-you-like",
                    "title": "More of what you like",
                    "short_title": "Mixed for you",
                    "items": {
                        "collection": [
                            {
                                "kind": "system-playlist",
                                "urn": "soundcloud:system-playlists:personalized-tracks::123:0",
                                "title": "Daily Drop",
                                "calculated_artwork_url": "https://i1.sndcdn.com/artworks-abc-t500x500.jpg",
                                "track_count": 20,
                                "tracks": []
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
        let playlists = parse_personalized_mixed_selections(parsed, MAX_REC_PLAYLISTS);

        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].playlist.title, "Daily Drop");
        assert_eq!(playlists[0].subtitle.as_deref(), Some("Mixed for you"));
        assert_eq!(
            playlists[0].playlist.artwork_url.as_deref(),
            Some("https://i1.sndcdn.com/artworks-abc-t200x200.jpg")
        );
        assert!(matches!(
            playlists[0].source,
            RecommendedPlaylistSource::SystemPlaylist { ref urn, .. }
            if urn == "soundcloud:system-playlists:personalized-tracks::123:0"
        ));
    }

    #[test]
    fn rank_related_tracks_boosts_multi_seed_consensus_excludes_likes_and_caps_artist() {
        let mut go_plus_preview = dummy_track(90, "PreviewGuy", 90);
        go_plus_preview.is_go_plus = true;

        let list_a = vec![
            dummy_track(1, "SeedArtist", 1),   // seed -> excluded
            dummy_track(2, "LikedArtist", 2),  // already liked -> excluded
            dummy_track(10, "SoloA", 10),      // rank 2 in A only
            dummy_track(20, "Consensus", 20),  // rank 3 in A AND rank 2 in B -> top!
            dummy_track(30, "Spammer", 30),
            dummy_track(31, "Spammer", 30),
            dummy_track(32, "Spammer", 30),    // 3rd track by Spammer -> capped
            go_plus_preview,
        ];
        let list_b = vec![
            dummy_track(40, "SoloB", 40),
            dummy_track(41, "RecentPlay", 41), // recently played -> excluded
            dummy_track(20, "Consensus", 20),  // consensus match!
        ];

        let seeds: HashSet<u64> = [1].into_iter().collect();
        let likes: HashSet<u64> = [2].into_iter().collect();
        let recent: HashSet<u64> = [41].into_iter().collect();
        let familiar: HashSet<String> = HashSet::new();

        // Need >= 10 candidates or check strict ordering with enough filler.
        let mut list_c = Vec::new();
        for id in 100..112 {
            list_c.push(dummy_track(id, &format!("Fill{id}"), id));
        }

        let ranked = rank_related_tracks(
            vec![list_a, list_b, list_c],
            &seeds,
            &likes,
            &recent,
            &familiar,
            false,
            20,
        );

        let ids: Vec<u64> = ranked.iter().map(|t| t.id).collect();
        assert_eq!(ids[0], 20, "multi-seed consensus track must rank #1");
        assert!(!ids.contains(&1), "seed track excluded");
        assert!(!ids.contains(&2), "already liked track excluded");
        assert!(!ids.contains(&41), "recently played track excluded");
        let spammer_count = ranked.iter().filter(|t| t.artist == "Spammer").count();
        assert!(spammer_count <= MAX_TRACKS_PER_ARTIST);
    }

    #[test]
    fn select_taste_seeds_blends_recent_and_likes_with_artist_diversity_and_rotation() {
        let recent = vec![
            dummy_track(1, "Alpha", 1),
            dummy_track(2, "Alpha", 1), // duplicate artist
            dummy_track(3, "Beta", 2),
        ];
        let likes = vec![
            dummy_track(10, "Gamma", 3),
            dummy_track(11, "Delta", 4),
            dummy_track(12, "Epsilon", 5),
            dummy_track(13, "Zeta", 6),
        ];

        let s0 = select_taste_seeds(&recent, &likes, &[], false, None, 0);
        assert_eq!(s0.len(), 4);
        assert_eq!(s0[0].id, 1);
        assert_eq!(s0[1].id, 3, "should pick distinct artist Beta over second Alpha");
        assert_eq!(s0[2].id, 10);
        assert_eq!(s0[3].id, 11);

        let s1 = select_taste_seeds(&recent, &likes, &[], false, None, 1);
        assert_eq!(s1.len(), 4);
        assert_ne!(
            s0.iter().map(|t| t.id).collect::<Vec<_>>(),
            s1.iter().map(|t| t.id).collect::<Vec<_>>(),
            "refresh_step rotation should pick fresh seeds"
        );
    }

    #[test]
    fn build_taste_stations_creates_track_and_artist_stations() {
        let seeds = vec![dummy_track(101, "NightClub", 50)];
        let likes = vec![
            dummy_track(101, "NightClub", 50),
            dummy_track(102, "NightClub", 50),
            dummy_track(103, "DreamWave", 60),
        ];
        let stations = build_taste_stations(&seeds, &[], &likes, Vec::new(), MAX_REC_PLAYLISTS);
        assert!(stations.len() >= 3);
        assert_eq!(stations[0].subtitle.as_deref(), Some("Station · NightClub"));
        assert!(stations
            .iter()
            .any(|s| s.playlist.title == "NightClub Mix"));
        assert!(stations
            .iter()
            .any(|s| s.playlist.title == "DreamWave Mix"));
    }

    #[test]
    fn parses_play_history_wrapped_and_direct_entries() {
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
