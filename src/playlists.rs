//! Local custom playlists stored atomically as `playlists.json` beside `config.json`.
//! Works in every mode (signed out, OAuth gateway, and direct token) with zero network latency.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::models::{Playlist, Track};

/// Local playlists use high IDs so they never collide with SoundCloud numeric playlist IDs.
pub const LOCAL_PLAYLIST_ID_BASE: u64 = 1_000_000_000_000_000;

pub fn resolve_local_playlists_path(cfg_path: &Path) -> PathBuf {
    cfg_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("playlists.json"))
        .unwrap_or_else(|| PathBuf::from("playlists.json"))
}

pub fn load_local_playlists(path: &Path) -> Vec<Playlist> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut parsed: Vec<Playlist> = serde_json::from_str(&raw).unwrap_or_default();
    let mut seen = HashSet::with_capacity(parsed.len());
    let mut next_id = LOCAL_PLAYLIST_ID_BASE;
    for pl in &parsed {
        if pl.id >= next_id {
            next_id = pl.id.saturating_add(1);
        }
    }

    parsed.retain_mut(|pl| {
        pl.is_local = true;
        pl.is_album = false;
        if pl.id < LOCAL_PLAYLIST_ID_BASE || !seen.insert(pl.id) {
            pl.id = next_id;
            next_id = next_id.saturating_add(1);
            seen.insert(pl.id);
        }
        let trimmed = pl.title.trim().to_string();
        pl.title = if trimmed.is_empty() {
            "Untitled playlist".to_string()
        } else {
            trimmed
        };
        if pl.creator.trim().is_empty() {
            pl.creator = "Local".to_string();
        }
        sync_playlist_derived_fields(pl);
        true
    });
    parsed
}

pub fn save_local_playlists(path: &Path, playlists: &[Playlist]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create playlists directory: {e}"))?;
        }
    }
    let json = serde_json::to_vec_pretty(playlists)
        .map_err(|e| format!("Failed to serialize playlists: {e}"))?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    fs::write(&tmp, json).map_err(|e| format!("Failed to write temp playlists: {e}"))?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(path);
        if let Err(retry_err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("Failed to commit playlists: {err}; {retry_err}"));
        }
    }
    Ok(())
}

#[cfg(test)]
pub fn next_local_playlist_id(existing: &[Playlist]) -> u64 {
    existing
        .iter()
        .map(|p| p.id)
        .filter(|&id| id >= LOCAL_PLAYLIST_ID_BASE)
        .max()
        .map(|m| m.saturating_add(1))
        .unwrap_or(LOCAL_PLAYLIST_ID_BASE)
}

pub fn sync_playlist_derived_fields(pl: &mut Playlist) {
    pl.track_count = pl.tracks.len();
    pl.artwork_url = pl.tracks.iter().find_map(|t| t.artwork_url.clone());
}

#[cfg(test)]
pub fn create_local_playlist(
    existing: &[Playlist],
    title: &str,
    tracks: Vec<Track>,
) -> Playlist {
    let clean_title = title.trim();
    let title = if clean_title.is_empty() {
        "Untitled playlist".to_string()
    } else {
        clean_title.to_string()
    };

    let mut seen = HashSet::with_capacity(tracks.len());
    let deduped: Vec<Track> = tracks
        .into_iter()
        .filter(|t| seen.insert(t.id))
        .collect();

    let mut pl = Playlist {
        id: next_local_playlist_id(existing),
        title,
        creator: "Local".to_string(),
        creator_id: None,
        is_album: false,
        is_local: true,
        permalink_url: None,
        artwork_url: None,
        track_count: 0,
        tracks: deduped,
    };
    sync_playlist_derived_fields(&mut pl);
    pl
}

/// Toggles track membership inside a local playlist. Returns `true` if added, `false` if removed.
pub fn toggle_track_in_playlist(pl: &mut Playlist, track: Track) -> bool {
    if let Some(pos) = pl.tracks.iter().position(|t| t.id == track.id) {
        pl.tracks.remove(pos);
        sync_playlist_derived_fields(pl);
        false
    } else {
        pl.tracks.push(track);
        sync_playlist_derived_fields(pl);
        true
    }
}

pub fn remove_track_at(pl: &mut Playlist, idx: usize) -> Option<Track> {
    if idx >= pl.tracks.len() {
        return None;
    }
    let removed = pl.tracks.remove(idx);
    sync_playlist_derived_fields(pl);
    Some(removed)
}

pub fn move_track(pl: &mut Playlist, idx: usize, delta: isize) -> bool {
    let target = idx as isize + delta;
    if idx >= pl.tracks.len() || target < 0 || (target as usize) >= pl.tracks.len() {
        return false;
    }
    pl.tracks.swap(idx, target as usize);
    sync_playlist_derived_fields(pl);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: u64, art: Option<&str>) -> Track {
        Track {
            id,
            urn: format!("soundcloud:tracks:{id}"),
            title: format!("Song {id}"),
            artist: "Artist".to_string(),
            artist_id: Some(7),
            artist_urn: Some("soundcloud:users:7".to_string()),
            artist_avatar_url: None,
            duration_ms: 180_000,
            artwork_url: art.map(str::to_string),
            permalink_url: None,
            track_authorization: None,
            is_go_plus: false,
            liked: false,
            created_at: None,
        }
    }

    #[test]
    fn local_playlist_crud_reorder_and_roundtrip_persistence() {
        let dir = std::env::temp_dir().join(format!("rustcloud_pl_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("playlists.json");

        let mut list = Vec::new();
        let mut pl = create_local_playlist(
            &list,
            "  Night Drive  ",
            vec![
                sample_track(1, Some("https://img/1.jpg")),
                sample_track(1, Some("https://img/1.jpg")),
            ],
        );
        assert_eq!(pl.id, LOCAL_PLAYLIST_ID_BASE);
        assert_eq!(pl.title, "Night Drive");
        assert!(pl.is_local);
        assert_eq!(pl.track_count, 1);
        assert_eq!(pl.artwork_url.as_deref(), Some("https://img/1.jpg"));

        assert!(toggle_track_in_playlist(
            &mut pl,
            sample_track(2, Some("https://img/2.jpg"))
        ));
        assert_eq!(pl.tracks.len(), 2);

        assert!(move_track(&mut pl, 1, -1));
        assert_eq!(pl.tracks[0].id, 2);
        assert_eq!(pl.artwork_url.as_deref(), Some("https://img/2.jpg"));

        assert!(!toggle_track_in_playlist(&mut pl, sample_track(1, None)));
        assert_eq!(pl.tracks.len(), 1);
        assert_eq!(pl.tracks[0].id, 2);

        list.push(pl);
        let pl2 = create_local_playlist(&list, "", vec![]);
        assert_eq!(pl2.id, LOCAL_PLAYLIST_ID_BASE + 1);
        assert_eq!(pl2.title, "Untitled playlist");
        list.push(pl2);

        save_local_playlists(&path, &list).unwrap();
        let loaded = load_local_playlists(&path);
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].title, "Night Drive");
        assert_eq!(loaded[0].tracks.len(), 1);
        assert_eq!(loaded[0].tracks[0].id, 2);
        assert!(loaded[0].is_local);
    }
}
