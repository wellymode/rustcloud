//! Zero-CPU background playback controller for when the window is hidden to System Tray.
//!
//! On Windows, `eframe 0.33` / `winit` must not receive `request_repaint()` while the HWND
//! is hidden (`SW_HIDE`), because Windows drops `WM_PAINT` on hidden windows and leaves
//! `eframe` trapped in `ControlFlow::Poll` (spinning 1 CPU core at 100%).
//!
//! Instead, whenever the window is hidden, `AudioEnded`, global media keys, and tray menu
//! commands route to this sleeping thread (`bg_rx.recv()` = 0.0% CPU idle), which drives
//! `AudioEngine` + `MediaController` directly and marks state dirty for instant UI sync
//! when the window is restored.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crossbeam_channel::{Receiver, Sender};

use crate::api::history::{PlayContext, PlayTrigger, TrackPlaybackMeta};
use crate::api::SoundCloudClient;
use crate::audio::engine::{AudioEngine, PlayTrackRequest};
use crate::audio::media_keys::{MediaAction, MediaController};
use crate::models::{AppEvent, RepeatMode, Track};

#[derive(Debug, Clone)]
pub enum BgAction {
    AudioEnded,
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    SeekTo(f64),
    SeekRelative(f64),
}

impl From<MediaAction> for BgAction {
    fn from(a: MediaAction) -> Self {
        match a {
            MediaAction::Play => Self::Play,
            MediaAction::Pause => Self::Pause,
            MediaAction::Toggle => Self::Toggle,
            MediaAction::Next => Self::Next,
            MediaAction::Previous => Self::Previous,
            MediaAction::SeekTo(s) => Self::SeekTo(s),
            MediaAction::SeekRelative(d) => Self::SeekRelative(d),
        }
    }
}

#[derive(Debug, Clone)]
pub struct HeadlessSnapshot {
    pub queue_index: Option<usize>,
    pub active_load_gen: u64,
    pub is_buffering: bool,
}

struct SharedInner {
    queue: Vec<Track>,
    queue_index: Option<usize>,
    play_context: PlayContext,
    shuffle: bool,
    shuffle_rng: u64,
    repeat: RepeatMode,
    prefer_hq: bool,
    cache_limit_mb: u64,
    active_load_gen: u64,
    is_buffering: bool,
    dirty: bool,
}

impl Default for SharedInner {
    fn default() -> Self {
        Self {
            queue: Vec::new(),
            queue_index: None,
            play_context: PlayContext::default(),
            shuffle: false,
            shuffle_rng: 0x9E37_79B9_7F4A_7C15,
            repeat: RepeatMode::Off,
            prefer_hq: true,
            cache_limit_mb: 250,
            active_load_gen: 0,
            is_buffering: false,
            dirty: false,
        }
    }
}

impl SharedInner {
    fn next_shuffle_index(&mut self) -> Option<usize> {
        let len = self.queue.len();
        if len == 0 {
            return None;
        }
        if len == 1 {
            return Some(0);
        }
        let mut x = self.shuffle_rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.shuffle_rng = x;
        let mut cand = (x as usize) % len;
        if Some(cand) == self.queue_index {
            cand = (cand + 1) % len;
        }
        Some(cand)
    }
}

#[derive(Clone)]
pub struct HeadlessController {
    inner: Arc<Mutex<SharedInner>>,
    pub tx: Sender<BgAction>,
}

impl HeadlessController {
    pub fn spawn(
        rt: tokio::runtime::Handle,
        client: SoundCloudClient,
        audio: AudioEngine,
        media: MediaController,
        event_tx: Sender<AppEvent>,
        window_hidden: Arc<AtomicBool>,
        wake_ui: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (tx, rx): (Sender<BgAction>, Receiver<BgAction>) = crossbeam_channel::unbounded();
        let inner = Arc::new(Mutex::new(SharedInner::default()));
        let state = inner.clone();

        let _ = std::thread::Builder::new()
            .name("bg-playback".into())
            .spawn(move || {
                while let Ok(action) = rx.recv() {
                    handle_bg_action(
                        action,
                        &state,
                        &rt,
                        &client,
                        &audio,
                        &media,
                        &event_tx,
                        &window_hidden,
                        &wake_ui,
                    );
                }
            });

        Self { inner, tx }
    }

    /// Mirrors UI queue/settings into shared state so headless tray playback stays in sync.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_from_ui(
        &self,
        queue: &[Track],
        queue_index: Option<usize>,
        play_context: &PlayContext,
        shuffle: bool,
        repeat: RepeatMode,
        prefer_hq: bool,
        cache_limit_mb: u64,
        active_load_gen: u64,
        is_buffering: bool,
    ) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.queue.clear();
        g.queue.extend_from_slice(queue);
        g.queue_index = queue_index;
        g.play_context = play_context.clone();
        g.shuffle = shuffle;
        g.repeat = repeat;
        g.prefer_hq = prefer_hq;
        g.cache_limit_mb = cache_limit_mb;
        g.active_load_gen = active_load_gen;
        g.is_buffering = is_buffering;
        g.dirty = false;
    }

    /// Pulls any track changes performed while hidden in System Tray back into the UI.
    pub fn take_ui_sync(&self) -> Option<HeadlessSnapshot> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !g.dirty {
            return None;
        }
        g.dirty = false;
        Some(HeadlessSnapshot {
            queue_index: g.queue_index,
            active_load_gen: g.active_load_gen,
            is_buffering: g.is_buffering,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_bg_action(
    action: BgAction,
    state: &Arc<Mutex<SharedInner>>,
    _rt: &tokio::runtime::Handle,
    client: &SoundCloudClient,
    audio: &AudioEngine,
    media: &MediaController,
    _event_tx: &Sender<AppEvent>,
    _window_hidden: &Arc<AtomicBool>,
    _wake_ui: &Arc<dyn Fn() + Send + Sync>,
) {
    match action {
        BgAction::Play => {
            audio.play();
            let snap = audio.snapshot();
            media.set_playback(true, snap.position_secs);
        }
        BgAction::Pause => {
            audio.pause();
            let snap = audio.snapshot();
            media.set_playback(false, snap.position_secs);
        }
        BgAction::Toggle => {
            let snap = audio.snapshot();
            if snap.has_track {
                let now_playing = audio.toggle_pause();
                media.set_playback(now_playing, snap.position_secs);
            } else {
                play_index_locked(state, 0, PlayTrigger::Manual, client, audio, media);
            }
        }
        BgAction::SeekTo(secs) => {
            audio.seek_async(client.clone(), secs);
            let snap = audio.snapshot();
            media.set_playback(snap.is_playing, secs);
        }
        BgAction::SeekRelative(delta) => {
            let snap = audio.snapshot();
            let target = (snap.position_secs + delta).max(0.0);
            audio.seek_async(client.clone(), target);
            media.set_playback(snap.is_playing, target);
        }
        BgAction::Next => {
            let next_idx = {
                let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
                if g.queue.is_empty() {
                    None
                } else if g.shuffle {
                    g.next_shuffle_index()
                } else {
                    match g.queue_index {
                        Some(i) if i + 1 < g.queue.len() => Some(i + 1),
                        _ => Some(0),
                    }
                }
            };
            if let Some(idx) = next_idx {
                play_index_locked(state, idx, PlayTrigger::Manual, client, audio, media);
            }
        }
        BgAction::AudioEnded => {
            let (next_idx, trigger) = {
                let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
                if g.queue.is_empty() {
                    (None, PlayTrigger::Auto)
                } else if g.repeat == RepeatMode::One {
                    (g.queue_index, PlayTrigger::Repeat)
                } else if g.shuffle {
                    (g.next_shuffle_index(), PlayTrigger::Auto)
                } else {
                    let idx = match g.queue_index {
                        Some(i) if i + 1 < g.queue.len() => Some(i + 1),
                        _ if g.repeat == RepeatMode::All => Some(0),
                        _ => None,
                    };
                    (idx, PlayTrigger::Auto)
                }
            };
            if let Some(idx) = next_idx {
                play_index_locked(state, idx, trigger, client, audio, media);
            } else {
                media.set_playback(false, 0.0);
            }
        }
        BgAction::Previous => {
            let snap = audio.snapshot();
            if snap.position_secs > 3.0 {
                audio.seek_async(client.clone(), 0.0);
                media.set_playback(snap.is_playing, 0.0);
                return;
            }
            let prev_idx = {
                let g = state.lock().unwrap_or_else(|e| e.into_inner());
                if g.queue.is_empty() {
                    None
                } else {
                    match g.queue_index {
                        Some(i) if i > 0 => Some(i - 1),
                        _ => Some(g.queue.len() - 1),
                    }
                }
            };
            if let Some(idx) = prev_idx {
                play_index_locked(state, idx, PlayTrigger::Manual, client, audio, media);
            }
        }
    }
}

fn play_index_locked(
    state: &Arc<Mutex<SharedInner>>,
    idx: usize,
    trigger: PlayTrigger,
    client: &SoundCloudClient,
    audio: &AudioEngine,
    media: &MediaController,
) {
    let (track, play_context, prefer_hq, cache_limit_mb) = {
        let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(track) = g.queue.get(idx).cloned() else {
            return;
        };
        g.queue_index = Some(idx);
        g.is_buffering = true;
        g.dirty = true;
        (
            track,
            g.play_context.for_position(idx, trigger),
            g.prefer_hq,
            g.cache_limit_mb,
        )
    };

    media.set_metadata(&track.title, &track.artist, track.duration_ms as f64 / 1000.0);
    media.set_playback(true, 0.0);

    let track_meta = TrackPlaybackMeta::from_track(&track);
    let gen = audio.play_track(
        client.clone(),
        PlayTrackRequest {
            track_id: track.id,
            duration_hint_ms: track.duration_ms,
            prefer_hq,
            cache_limit_mb,
            track_meta,
            play_context,
        },
    );

    let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
    g.active_load_gen = gen;
}
