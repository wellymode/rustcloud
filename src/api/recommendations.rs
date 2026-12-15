//! On-demand SoundCloud Recommendations fetcher (personalized playlists + tracks).
//!
//! Combines SoundCloud's `/mixed-selections` (personalized mixes & curated playlists),
//! `/tracks/{seed}/related` (seeded from active playback & liked tracks), and `/charts`
//! trending fallback when signed out. Strictly on demand (zero background timers) and
//! strictly bounded (`MAX_REC_PLAYLISTS`, `MAX_REC_TRACKS`) for ultra-low RAM usage.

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
struct ChartEntryDto {
    track: Option<RawTrackDto>,
}

#[derive(Debug, Deserialize)]
struct ChartsResponse {
    #[serde(default)]
    collection: Vec<ChartEntryDto>,
}

#[derive(Debug, Deserialize)]
struct SearchPlaylistsResponse {
    #[serde(default)]
    collection: Vec<MixedPlaylistItemDto>,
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

fn map_mixed_playlist_item(
    raw: MixedPlaylistItemDto,
    section_title: Option<&str>,
) -> Option<(RecommendedPlaylist, Vec<Track>)> {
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
                "Curated".to_string()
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

    let candidate_tracks = tracks.iter().take(6).cloned().collect();

    let rec = RecommendedPlaylist {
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
    };

    Some((rec, candidate_tracks))
}

fn parse_mixed_selections(
    resp: MixedSelectionsResponse,
    max_playlists: usize,
) -> (Vec<RecommendedPlaylist>, Vec<Track>) {
    let mut playlists = Vec::with_capacity(max_playlists.min(16));
    let mut seen_pl_ids = HashSet::with_capacity(max_playlists);
    let mut seen_pl_urns = HashSet::with_capacity(max_playlists);
    let mut tracks = Vec::new();
    let mut seen_track_ids = HashSet::new();

    for selection in resp.collection {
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
            let Some((rec, candidates)) = map_mixed_playlist_item(item, sec_title) else {
                continue;
            };
            if let Some(ref urn) = rec.system_urn {
                if !seen_pl_urns.insert(urn.clone()) {
                    continue;
                }
            }
            if !seen_pl_ids.insert(rec.playlist.id) {
                continue;
            }
            for t in candidates {
                if seen_track_ids.insert(t.id) {
                    tracks.push(t);
                }
            }
            playlists.push(rec);
        }
        if playlists.len() >= max_playlists {
            break;
        }
    }

    (playlists, tracks)
}

fn merge_recommended_tracks(
    primary: Vec<Track>,
    secondary: Vec<Track>,
    exclude_ids: &HashSet<u64>,
    cap: usize,
) -> Vec<Track> {
    let mut out = Vec::with_capacity(cap.min(primary.len() + secondary.len()));
    let mut seen = HashSet::with_capacity(cap);
    for t in primary.into_iter().chain(secondary) {
        if out.len() >= cap {
            break;
        }
        if exclude_ids.contains(&t.id) {
            continue;
        }
        if seen.insert(t.id) {
            out.push(t);
        }
    }
    out
}

impl SoundCloudClient {
    /// Fetches personalized recommended playlists (top) and tracks (bottom) strictly on demand.
    ///
    /// `seed_track_ids`: up to 2 recent liked or active track IDs for `/tracks/{id}/related`.
    /// `seed_artist`: optional artist name used only if `/mixed-selections` returns no playlists.
    pub async fn fetch_recommendations(
        &self,
        seed_track_ids: &[u64],
        seed_artist: Option<&str>,
    ) -> Result<RecommendationsData, String> {
        let has_direct = self.has_direct_token().await;
        let seeds: Vec<u64> = {
            let mut uniq = Vec::with_capacity(2);
            for &id in seed_track_ids {
                if id > 0 && !uniq.contains(&id) {
                    uniq.push(id);
                    if uniq.len() == 2 {
                        break;
                    }
                }
            }
            uniq
        };
        let exclude_seeds: HashSet<u64> = seeds.iter().copied().collect();

        let mixed_url = format!(
            "{SC_API_V2}/mixed-selections?variant_ids=&limit=12&linked_partitioning=1"
        );

        let seed0 = seeds.first().copied();
        let seed1 = seeds.get(1).copied();

        let (mixed_res, rel0_res, rel1_res) = tokio::join!(
            self.api_request_json::<MixedSelectionsResponse>(Method::GET, &mixed_url),
            async {
                if let Some(id) = seed0 {
                    let url = format!(
                        "{SC_API_V2}/tracks/{id}/related?limit=22&access=playable,preview,blocked"
                    );
                    Some(
                        self.api_request_json::<RelatedTracksResponse>(Method::GET, &url)
                            .await,
                    )
                } else {
                    None
                }
            },
            async {
                if let Some(id) = seed1 {
                    let url = format!(
                        "{SC_API_V2}/tracks/{id}/related?limit=18&access=playable,preview,blocked"
                    );
                    Some(
                        self.api_request_json::<RelatedTracksResponse>(Method::GET, &url)
                            .await,
                    )
                } else {
                    None
                }
            },
        );

        let mut last_err: Option<String> = None;

        let (mut playlists, selection_tracks) = match mixed_res {
            Ok(resp) => parse_mixed_selections(resp, MAX_REC_PLAYLISTS),
            Err(e) => {
                last_err = Some(e);
                (Vec::new(), Vec::new())
            }
        };

        // Interleave related tracks from seeds for variety rather than clustering one artist.
        let mut related_a = Vec::new();
        let mut related_b = Vec::new();
        if let Some(res) = rel0_res {
            match res {
                Ok(r) => {
                    related_a.extend(
                        r.collection
                            .into_iter()
                            .filter_map(|raw| map_raw_track(raw, false)),
                    );
                }
                Err(e) => {
                    if last_err.is_none() {
                        last_err = Some(e);
                    }
                }
            }
        }
        if let Some(res) = rel1_res {
            if let Ok(r) = res {
                related_b.extend(
                    r.collection
                        .into_iter()
                        .filter_map(|raw| map_raw_track(raw, false)),
                );
            }
        }

        let mut primary_tracks = Vec::with_capacity(related_a.len() + related_b.len());
        let max_len = related_a.len().max(related_b.len());
        for i in 0..max_len {
            if let Some(t) = related_a.get(i) {
                primary_tracks.push(t.clone());
            }
            if let Some(t) = related_b.get(i) {
                primary_tracks.push(t.clone());
            }
        }

        let personalized = has_direct || !primary_tracks.is_empty();

        // Fallback playlists if `/mixed-selections` returned empty.
        if playlists.is_empty() {
            let query = seed_artist
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "Unknown Artist")
                .unwrap_or("electronic chill mix");
            let enc_q = urlencoding::encode(query);
            let url = format!(
                "{SC_API_V2}/search/playlists_without_albums?q={enc_q}&limit=12&linked_partitioning=1"
            );
            if let Ok(resp) = self
                .api_request_json::<SearchPlaylistsResponse>(Method::GET, &url)
                .await
            {
                let mut seen_ids = HashSet::new();
                for item in resp.collection {
                    if playlists.len() >= MAX_REC_PLAYLISTS {
                        break;
                    }
                    if let Some((rec, _)) = map_mixed_playlist_item(item, Some("Recommended mix")) {
                        if seen_ids.insert(rec.playlist.id) {
                            playlists.push(rec);
                        }
                    }
                }
            }
        }

        let mut tracks = merge_recommended_tracks(
            primary_tracks,
            selection_tracks,
            &exclude_seeds,
            MAX_REC_TRACKS,
        );

        // Fallback to SoundCloud trending charts when user has no seeds/likes yet.
        if tracks.len() < 12 {
            let charts_url = format!(
                "{SC_API_V2}/charts?kind=trending&genre=soundcloud%3Agenres%3Aall-music&limit=30&linked_partitioning=1"
            );
            match self
                .api_request_json::<ChartsResponse>(Method::GET, &charts_url)
                .await
            {
                Ok(resp) => {
                    let chart_tracks: Vec<Track> = resp
                        .collection
                        .into_iter()
                        .filter_map(|e| e.track.and_then(|raw| map_raw_track(raw, false)))
                        .collect();
                    tracks = merge_recommended_tracks(
                        tracks,
                        chart_tracks,
                        &exclude_seeds,
                        MAX_REC_TRACKS,
                    );
                }
                Err(e) => {
                    if last_err.is_none() {
                        last_err = Some(e);
                    }
                }
            }
        }

        if playlists.is_empty() && tracks.is_empty() {
            return Err(last_err.unwrap_or_else(|| "Could not load recommendations".to_string()));
        }

        self.hydrate_stub_or_preview_tracks(&mut tracks).await;

        Ok(RecommendationsData {
            playlists,
            tracks,
            personalized,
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

    fn dummy_track(id: u64) -> Track {
        Track {
            id,
            urn: format!("soundcloud:tracks:{id}"),
            title: format!("Track {id}"),
            artist: "Artist".to_string(),
            artist_id: Some(1),
            artist_urn: Some("soundcloud:users:1".to_string()),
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
    fn parses_mixed_selections_with_system_and_regular_playlists() {
        let json = r#"{
            "collection": [
                {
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
                            },
                            {
                                "kind": "playlist",
                                "id": 9901,
                                "title": "Late Night Ambient",
                                "artwork_url": "https://i1.sndcdn.com/artworks-xyz-large.jpg",
                                "track_count": 15,
                                "user": { "id": 42, "username": "CuratorOne" },
                                "tracks": []
                            }
                        ]
                    }
                }
            ]
        }"#;

        let parsed: MixedSelectionsResponse = serde_json::from_str(json).expect("valid json");
        let (playlists, tracks) = parse_mixed_selections(parsed, MAX_REC_PLAYLISTS);

        assert_eq!(playlists.len(), 2);
        assert_eq!(playlists[0].playlist.title, "Daily Drop");
        assert_eq!(playlists[0].subtitle.as_deref(), Some("Mixed for you"));
        assert_eq!(
            playlists[0].system_urn.as_deref(),
            Some("soundcloud:system-playlists:personalized-tracks::123:0")
        );
        assert_eq!(
            playlists[0].playlist.artwork_url.as_deref(),
            Some("https://i1.sndcdn.com/artworks-abc-t200x200.jpg")
        );
        assert!(playlists[0].playlist.id >= SYSTEM_PLAYLIST_ID_TAG);

        assert_eq!(playlists[1].playlist.id, 9901);
        assert_eq!(playlists[1].playlist.creator, "CuratorOne");
        assert!(playlists[1].system_urn.is_none());

        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, 501);
    }

    #[test]
    fn merge_recommended_tracks_excludes_seeds_deduplicates_and_caps() {
        let primary = vec![dummy_track(1), dummy_track(2), dummy_track(3)];
        let secondary = vec![dummy_track(2), dummy_track(4), dummy_track(5)];
        let exclude: HashSet<u64> = [1].into_iter().collect();

        let merged = merge_recommended_tracks(primary, secondary, &exclude, 3);
        let ids: Vec<u64> = merged.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![2, 3, 4]);
    }
}
