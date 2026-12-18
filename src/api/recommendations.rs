//! On-demand "Made for you" recommendation engine powered directly by SoundCloud's
//! official Discover system playlists and related-track graph — with zero browser cookies
//! required.
//!
//! - Works identically for every user (one-click OAuth Allow, direct token, or guest with
//!   local play history) without ever requiring SoundCloud browser cookies:
//!   - Resolves SoundCloud's official public `discover/sets` system playlists
//!     (`soundcloud:system-playlists:artist-stations:{id}` and
//!     `soundcloud:system-playlists:track-stations:{id}` — 50-track official SoundCloud
//!     algorithmic mixes with real `permalink_url` share links) via public `client_id`.
//!   - Synthesizes `Daily Mix` and `Discovery Mix` playlists from the listener's recent plays,
//!     likes, and multi-seed `/tracks/{seed}/related` consensus (excluding already-liked and
//!     recently-played tracks, capping per-artist repeats, never falling back to generic charts).
//!   - When signed in with a direct `oauth_token`, additionally pulls SoundCloud's personal
//!     `/mixed-selections` shelves (strictly filtering out generic Charts/Trending/Moods).
//!   - Strictly on demand (zero background timers) and strictly bounded (`MAX_REC_PLAYLISTS`,
//!     `MAX_REC_TRACKS`).

use std::collections::{HashMap, HashSet};

use reqwest::Method;
use serde::Deserialize;

use crate::api::catalog::{compact_artwork_url, map_raw_track, normalize_nfc, RawTrackDto, RawUserDto};
use crate::api::{SoundCloudClient, SC_API_V2};
use crate::models::{
    Playlist, RecommendationsData, RecommendedPlaylist, RecommendedPlaylistSource, Track,
};

pub const MAX_REC_PLAYLISTS: usize = 16;
pub const MAX_REC_TRACKS: usize = 40;
const MAX_TRACK_SEEDS: usize = 4;
const MAX_TRACKS_PER_ARTIST: usize = 2;
const RECENT_EXCLUSION_WINDOW: usize = 20;

/// Synthetic ID namespace for generated Track Stations and Artist Mixes
/// (distinct from regular SoundCloud IDs and `LOCAL_PLAYLIST_ID_BASE`).
const STATION_PLAYLIST_ID_TAG: u64 = 1u64 << 62;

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
struct RelatedTracksResponse {
    #[serde(default)]
    collection: Vec<RawTrackDto>,
}

#[derive(Debug, Deserialize)]
struct SystemPlaylistResponse {
    #[serde(default)]
    tracks: Vec<RawTrackDto>,
}

#[derive(Debug, Deserialize)]
struct MixedSelectionsResponse {
    #[serde(default)]
    collection: Vec<SelectionDto>,
}

#[derive(Debug, Deserialize)]
struct SelectionDto {
    urn: Option<String>,
    tracking_feature_name: Option<String>,
    title: Option<String>,
    short_title: Option<String>,
    items: Option<SelectionItemsDto>,
}

#[derive(Debug, Deserialize)]
struct SelectionItemsDto {
    #[serde(default)]
    collection: Vec<MixedPlaylistItemDto>,
}

#[derive(Debug, Deserialize)]
struct MixedPlaylistItemDto {
    id: Option<u64>,
    urn: Option<String>,
    title: Option<String>,
    short_title: Option<String>,
    description: Option<String>,
    short_description: Option<String>,
    permalink_url: Option<String>,
    artwork_url: Option<String>,
    calculated_artwork_url: Option<String>,
    track_count: Option<usize>,
    user: Option<RawUserDto>,
    #[serde(default)]
    tracks: Vec<RawTrackDto>,
}

fn is_generic_shelf_text(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    [
        "charts",
        "top 50",
        "trending",
        "new & hot",
        "new and hot",
        "moods",
        "workout",
        "party",
        "chill",
        "study",
        "focus",
        "sleep",
        "curated",
    ]
    .iter()
    .any(|kw| l.contains(kw))
}

fn is_personalized_text(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    [
        "mixed for you",
        "made for you",
        "more of what you like",
        "daily drop",
        "weekly",
        "the upload",
        "personalized",
        "because you liked",
        "stations",
        "for you",
    ]
    .iter()
    .any(|kw| l.contains(kw))
}

fn parse_personalized_mixed_selections(
    resp: MixedSelectionsResponse,
    max_playlists: usize,
) -> Vec<RecommendedPlaylist> {
    let mut out = Vec::new();
    let mut seen_ids = HashSet::new();
    for sel in resp.collection {
        let fields = [
            sel.urn.as_deref().unwrap_or(""),
            sel.tracking_feature_name.as_deref().unwrap_or(""),
            sel.title.as_deref().unwrap_or(""),
            sel.short_title.as_deref().unwrap_or(""),
        ];
        if fields.iter().any(|f| is_generic_shelf_text(f)) {
            continue;
        }
        let shelf_personalized = fields.iter().any(|f| is_personalized_text(f));
        let Some(items) = sel.items else {
            continue;
        };
        for raw in items.collection {
            if out.len() >= max_playlists {
                return out;
            }
            let item_personalized = raw.urn.as_deref().is_some_and(|u| {
                let l = u.to_ascii_lowercase();
                l.contains("personalized-tracks")
                    || l.contains("track-stations")
                    || l.contains("artist-stations")
                    || l.contains("daily-drop")
                    || l.contains("weekly")
                    || l.contains("the-upload")
            });
            if !shelf_personalized && !item_personalized {
                continue;
            }
            let urn_clean = raw
                .urn
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let is_system = urn_clean
                .as_deref()
                .is_some_and(|u| u.contains("system-playlists"));
            let id = match raw.id.filter(|&i| i > 0) {
                Some(i) => i,
                None => match urn_clean.as_deref() {
                    Some(u) => synthetic_station_id(u),
                    None => continue,
                },
            };
            if !seen_ids.insert(id) {
                continue;
            }
            let title = raw
                .title
                .as_deref()
                .or(raw.short_title.as_deref())
                .map(normalize_nfc)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Mixed for you".to_string());
            let creator_id = raw.user.as_ref().and_then(|u| u.id);
            let creator = raw
                .user
                .as_ref()
                .and_then(|u| u.username.as_deref())
                .map(normalize_nfc)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Made for you".to_string());
            let first_art = raw
                .tracks
                .first()
                .and_then(|t| t.artwork_url.as_deref());
            let artwork_url = compact_artwork_url(
                raw.artwork_url
                    .as_deref()
                    .or(raw.calculated_artwork_url.as_deref())
                    .or(first_art),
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
            let subtitle = raw
                .short_description
                .as_deref()
                .or(raw.description.as_deref())
                .map(normalize_nfc)
                .filter(|s| !s.is_empty() && s.chars().count() <= 46)
                .or_else(|| Some("SoundCloud Made for you".to_string()));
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
            out.push(RecommendedPlaylist {
                playlist: Playlist {
                    id,
                    title,
                    creator,
                    creator_id,
                    is_album: false,
                    is_local: false,
                    permalink_url,
                    artwork_url,
                    track_count,
                    tracks,
                },
                source,
                subtitle,
            });
        }
    }
    out
}

fn fnv1a_64(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn synthetic_station_id(key: &str) -> u64 {
    STATION_PLAYLIST_ID_TAG | (fnv1a_64(key) & ((1u64 << 61) - 1))
}

fn norm_artist_key(artist: &str) -> String {
    artist.trim().to_ascii_lowercase()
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
/// seeds, recent plays, likes, and library tracks.
fn build_taste_stations(
    seeds: &[Track],
    recent: &[Track],
    likes: &[Track],
    library: &[Track],
    max_playlists: usize,
) -> Vec<RecommendedPlaylist> {
    let mut out = Vec::with_capacity(max_playlists);
    let mut seen_ids = HashSet::with_capacity(max_playlists);

    // 1. Track Stations for each chosen seed track.
    for seed in seeds {
        if out.len() >= max_playlists {
            break;
        }
        let id = synthetic_station_id(&format!("track-station:{}", seed.id));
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
                permalink_url: Some(format!(
                    "https://soundcloud.com/discover/sets/track-stations:{}",
                    seed.id
                )),
                artwork_url: seed.artwork_url.clone(),
                track_count: 50,
                tracks: Vec::new(),
            },
            source: RecommendedPlaylistSource::TrackStation {
                seed_track_id: seed.id,
            },
            subtitle: Some(format!("Track station · {}", seed.artist)),
        });
    }

    // 2. Artist Mixes for top recurring artists across recent plays (2x), likes (1x), library (1x).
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
    accumulate(library, 1);

    let mut top_artists: Vec<ArtistStat> = artist_stats.into_values().collect();
    top_artists.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.id.cmp(&b.id)));

    for artist in top_artists.into_iter().take(8) {
        if out.len() >= max_playlists {
            break;
        }
        let id = synthetic_station_id(&format!("artist-mix:{}", artist.id));
        if !seen_ids.insert(id) {
            continue;
        }
        out.push(RecommendedPlaylist {
            playlist: Playlist {
                id,
                title: format!("{} Radio", artist.name),
                creator: artist.name.clone(),
                creator_id: Some(artist.id),
                is_album: false,
                is_local: false,
                permalink_url: Some(format!(
                    "https://soundcloud.com/discover/sets/artist-stations:{}",
                    artist.id
                )),
                artwork_url: artist.artwork_url,
                track_count: 50,
                tracks: Vec::new(),
            },
            source: RecommendedPlaylistSource::ArtistMix {
                artist_id: artist.id,
                seed_track_id: artist.seed_track_id,
            },
            subtitle: Some(format!("Artist station · {}", artist.name)),
        });
    }

    out
}

fn format_basis_label(
    seeds: &[Track],
    focus_track: Option<&Track>,
    recent_only: bool,
) -> Option<String> {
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
    /// Builds taste-accurate "More of what you like" stations/mixes (top) and
    /// multi-seed consensus ranked tracks (bottom) strictly on demand, without
    /// querying SoundCloud's cookie-gated `/mixed-selections`.
    pub async fn fetch_recommendations(
        &self,
        mut input: RecommendationInput,
    ) -> Result<RecommendationsData, String> {
        // Cold-start protection: if local likes haven't finished loading yet when the user
        // opens For you, fetch their first page of likes now so we never show an empty state
        // for a signed-in listener.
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

        let seeds = select_taste_seeds(
            &input.recent_tracks,
            &input.liked_tracks,
            &input.library_tracks,
            input.recent_only,
            input.focus_track.as_ref(),
            input.refresh_step,
        );

        let mut playlists = Vec::with_capacity(MAX_REC_PLAYLISTS);

        // When signed in with a direct token, also pull SoundCloud's own personalized
        // `/mixed-selections` (Daily Drops, Weekly Wave, Mixed for you).
        if self.has_direct_token().await && input.focus_track.is_none() && !input.recent_only {
            let url = format!("{SC_API_V2}/mixed-selections?variant_ids=&limit=12");
            if let Ok(resp) = self
                .api_request_json::<MixedSelectionsResponse>(Method::GET, &url)
                .await
            {
                playlists.extend(parse_personalized_mixed_selections(resp, 8));
            }
        }

        let taste_stations = build_taste_stations(
            &seeds,
            &input.recent_tracks,
            &input.liked_tracks,
            &input.library_tracks,
            MAX_REC_PLAYLISTS,
        );

        if seeds.is_empty() {
            playlists.extend(taste_stations);
            playlists.truncate(MAX_REC_PLAYLISTS);
            return Ok(RecommendationsData {
                playlists,
                tracks: Vec::new(),
                basis_label: None,
            });
        }

        // Concurrently fetch related tracks for up to 4 diverse seeds (works via public client_id).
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

        if related_lists.is_empty() && playlists.is_empty() && taste_stations.is_empty() {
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
            .chain(input.library_tracks.iter())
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

        // Synthesize cookie-free "Daily Mix" & "Discovery Mix" cards right at the front of
        // Made for you (when official `/mixed-selections` weren't already loaded).
        if playlists.is_empty() && tracks.len() >= 6 && input.focus_track.is_none() {
            let daily_tracks: Vec<Track> = tracks.iter().take(25).cloned().collect();
            let daily_art = daily_tracks
                .iter()
                .find_map(|t| t.artwork_url.clone())
                .or_else(|| seeds.first().and_then(|s| s.artwork_url.clone()));
            let daily_artists: Vec<&str> = seeds
                .iter()
                .map(|s| s.artist.as_str())
                .filter(|a| !a.is_empty() && *a != "Unknown Artist")
                .take(2)
                .collect();
            let daily_sub = if !daily_artists.is_empty() {
                format!("Made for you · {}", daily_artists.join(", "))
            } else {
                "Made for you · Fresh picks".to_string()
            };
            playlists.push(RecommendedPlaylist {
                playlist: Playlist {
                    id: synthetic_station_id("made-for-you:daily-mix-1"),
                    title: "Daily Mix 1".to_string(),
                    creator: "Made for you".to_string(),
                    creator_id: None,
                    is_album: false,
                    is_local: false,
                    permalink_url: None,
                    artwork_url: daily_art,
                    track_count: daily_tracks.len(),
                    tracks: daily_tracks,
                },
                source: RecommendedPlaylistSource::CuratedMix,
                subtitle: Some(daily_sub),
            });

            if tracks.len() >= 18 {
                let disc_tracks: Vec<Track> = tracks.iter().skip(10).take(25).cloned().collect();
                let disc_art = disc_tracks.iter().find_map(|t| t.artwork_url.clone());
                playlists.push(RecommendedPlaylist {
                    playlist: Playlist {
                        id: synthetic_station_id("made-for-you:discovery-mix"),
                        title: "Discovery Mix".to_string(),
                        creator: "Made for you".to_string(),
                        creator_id: None,
                        is_album: false,
                        is_local: false,
                        permalink_url: None,
                        artwork_url: disc_art,
                        track_count: disc_tracks.len(),
                        tracks: disc_tracks,
                    },
                    source: RecommendedPlaylistSource::CuratedMix,
                    subtitle: Some("New tracks matched to your taste".to_string()),
                });
            }
        }

        let mut seen_pl_ids: HashSet<u64> = playlists.iter().map(|p| p.playlist.id).collect();
        for st in taste_stations {
            if playlists.len() >= MAX_REC_PLAYLISTS {
                break;
            }
            if seen_pl_ids.insert(st.playlist.id) {
                playlists.push(st);
            }
        }

        let basis_label =
            format_basis_label(&seeds, input.focus_track.as_ref(), input.recent_only);

        Ok(RecommendationsData {
            playlists,
            tracks,
            basis_label,
        })
    }

    async fn fetch_related_tracks_flat(
        &self,
        track_id: u64,
        limit: usize,
    ) -> Result<Vec<Track>, String> {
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

    /// Fetches an official SoundCloud Discover system playlist (`/system-playlists/{urn}`)
    /// and batch-hydrates any stub track entries — works via public `client_id` with zero cookies.
    async fn fetch_system_playlist_tracks(&self, urn: &str) -> Result<Vec<Track>, String> {
        let encoded_urn = urlencoding::encode(urn);
        let url = format!("{SC_API_V2}/system-playlists/{encoded_urn}?access=playable,preview,blocked");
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

    /// Resolves full hydrated tracks for a Made for you mix, official SoundCloud system
    /// playlist, Track Station, or Artist Station card.
    pub async fn fetch_recommended_playlist_tracks(
        &self,
        playlist_id: u64,
        source: &RecommendedPlaylistSource,
    ) -> Result<Vec<Track>, String> {
        match source {
            RecommendedPlaylistSource::CuratedMix => {
                Err("Mix tracks are already loaded".to_string())
            }
            RecommendedPlaylistSource::SoundCloudPlaylist => {
                self.fetch_playlist_tracks(playlist_id).await
            }
            RecommendedPlaylistSource::SystemPlaylist {
                urn,
                fallback_track_id,
                fallback_artist_id,
            } => {
                if let Ok(tracks) = self.fetch_system_playlist_tracks(urn).await {
                    if !tracks.is_empty() {
                        return Ok(tracks);
                    }
                }
                if let Some(tid) = *fallback_track_id {
                    let tracks = self.fetch_related_tracks_flat(tid, 35).await?;
                    if !tracks.is_empty() {
                        return Ok(tracks);
                    }
                }
                if let Some(aid) = *fallback_artist_id {
                    let tracks = self.fetch_user_top_tracks(aid).await?;
                    if !tracks.is_empty() {
                        return Ok(tracks);
                    }
                }
                Err("Could not load tracks for this SoundCloud mix".to_string())
            }
            RecommendedPlaylistSource::TrackStation { seed_track_id } => {
                // Prefer SoundCloud's official 50-track Discover track-station (works cookie-free).
                let urn = format!("soundcloud:system-playlists:track-stations:{seed_track_id}");
                if let Ok(tracks) = self.fetch_system_playlist_tracks(&urn).await {
                    if !tracks.is_empty() {
                        return Ok(tracks);
                    }
                }
                let tracks = self.fetch_related_tracks_flat(*seed_track_id, 35).await?;
                if tracks.is_empty() {
                    return Err("No related tracks found for this station".to_string());
                }
                Ok(tracks)
            }
            RecommendedPlaylistSource::ArtistMix {
                artist_id,
                seed_track_id,
            } => {
                // Prefer SoundCloud's official 50-track Discover artist-station (works cookie-free).
                let urn = format!("soundcloud:system-playlists:artist-stations:{artist_id}");
                if let Ok(tracks) = self.fetch_system_playlist_tracks(&urn).await {
                    if !tracks.is_empty() {
                        return Ok(tracks);
                    }
                }
                let (top_res, rel_res) = tokio::join!(
                    self.fetch_user_top_tracks(*artist_id),
                    self.fetch_related_tracks_flat(*seed_track_id, 24),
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
                if combined.is_empty() {
                    return Err("Could not load tracks for this mix".to_string());
                }
                self.hydrate_stub_or_preview_tracks(&mut combined).await;
                Ok(combined)
            }
        }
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
            dummy_track(50, "Extra1", 50),
            dummy_track(51, "Extra2", 51),
            dummy_track(52, "Extra3", 52),
            dummy_track(53, "Extra4", 53),
            dummy_track(54, "Extra5", 54),
        ];

        let seed_ids: HashSet<u64> = [1].into_iter().collect();
        let liked_ids: HashSet<u64> = [2].into_iter().collect();
        let recent_ids: HashSet<u64> = [41].into_iter().collect();
        let familiar: HashSet<String> = HashSet::new();

        let ranked = rank_related_tracks(
            vec![list_a, list_b],
            &seed_ids,
            &liked_ids,
            &recent_ids,
            &familiar,
            false,
            20,
        );

        // Multi-seed consensus track must rank #1.
        assert_eq!(ranked.first().map(|t| t.id), Some(20));
        // Seed, liked, and recently played tracks must be excluded.
        assert!(ranked.iter().all(|t| t.id != 1 && t.id != 2 && t.id != 41));
        // Artist cap (max 2) must prevent 3rd Spammer track.
        let spammer_count = ranked.iter().filter(|t| t.artist == "Spammer").count();
        assert_eq!(spammer_count, 2);
        // Go+ preview must sink below non-Go+ tracks for non-Go+ users.
        let pos_preview = ranked.iter().position(|t| t.id == 90).unwrap();
        let pos_solo_b = ranked.iter().position(|t| t.id == 40).unwrap();
        assert!(pos_solo_b < pos_preview);
    }

    #[test]
    fn select_taste_seeds_blends_recent_and_likes_with_artist_diversity_and_rotation() {
        let recent = vec![
            dummy_track(100, "Artist A", 1),
            dummy_track(101, "Artist A", 1), // same artist as 100
            dummy_track(102, "Artist B", 2),
        ];
        let likes = vec![
            dummy_track(200, "Artist C", 3),
            dummy_track(201, "Artist D", 4),
            dummy_track(202, "Artist E", 5),
            dummy_track(203, "Artist F", 6),
        ];

        let seeds0 = select_taste_seeds(&recent, &likes, &[], false, None, 0);
        assert_eq!(seeds0.len(), 4);
        assert_eq!(seeds0[0].id, 100);
        assert_eq!(seeds0[1].id, 102); // skipped 101 to keep distinct artists
        assert_eq!(seeds0[2].id, 200);
        assert_eq!(seeds0[3].id, 201);

        // Refresh rotates to new seeds.
        let seeds1 = select_taste_seeds(&recent, &likes, &[], false, None, 1);
        assert_ne!(
            seeds0.iter().map(|t| t.id).collect::<Vec<_>>(),
            seeds1.iter().map(|t| t.id).collect::<Vec<_>>()
        );

        // Focus track overrides everything with single seed.
        let focus = dummy_track(999, "Focused", 99);
        let seeds_focus = select_taste_seeds(&recent, &likes, &[], false, Some(&focus), 0);
        assert_eq!(seeds_focus.len(), 1);
        assert_eq!(seeds_focus[0].id, 999);
    }

    #[test]
    fn build_taste_stations_creates_track_stations_and_artist_mixes() {
        let recent = vec![
            dummy_track(10, "Burial", 1),
            dummy_track(11, "Burial", 1),
            dummy_track(12, "Four Tet", 2),
        ];
        let likes = vec![dummy_track(20, "Aphex Twin", 3)];
        let seeds = vec![recent[0].clone(), recent[2].clone()];

        let stations = build_taste_stations(&seeds, &recent, &likes, &[], MAX_REC_PLAYLISTS);
        assert!(stations.len() >= 4);
        assert!(matches!(
            stations[0].source,
            RecommendedPlaylistSource::TrackStation { seed_track_id: 10 }
        ));
        assert!(stations.iter().any(|s| matches!(
            s.source,
            RecommendedPlaylistSource::ArtistMix { artist_id: 1, .. }
        )));
        assert!(stations.iter().all(|s| s
            .playlist
            .share_url()
            .as_deref()
            .is_some_and(|u| u.starts_with("https://soundcloud.com/discover/sets/"))));
    }

    #[test]
    fn mixed_selections_keeps_personalized_made_for_you_and_rejects_generic_charts() {
        let json = r#"{
            "collection": [
                {
                    "title": "Charts: Top 50",
                    "items": {"collection": [{"id": 1, "title": "Global Top 50"}]}
                },
                {
                    "title": "Mixed for you",
                    "items": {"collection": [
                        {
                            "urn": "soundcloud:system-playlists:personalized-tracks::99:0",
                            "title": "Daily Drops",
                            "permalink_url": "https://soundcloud.com/discover/sets/personalized-tracks::99:0",
                            "track_count": 30
                        }
                    ]}
                }
            ]
        }"#;
        let resp: MixedSelectionsResponse = serde_json::from_str(json).unwrap();
        let mixes = parse_personalized_mixed_selections(resp, 8);
        assert_eq!(mixes.len(), 1);
        assert_eq!(mixes[0].playlist.title, "Daily Drops");
        assert!(matches!(
            mixes[0].source,
            RecommendedPlaylistSource::SystemPlaylist { .. }
        ));
        assert_eq!(
            mixes[0].playlist.share_url().as_deref(),
            Some("https://soundcloud.com/discover/sets/personalized-tracks::99:0")
        );
    }
}
