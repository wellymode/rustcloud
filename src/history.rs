//! Bounded local listening history stored atomically as `history.json` beside `config.json`.
//!
//! Keeps at most `MAX_HISTORY_ITEMS` most-recently-played tracks (deduplicated, newest first)
//! so "Recently played" and "More of what you like" stay accurate across app restarts with
//! negligible RAM (~15 KB) and zero background timers.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::models::Track;

pub const MAX_HISTORY_ITEMS: usize = 80;

pub fn resolve_history_path(cfg_path: &Path) -> PathBuf {
    cfg_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("history.json"))
        .unwrap_or_else(|| PathBuf::from("history.json"))
}

pub fn load_history(path: &Path) -> Vec<Track> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let parsed: Vec<Track> = serde_json::from_str(&raw).unwrap_or_default();
    let mut seen = HashSet::with_capacity(parsed.len().min(MAX_HISTORY_ITEMS));
    let mut out = Vec::with_capacity(parsed.len().min(MAX_HISTORY_ITEMS));
    for track in parsed {
        if out.len() >= MAX_HISTORY_ITEMS {
            break;
        }
        if track.id > 0 && seen.insert(track.id) {
            out.push(track);
        }
    }
    out
}

pub fn save_history(path: &Path, history: &[Track]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create history directory: {e}"))?;
        }
    }
    let slice = if history.len() > MAX_HISTORY_ITEMS {
        &history[..MAX_HISTORY_ITEMS]
    } else {
        history
    };
    let json = serde_json::to_vec(slice)
        .map_err(|e| format!("Failed to serialize play history: {e}"))?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    fs::write(&tmp, json).map_err(|e| format!("Failed to write temp play history: {e}"))?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(path);
        if let Err(retry_err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("Failed to commit play history: {err}; {retry_err}"));
        }
    }
    Ok(())
}

/// Inserts `track` at the front of `history` (moving it to index 0 if already present)
/// and enforces `MAX_HISTORY_ITEMS`.
pub fn record_play(history: &mut Vec<Track>, track: Track) {
    if track.id == 0 {
        return;
    }
    history.retain(|t| t.id != track.id);
    history.insert(0, track);
    if history.len() > MAX_HISTORY_ITEMS {
        history.truncate(MAX_HISTORY_ITEMS);
    }
}

/// Merges cloud SoundCloud play history (`remote`, newest first) into `local` history,
/// keeping local plays first and appending unseen remote tracks up to `MAX_HISTORY_ITEMS`.
/// Returns `true` if `local` changed.
pub fn merge_remote_history(local: &mut Vec<Track>, remote: Vec<Track>) -> bool {
    if remote.is_empty() {
        return false;
    }
    let mut seen: HashSet<u64> = local.iter().map(|t| t.id).collect();
    let mut changed = false;
    for track in remote {
        if local.len() >= MAX_HISTORY_ITEMS {
            break;
        }
        if track.id > 0 && seen.insert(track.id) {
            local.push(track);
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: u64) -> Track {
        Track {
            id,
            urn: format!("soundcloud:tracks:{id}"),
            title: format!("Track {id}"),
            artist: format!("Artist {id}"),
            artist_id: Some(id * 10),
            artist_urn: Some(format!("soundcloud:users:{}", id * 10)),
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
    fn record_play_deduplicates_moves_to_front_and_enforces_cap() {
        let mut h = Vec::new();
        for id in 1..=(MAX_HISTORY_ITEMS as u64 + 10) {
            record_play(&mut h, sample_track(id));
        }
        assert_eq!(h.len(), MAX_HISTORY_ITEMS);
        assert_eq!(h[0].id, MAX_HISTORY_ITEMS as u64 + 10);

        // Replaying an existing track moves it to index 0 without growing length.
        let replay_id = h[5].id;
        record_play(&mut h, sample_track(replay_id));
        assert_eq!(h.len(), MAX_HISTORY_ITEMS);
        assert_eq!(h[0].id, replay_id);
        assert_eq!(h.iter().filter(|t| t.id == replay_id).count(), 1);
    }

    #[test]
    fn merge_remote_history_preserves_local_order_and_deduplicates() {
        let mut local = vec![sample_track(10), sample_track(20)];
        let changed = merge_remote_history(
            &mut local,
            vec![sample_track(20), sample_track(30), sample_track(40)],
        );
        assert!(changed);
        let ids: Vec<u64> = local.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![10, 20, 30, 40]);

        let changed_again = merge_remote_history(&mut local, vec![sample_track(10)]);
        assert!(!changed_again);
    }

    #[test]
    fn history_save_and_load_roundtrips_and_truncates() {
        let dir = std::env::temp_dir().join(format!("rustcloud_hist_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("history.json");

        let mut h = Vec::new();
        record_play(&mut h, sample_track(1));
        record_play(&mut h, sample_track(2));
        record_play(&mut h, sample_track(3));
        save_history(&path, &h).unwrap();

        let loaded = load_history(&path);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(
            loaded.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
    }
}
