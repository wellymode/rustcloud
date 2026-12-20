use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::num::{NonZeroU16, NonZeroU32};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait};
use crossbeam_channel::Sender as CbSender;
use rodio::mixer::Mixer;
use rodio::stream::{DeviceSinkBuilder, MixerDeviceSink};
use rodio::Player;

use crate::api::history::{PlayContext, TrackPlaybackMeta};
use crate::api::SoundCloudClient;
use crate::audio::cache::{
    get_live, is_stream_waiting, register_live, AudioCache, DiskStreamSink, GrowingReader,
    LiveDownload,
};
use crate::audio::decode::{create_player_from_reader, is_ogg_opus};
use crate::audio::eq::{EqParams, Gains};
use crate::audio::headless::BgAction;
use crate::models::{AppEvent, StreamQuality};

const STREAM_START_BYTES: u64 = 128 * 1024;
const STREAM_SEEK_START_BYTES: u64 = 72 * 1024;
const STREAM_RETRY_STEP_BYTES: u64 = 96 * 1024;
const SEEK_COALESCE_MS: u64 = 25;
const DEVICE_RETRY_MIN_MS: u64 = 400;
const DEVICE_RETRY_MAX_MS: u64 = 16_000;
const DEVICE_INIT_WAIT_MS: u64 = 1_100;
const WATCHER_INTERVAL_MS: u64 = 450;
const STALL_THRESHOLD_MS: u64 = 3_200;
const STALL_COOLDOWN_MS: u64 = 8_000;
const ENDED_SUPPRESS_MS: u64 = 1_400;
const PLAY_HISTORY_THRESHOLD_MS: u64 = 1_000;

enum AudioThreadCmd {
    Reconnect,
    SwitchDevice(Option<String>),
}

#[derive(Debug, Clone, Default)]
pub struct PlaybackSnapshot {
    pub has_track: bool,
    pub is_playing: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
}

pub struct PlayTrackRequest {
    pub track_id: u64,
    pub duration_hint_ms: u64,
    pub prefer_hq: bool,
    pub cache_limit_mb: u64,
    pub track_meta: TrackPlaybackMeta,
    pub play_context: PlayContext,
}

#[derive(Clone)]
struct PlaySyncState {
    session_id: u64,
    meta: TrackPlaybackMeta,
    context: PlayContext,
    prefer_hq: bool,
    client: SoundCloudClient,
    play_reported: bool,
    pause_reported: bool,
}

#[derive(Clone)]
struct ActiveSource {
    track_id: u64,
    cached_path: Option<PathBuf>,
    duration_secs: f64,
    base_offset_secs: f64,
    last_wall_pos_secs: f64,
    prefer_hq: bool,
    cache_limit_mb: u64,
    client: Option<SoundCloudClient>,
    live: Option<Arc<LiveDownload>>,
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Computes updated song position given wall-clock playback elapsed delta and active playback speed.
pub fn advance_song_position(
    cur_song_secs: f64,
    last_wall_secs: f64,
    new_wall_secs: f64,
    speed: f32,
) -> f64 {
    let delta_wall = (new_wall_secs - last_wall_secs).max(0.0);
    (cur_song_secs + delta_wall * f64::from(speed.max(0.01))).max(0.0)
}

/// Detects cached 30-second preview snippets masquerading as full tracks when the full length is known.
pub fn is_poisoned_preview_cache(
    fallback_duration_secs: f64,
    decoded_duration_secs: Option<f64>,
) -> bool {
    fallback_duration_secs >= 50.0
        && decoded_duration_secs.is_some_and(|d| d > 0.0 && d <= 34.0)
}

/// Lists available OS audio output device names for the Settings device selector.
pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    let mut names = BTreeSet::new();
    for dev in devices {
        if let Ok(desc) = dev.description() {
            let name = desc.name().trim().to_string();
            if !name.is_empty() {
                names.insert(name);
            }
        }
    }
    names.into_iter().collect()
}

/// Streaming low-RAM audio engine backed by `rodio` + `cpal` + lock-free 10-band EQ.
///
/// Architectural guarantees:
/// - Never calls `rodio::Player::try_seek()` (eliminating the real-time audio callback deadlock);
///   all seeks decode/position synchronously on `spawn_blocking` *before* `Player::append`.
/// - Never holds `self.player` Mutex across blocking I/O or waits.
/// - Drops stale WASAPI sinks asynchronously and auto-recovers output streams with backoff.
#[derive(Clone)]
pub struct AudioEngine {
    rt: tokio::runtime::Handle,
    player: Arc<Mutex<Option<Player>>>,
    mixer: Arc<Mutex<Mixer>>,
    volume: Arc<Mutex<f32>>,
    speed: Arc<Mutex<f32>>,
    selected_device: Arc<Mutex<Option<String>>>,
    eq_params: Arc<EqParams>,
    active: Arc<Mutex<Option<ActiveSource>>>,
    position_secs: Arc<Mutex<f64>>,
    pending_seek: Arc<Mutex<Option<(u64, Instant)>>>,
    has_track: Arc<AtomicBool>,
    ended_notified: Arc<AtomicBool>,
    suppress_ended_until_ms: Arc<AtomicU64>,
    device_ready: Arc<AtomicBool>,
    device_error: Arc<AtomicBool>,
    device_reconnected: Arc<AtomicBool>,
    load_gen: Arc<AtomicU64>,
    loading_gen: Arc<AtomicU64>,
    seek_gen: Arc<AtomicU64>,
    play_session_id: Arc<AtomicU64>,
    play_sync: Arc<Mutex<Option<PlaySyncState>>>,
    audio_tx: Sender<AudioThreadCmd>,
    bg_tx: Arc<Mutex<Option<CbSender<BgAction>>>>,
    window_hidden: Arc<AtomicBool>,
    event_tx: CbSender<AppEvent>,
    repaint_notify: Arc<dyn Fn() + Send + Sync>,
    pub cache: AudioCache,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn drop_sink_detached(sink: Option<MixerDeviceSink>) {
    if let Some(s) = sink {
        let _ = std::thread::Builder::new()
            .name("audio-sink-drop".into())
            .spawn(move || drop(s));
    }
}

fn open_device_sink_resilient(
    preferred_name: Option<&str>,
    reconnect_tx: &Sender<AudioThreadCmd>,
    error_flag: &Arc<AtomicBool>,
) -> Result<MixerDeviceSink, String> {
    let make_cb = || {
        let sent = Arc::new(AtomicBool::new(false));
        let tx = reconnect_tx.clone();
        let err_flag = error_flag.clone();
        move |_err: cpal::StreamError| {
            err_flag.store(true, Ordering::Release);
            if !sent.swap(true, Ordering::AcqRel) {
                let _ = tx.send(AudioThreadCmd::Reconnect);
            }
        }
    };

    if let Some(target_name) = preferred_name.filter(|s| !s.trim().is_empty()) {
        let host = cpal::default_host();
        if let Ok(mut devs) = host.output_devices() {
            if let Some(dev) = devs.find(|d| {
                d.description()
                    .ok()
                    .is_some_and(|desc| desc.name() == target_name)
            }) {
                if let Ok(mut sink) = DeviceSinkBuilder::from_device(dev)
                    .and_then(|b| b.with_error_callback(make_cb()).open_sink_or_fallback())
                {
                    sink.log_on_drop(false);
                    return Ok(sink);
                }
            }
        }
    }

    if let Ok(mut sink) = DeviceSinkBuilder::from_default_device()
        .and_then(|b| b.with_error_callback(make_cb()).open_sink_or_fallback())
    {
        sink.log_on_drop(false);
        return Ok(sink);
    }

    let host = cpal::default_host();
    if let Ok(devs) = host.output_devices() {
        for dev in devs {
            let is_null = dev
                .description()
                .map(|d| d.driver().is_some_and(|drv| drv == "null"))
                .unwrap_or(false);
            if is_null {
                continue;
            }
            if let Ok(mut sink) = DeviceSinkBuilder::from_device(dev)
                .and_then(|b| b.with_error_callback(make_cb()).open_sink_or_fallback())
            {
                sink.log_on_drop(false);
                return Ok(sink);
            }
        }
    }

    Err("No usable audio output device available".to_string())
}

impl AudioEngine {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        rt: tokio::runtime::Handle,
        cache_dir: PathBuf,
        initial_volume: f32,
        initial_speed: f32,
        initial_device: Option<String>,
        eq_params: Arc<EqParams>,
        event_tx: CbSender<AppEvent>,
        window_hidden: Arc<AtomicBool>,
        repaint_notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<AudioThreadCmd>();
        let device_ready = Arc::new(AtomicBool::new(false));
        let device_error = Arc::new(AtomicBool::new(false));
        let device_reconnected = Arc::new(AtomicBool::new(false));

        let (silent_mixer, _silent_out) = rodio::mixer::mixer(
            NonZeroU16::new(2).unwrap(),
            NonZeroU32::new(48_000).unwrap(),
        );
        let shared_mixer = Arc::new(Mutex::new(silent_mixer));
        let selected_device = Arc::new(Mutex::new(initial_device.clone()));

        let mixer_thread = shared_mixer.clone();
        let ready_thread = device_ready.clone();
        let err_thread = device_error.clone();
        let reconn_thread = device_reconnected.clone();
        let tx_thread = cmd_tx.clone();
        let dev_thread = selected_device.clone();

        let _ = std::thread::Builder::new()
            .name("audio-output".into())
            .spawn(move || {
                let mut retry_ms = DEVICE_RETRY_MIN_MS;
                let mut sink: Option<MixerDeviceSink> = loop {
                    let wanted = lock_unpoisoned(&dev_thread).clone();
                    match open_device_sink_resilient(wanted.as_deref(), &tx_thread, &err_thread) {
                        Ok(s) => break Some(s),
                        Err(_) => {
                            err_thread.store(true, Ordering::Release);
                            std::thread::sleep(Duration::from_millis(retry_ms));
                            retry_ms = (retry_ms * 2).min(DEVICE_RETRY_MAX_MS);
                        }
                    }
                };
                if let Some(ref s) = sink {
                    *lock_unpoisoned(&mixer_thread) = s.mixer().clone();
                }
                err_thread.store(false, Ordering::Release);
                ready_thread.store(true, Ordering::Release);
                reconn_thread.store(true, Ordering::Release);

                let mut last_reconnect = Instant::now() - Duration::from_secs(10);

                while let Ok(cmd) = cmd_rx.recv() {
                    let (wanted, is_reconnect) = match cmd {
                        AudioThreadCmd::Reconnect => {
                            if last_reconnect.elapsed() < Duration::from_millis(450)
                                && !err_thread.load(Ordering::Acquire)
                                && sink.is_some()
                            {
                                continue;
                            }
                            last_reconnect = Instant::now();
                            (lock_unpoisoned(&dev_thread).clone(), true)
                        }
                        AudioThreadCmd::SwitchDevice(new_dev) => {
                            *lock_unpoisoned(&dev_thread) = new_dev.clone();
                            (new_dev, false)
                        }
                    };

                    // Drop old sink asynchronously first so a hung WASAPI driver can't wedge us.
                    drop_sink_detached(sink.take());
                    if is_reconnect {
                        std::thread::sleep(Duration::from_millis(120));
                    }

                    let mut opened = None;
                    for delay in [0u64, 200, 450, 900, 1600] {
                        if delay > 0 {
                            std::thread::sleep(Duration::from_millis(delay));
                        }
                        if let Ok(new_sink) =
                            open_device_sink_resilient(wanted.as_deref(), &tx_thread, &err_thread)
                        {
                            opened = Some(new_sink);
                            break;
                        }
                    }

                    if let Some(new_sink) = opened {
                        *lock_unpoisoned(&mixer_thread) = new_sink.mixer().clone();
                        sink = Some(new_sink);
                        err_thread.store(false, Ordering::Release);
                        ready_thread.store(true, Ordering::Release);
                        reconn_thread.store(true, Ordering::Release);
                    } else {
                        err_thread.store(true, Ordering::Release);
                    }
                }
            });

        let engine = Self {
            rt,
            player: Arc::new(Mutex::new(None)),
            mixer: shared_mixer,
            volume: Arc::new(Mutex::new(initial_volume.clamp(0.0, 1.0))),
            speed: Arc::new(Mutex::new(initial_speed.clamp(0.5, 2.0))),
            selected_device,
            eq_params,
            active: Arc::new(Mutex::new(None)),
            position_secs: Arc::new(Mutex::new(0.0)),
            pending_seek: Arc::new(Mutex::new(None)),
            has_track: Arc::new(AtomicBool::new(false)),
            ended_notified: Arc::new(AtomicBool::new(false)),
            suppress_ended_until_ms: Arc::new(AtomicU64::new(0)),
            device_ready,
            device_error,
            device_reconnected,
            load_gen: Arc::new(AtomicU64::new(0)),
            loading_gen: Arc::new(AtomicU64::new(0)),
            seek_gen: Arc::new(AtomicU64::new(0)),
            play_session_id: Arc::new(AtomicU64::new(0)),
            play_sync: Arc::new(Mutex::new(None)),
            audio_tx: cmd_tx,
            bg_tx: Arc::new(Mutex::new(None)),
            window_hidden,
            event_tx,
            repaint_notify,
            cache: AudioCache::new(cache_dir),
        };

        engine.spawn_watcher();
        engine
    }

    pub fn attach_headless_tx(&self, tx: CbSender<BgAction>) {
        *lock_unpoisoned(&self.bg_tx) = Some(tx);
    }

    fn abort_active_live(&self) {
        if let Some(ref mut act) = *lock_unpoisoned(&self.active) {
            if let Some(live) = act.live.take() {
                live.abort();
            }
        }
    }

    fn spawn_watcher(&self) {
        let engine = self.clone();
        let _ = std::thread::Builder::new()
            .name("audio-watcher".into())
            .spawn(move || {
                let mut last_pos_ms = 0u64;
                let mut last_progress = Instant::now();
                let mut stall_cooldown = Instant::now();

                loop {
                    std::thread::sleep(Duration::from_millis(WATCHER_INTERVAL_MS));

                    if engine.device_reconnected.swap(false, Ordering::Acquire) {
                        engine.reload_on_current_device();
                    }

                    if !engine.has_track.load(Ordering::Relaxed) {
                        last_pos_ms = 0;
                        last_progress = Instant::now();
                        continue;
                    }

                    let is_loading = engine.loading_gen.load(Ordering::Acquire) != 0;

                    let seek_in_flight = lock_unpoisoned(&engine.pending_seek)
                        .as_ref()
                        .is_some_and(|(_, at)| at.elapsed() < Duration::from_millis(900));
                    if seek_in_flight {
                        last_progress = Instant::now();
                        continue;
                    }

                    let speed = *lock_unpoisoned(&engine.speed);
                    let tick = {
                        let p_guard = lock_unpoisoned(&engine.player);
                        match p_guard.as_ref() {
                            None => None,
                            Some(p) if p.empty() => Some((true, 0.0, !p.is_paused())),
                            Some(p) => {
                                let wall_secs = p.get_pos().as_secs_f64();
                                let playing = !p.is_paused();
                                let mut active = lock_unpoisoned(&engine.active);
                                let mut pos_guard = lock_unpoisoned(&engine.position_secs);
                                let (last_wall, dur) = if let Some(ref mut act) = *active {
                                    let prev_wall = act.last_wall_pos_secs;
                                    act.last_wall_pos_secs = wall_secs;
                                    (prev_wall, act.duration_secs)
                                } else {
                                    (wall_secs, 0.0)
                                };
                                let next_pos =
                                    advance_song_position(*pos_guard, last_wall, wall_secs, speed);
                                let clamped = if dur > 0.0 {
                                    next_pos.min(dur)
                                } else {
                                    next_pos
                                };
                                *pos_guard = clamped;
                                Some((false, clamped, playing))
                            }
                        }
                    };

                    let Some((is_empty, updated_song_secs, playing)) = tick else {
                        continue;
                    };

                    if is_empty {
                        if is_loading {
                            last_progress = Instant::now();
                            continue;
                        }
                        let suppressed =
                            now_ms() < engine.suppress_ended_until_ms.load(Ordering::Relaxed);
                        if !engine.device_error.load(Ordering::Acquire)
                            && !suppressed
                            && !engine.ended_notified.swap(true, Ordering::Relaxed)
                        {
                            engine.report_pause_if_needed(Some("end"));
                            if engine.window_hidden.load(Ordering::Acquire) {
                                if let Some(ref tx) = *lock_unpoisoned(&engine.bg_tx) {
                                    let _ = tx.send(BgAction::AudioEnded);
                                }
                            } else {
                                let _ = engine.event_tx.send(AppEvent::AudioEnded);
                                (engine.repaint_notify)();
                            }
                        }
                        continue;
                    }

                    let pos_ms = (updated_song_secs * 1000.0) as u64;
                    let now = Instant::now();
                    if is_loading
                        || !playing
                        || pos_ms > last_pos_ms
                        || pos_ms < last_pos_ms.saturating_sub(500)
                    {
                        last_pos_ms = pos_ms;
                        last_progress = now;
                        continue;
                    }

                    if now < stall_cooldown || is_stream_waiting() {
                        last_progress = now;
                        continue;
                    }

                    if now.duration_since(last_progress).as_millis() as u64 > STALL_THRESHOLD_MS {
                        let _ = engine.audio_tx.send(AudioThreadCmd::Reconnect);
                        stall_cooldown = now + Duration::from_millis(STALL_COOLDOWN_MS);
                        last_progress = now;
                    }
                }
            });
    }

    async fn ensure_output_ready(&self) {
        if self.device_error.load(Ordering::Acquire) {
            let _ = self.audio_tx.send(AudioThreadCmd::Reconnect);
        }
        let deadline = Instant::now() + Duration::from_millis(DEVICE_INIT_WAIT_MS);
        while (!self.device_ready.load(Ordering::Acquire)
            || self.device_error.load(Ordering::Acquire))
            && Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn suppress_ended(&self) {
        self.suppress_ended_until_ms
            .store(now_ms() + ENDED_SUPPRESS_MS, Ordering::Relaxed);
    }

    fn clear_loading_if(&self, generation: u64) {
        let _ = self
            .loading_gen
            .compare_exchange(generation, 0, Ordering::Release, Ordering::Relaxed);
    }

    fn report_pause_if_needed(&self, pause_reason: Option<&'static str>) {
        let pos_ms = (*lock_unpoisoned(&self.position_secs) * 1000.0).round().max(0.0) as u64;
        let to_report = {
            let mut guard = lock_unpoisoned(&self.play_sync);
            if let Some(ref mut state) = *guard {
                if state.play_reported && !state.pause_reported {
                    state.pause_reported = true;
                    Some((state.client.clone(), state.meta.clone(), state.context.clone()))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((client, meta, context)) = to_report {
            self.rt.spawn(async move {
                let _ = client
                    .record_pause_to_cloud(&meta, &context, pos_ms, pause_reason)
                    .await;
            });
        }
    }

    fn begin_play_sync_session(
        &self,
        session_id: u64,
        client: SoundCloudClient,
        meta: TrackPlaybackMeta,
        context: PlayContext,
        prefer_hq: bool,
    ) {
        // Flush final listen position for the previous track before switching sessions.
        self.report_pause_if_needed(None);
        {
            let mut guard = lock_unpoisoned(&self.play_sync);
            *guard = Some(PlaySyncState {
                session_id,
                meta,
                context,
                prefer_hq,
                client,
                play_reported: false,
                pause_reported: false,
            });
        }
        self.schedule_play_threshold_sync(session_id);
    }

    fn schedule_play_threshold_sync(&self, session_id: u64) {
        let engine = self.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(PLAY_HISTORY_THRESHOLD_MS)).await;
            if engine.play_session_id.load(Ordering::Acquire) != session_id {
                return;
            }
            let is_playing = lock_unpoisoned(&engine.player)
                .as_ref()
                .is_some_and(|p| !p.is_paused());
            let ended_naturally = engine.ended_notified.load(Ordering::Acquire);
            if !is_playing && !ended_naturally {
                return;
            }

            let live_telemetry = lock_unpoisoned(&engine.active)
                .as_ref()
                .and_then(|a| a.live.as_ref())
                .and_then(|l| l.telemetry());

            let job = {
                let mut guard = lock_unpoisoned(&engine.play_sync);
                match guard.as_mut() {
                    Some(state) if state.session_id == session_id && !state.play_reported => {
                        if let Some(ref fresh) = live_telemetry {
                            state.meta.merge_fresh(fresh);
                        }
                        // Claim report slot immediately so concurrent resume calls never double-post.
                        state.play_reported = true;
                        Some((
                            state.client.clone(),
                            state.meta.clone(),
                            state.context.clone(),
                            state.prefer_hq,
                        ))
                    }
                    _ => None,
                }
            };

            let Some((client, meta, context, prefer_hq)) = job else {
                return;
            };

            match client.record_play_to_cloud(&meta, &context, prefer_hq).await {
                Ok(hydrated) => {
                    let mut guard = lock_unpoisoned(&engine.play_sync);
                    if let Some(ref mut state) = *guard {
                        if state.session_id == session_id {
                            state.meta.merge_fresh(&hydrated);
                        }
                    }
                }
                Err(_) => {
                    // Reset flag on hard failure only if the user hasn't switched tracks,
                    // keeping pause reporting quiet for an unreported play.
                    let mut guard = lock_unpoisoned(&engine.play_sync);
                    if let Some(ref mut state) = *guard {
                        if state.session_id == session_id {
                            state.play_reported = false;
                        }
                    }
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_player(
        &self,
        generation: u64,
        new_player: Player,
        meta: ActiveSource,
        initial_pos_secs: f64,
    ) {
        self.suppress_ended();
        self.clear_loading_if(generation);
        let old_player = {
            let mut guard = lock_unpoisoned(&self.player);
            let old = guard.take();
            *guard = Some(new_player);
            let mut active = lock_unpoisoned(&self.active);
            if let Some(ref mut prev) = *active {
                if let Some(live) = prev.live.take() {
                    live.abort();
                }
            }
            *active = Some(meta);
            *lock_unpoisoned(&self.position_secs) = initial_pos_secs;
            old
        };
        if let Some(old) = old_player {
            old.stop();
        }
        self.has_track.store(true, Ordering::Relaxed);
        self.ended_notified.store(false, Ordering::Relaxed);
    }

    fn reload_on_current_device(&self) {
        let (src_snapshot, resume_pos, was_paused) = {
            let active = lock_unpoisoned(&self.active);
            let Some(ref src) = *active else {
                return;
            };
            let paused = lock_unpoisoned(&self.player)
                .as_ref()
                .map(|pl| pl.is_paused())
                .unwrap_or(false);
            let pos = *lock_unpoisoned(&self.position_secs);
            (src.clone(), pos, paused)
        };

        let speed = *lock_unpoisoned(&self.speed);
        if let Some(ref path) = src_snapshot.cached_path {
            if let Ok((new_player, _, applied_seek)) =
                self.build_player_from_file_at_offset(path, was_paused, speed, resume_pos)
            {
                self.suppress_ended();
                if let Some(ref mut act) = *lock_unpoisoned(&self.active) {
                    act.base_offset_secs = applied_seek;
                    act.last_wall_pos_secs = 0.0;
                }
                *lock_unpoisoned(&self.position_secs) = applied_seek;
                let mut guard = lock_unpoisoned(&self.player);
                if let Some(old) = guard.take() {
                    old.stop();
                }
                *guard = Some(new_player);
                return;
            }
        }

        // Uncached live-streaming track: spawn async recovery stream from `resume_pos`.
        let Some(client) = src_snapshot.client.clone() else {
            return;
        };
        let generation = self.load_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.loading_gen.store(generation, Ordering::Release);
        self.abort_active_live();
        if let Some(old) = lock_unpoisoned(&self.player).take() {
            old.stop();
        }
        let eng = self.clone();
        self.rt.spawn(async move {
            eng.stream_from_offset_pipeline(
                client,
                src_snapshot.track_id,
                resume_pos,
                src_snapshot.duration_secs,
                src_snapshot.prefer_hq,
                src_snapshot.cache_limit_mb,
                was_paused,
                generation,
                None,
            )
            .await;
        });
    }

    fn build_player_from_file_at_offset(
        &self,
        path: &PathBuf,
        start_paused: bool,
        target_speed: f32,
        initial_seek_secs: f64,
    ) -> Result<(Player, Option<f64>, f64), String> {
        let mut file =
            File::open(path).map_err(|e| format!("Failed to open {}: {e}", path.display()))?;
        let byte_len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut head = [0u8; 64];
        let n = file.read(&mut head).unwrap_or(0);
        drop(file);

        let opus = is_ogg_opus(&head[..n]);
        let file =
            File::open(path).map_err(|e| format!("Failed to reopen {}: {e}", path.display()))?;
        let mixer = lock_unpoisoned(&self.mixer).clone();
        let vol = *lock_unpoisoned(&self.volume);
        create_player_from_reader(
            file,
            byte_len,
            true,
            opus,
            &mixer,
            vol,
            target_speed,
            initial_seek_secs,
            self.eq_params.clone(),
            start_paused,
        )
    }

    pub fn set_output_device(&self, device_name: Option<String>) {
        let _ = self.audio_tx.send(AudioThreadCmd::SwitchDevice(device_name));
    }

    #[allow(dead_code)]
    pub fn set_speed(&self, speed: f32) {
        let clamped = speed.clamp(0.5, 2.0);
        *lock_unpoisoned(&self.speed) = clamped;
        if let Some(ref p) = *lock_unpoisoned(&self.player) {
            p.set_speed(clamped);
        }
    }

    #[allow(dead_code)]
    pub fn set_eq(&self, enabled: bool, gains: &Gains, no_clip: bool) {
        self.eq_params.set(enabled, gains, no_clip);
    }

    #[allow(dead_code)]
    pub fn eq_active(&self) -> bool {
        self.eq_params.is_active()
    }

    pub fn active_track_id(&self) -> Option<u64> {
        lock_unpoisoned(&self.active).as_ref().map(|a| a.track_id)
    }

    pub fn cache_stats(&self) -> (u64, usize) {
        self.cache.stats()
    }

    pub fn clear_cache(&self) -> Result<usize, String> {
        self.cache.clear(self.active_track_id())
    }

    pub fn enforce_cache_limit(&self, limit_mb: u64) -> usize {
        self.cache.enforce_limit(limit_mb, self.active_track_id())
    }

    #[allow(dead_code)]
    pub fn selected_device(&self) -> Option<String> {
        lock_unpoisoned(&self.selected_device).clone()
    }

    /// Plays a track by ID cleanly from `0.0s` (cached file first, else streaming `.part`).
    pub fn play_track(&self, client: SoundCloudClient, req: PlayTrackRequest) -> u64 {
        let generation = self.load_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let play_session = self.play_session_id.fetch_add(1, Ordering::AcqRel) + 1;
        self.loading_gen.store(generation, Ordering::Release);
        self.seek_gen.fetch_add(1, Ordering::AcqRel);
        *lock_unpoisoned(&self.pending_seek) = None;
        if self.active_track_id() == Some(req.track_id) {
            self.abort_active_live();
        }

        let engine = self.clone();
        let fallback_duration = (req.duration_hint_ms as f64) / 1000.0;
        let track_meta = req.track_meta;
        let play_context = req.play_context;

        self.rt.spawn(async move {
            engine.ensure_output_ready().await;

            // 1. Fast cached path (opens File via 64 KB BufReader, zero full-track RAM).
            if let Some(cached) = engine.cache.resolve_valid_cached(req.track_id) {
                let engine_clone = engine.clone();
                let path_clone = cached.clone();
                let speed = *lock_unpoisoned(&engine.speed);
                let res = tokio::task::spawn_blocking(move || {
                    engine_clone.build_player_from_file_at_offset(&path_clone, false, speed, 0.0)
                })
                .await
                .map_err(|e| format!("Audio decode join failed: {e}"))
                .and_then(|r| r);

                if engine.load_gen.load(Ordering::Acquire) != generation {
                    if let Ok((p, _, _)) = res {
                        p.stop();
                    }
                    return;
                }
                match res {
                    Ok((player, decoded_dur, _)) => {
                        if is_poisoned_preview_cache(fallback_duration, decoded_dur) {
                            player.stop();
                            let _ = std::fs::remove_file(&cached);
                            let _ = std::fs::remove_file(engine.cache.quality_path(req.track_id));
                        } else {
                            let dur = decoded_dur.unwrap_or(fallback_duration).max(fallback_duration);
                            let quality = engine.cache.read_quality(req.track_id);
                            engine.commit_player(
                                generation,
                                player,
                                ActiveSource {
                                    track_id: req.track_id,
                                    cached_path: Some(cached),
                                    duration_secs: dur,
                                    base_offset_secs: 0.0,
                                    last_wall_pos_secs: 0.0,
                                    prefer_hq: req.prefer_hq,
                                    cache_limit_mb: req.cache_limit_mb,
                                    client: Some(client.clone()),
                                    live: None,
                                },
                                0.0,
                            );
                            engine.begin_play_sync_session(
                                play_session,
                                client,
                                track_meta,
                                play_context,
                                req.prefer_hq,
                            );
                            let _ = engine
                                .event_tx
                                .send(AppEvent::TrackLoadReady { generation, quality });
                            (engine.repaint_notify)();
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = std::fs::remove_file(&cached);
                        let _ = std::fs::remove_file(engine.cache.quality_path(req.track_id));
                    }
                }
            }

            // 2. Streaming download from 0.0s with full-track disk caching.
            engine
                .stream_from_offset_pipeline(
                    client,
                    req.track_id,
                    0.0,
                    fallback_duration,
                    req.prefer_hq,
                    req.cache_limit_mb,
                    false,
                    generation,
                    Some((play_session, track_meta, play_context)),
                )
                .await;
        });

        generation
    }

    /// Zero-deadlock asynchronous seek from ANY thread:
    /// seeks on `spawn_blocking` pre-append (cached) or streams from HLS/Range offset (uncached).
    pub fn seek_async(&self, client: SoundCloudClient, target_secs: f64) {
        if !target_secs.is_finite() {
            return;
        }
        let Some((src, was_paused)) = ({
            let active = lock_unpoisoned(&self.active);
            let paused = lock_unpoisoned(&self.player)
                .as_ref()
                .map(|p| p.is_paused())
                .unwrap_or(false);
            active.as_ref().map(|a| (a.clone(), paused))
        }) else {
            return;
        };

        let clamped = target_secs.clamp(0.0, src.duration_secs.max(target_secs));
        let sgen = self.seek_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.suppress_ended();
        *lock_unpoisoned(&self.pending_seek) = Some((sgen, Instant::now()));
        *lock_unpoisoned(&self.position_secs) = clamped;
        self.ended_notified.store(false, Ordering::Relaxed);

        let engine = self.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(SEEK_COALESCE_MS)).await;
            if engine.seek_gen.load(Ordering::Acquire) != sgen {
                return;
            }

            engine.ensure_output_ready().await;
            if engine.seek_gen.load(Ordering::Acquire) != sgen {
                return;
            }

            // Path A: Full file cached on disk -> seek pre-append on blocking pool (never Player::try_seek!).
            let resolved_cache = src
                .cached_path
                .clone()
                .or_else(|| engine.cache.resolve_valid_cached(src.track_id));
            if let Some(path) = resolved_cache {
                let eng = engine.clone();
                let path_c = path.clone();
                let target_speed = *lock_unpoisoned(&engine.speed);
                let built = tokio::task::spawn_blocking(move || {
                    eng.build_player_from_file_at_offset(&path_c, was_paused, target_speed, clamped)
                })
                .await
                .map_err(|e| format!("Cached seek join error: {e}"))
                .and_then(|r| r);

                if engine.seek_gen.load(Ordering::Acquire) != sgen {
                    if let Ok((p, _, _)) = built {
                        p.stop();
                    }
                    return;
                }

                if let Ok((new_player, _dur, applied_seek)) = built {
                    let generation = engine.load_gen.load(Ordering::Acquire);
                    engine.commit_player(
                        generation,
                        new_player,
                        ActiveSource {
                            track_id: src.track_id,
                            cached_path: Some(path),
                            duration_secs: src.duration_secs,
                            base_offset_secs: applied_seek,
                            last_wall_pos_secs: 0.0,
                            prefer_hq: src.prefer_hq,
                            cache_limit_mb: src.cache_limit_mb,
                            client: Some(client),
                            live: None,
                        },
                        applied_seek,
                    );
                    engine.clear_pending_seek(sgen);
                    (engine.repaint_notify)();
                    return;
                }
            }

            // Path B: Uncached live track -> abort previous stream cleanly and open at target offset.
            let generation = engine.load_gen.fetch_add(1, Ordering::AcqRel) + 1;
            engine.loading_gen.store(generation, Ordering::Release);
            engine.abort_active_live();
            if let Some(old) = lock_unpoisoned(&engine.player).take() {
                old.stop();
            }

            let _ = engine.event_tx.send(AppEvent::TrackBuffering {
                generation,
                buffering: true,
            });
            (engine.repaint_notify)();

            engine
                .stream_from_offset_pipeline(
                    client,
                    src.track_id,
                    clamped,
                    src.duration_secs,
                    src.prefer_hq,
                    src.cache_limit_mb,
                    was_paused,
                    generation,
                    None,
                )
                .await;
            engine.clear_pending_seek(sgen);
        });
    }

    fn clear_pending_seek(&self, sgen: u64) {
        let mut g = lock_unpoisoned(&self.pending_seek);
        if g.is_some_and(|(id, _)| id == sgen) {
            *g = None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn stream_from_offset_pipeline(
        &self,
        client: SoundCloudClient,
        track_id: u64,
        start_offset_secs: f64,
        fallback_duration: f64,
        prefer_hq: bool,
        cache_limit_mb: u64,
        start_paused: bool,
        generation: u64,
        mut play_sync_start: Option<(u64, TrackPlaybackMeta, PlayContext)>,
    ) {
        let seeking_mid = start_offset_secs > 0.5;
        let part_path = if seeking_mid {
            self.cache.seek_part_path(track_id, generation)
        } else {
            self.cache.part_path(track_id, generation)
        };
        let final_path = self.cache.track_path(track_id);

        let live_guard = register_live(track_id, part_path.clone());
        let live_ref = live_guard.live.clone();
        let sink = match DiskStreamSink::create(part_path.clone(), live_ref.clone()) {
            Ok(s) => Arc::new(s),
            Err(err) => {
                self.clear_loading_if(generation);
                let _ = self
                    .event_tx
                    .send(AppEvent::TrackLoadFailed { generation, error: err });
                (self.repaint_notify)();
                return;
            }
        };

        let dl_client = client.clone();
        let dl_sink = sink.clone();
        let dl_final = final_path.clone();
        let dl_part = part_path.clone();
        let dl_task = tokio::spawn(async move {
            let res = dl_client
                .stream_track_from_offset(
                    track_id,
                    prefer_hq,
                    start_offset_secs,
                    fallback_duration,
                    dl_sink.as_ref(),
                )
                .await;
            match res {
                Ok(outcome) => {
                    live_guard.complete();
                    if outcome.is_complete_from_zero {
                        dl_sink.finalize_to(&dl_final)?;
                    }
                    Ok(outcome)
                }
                Err(e) => {
                    drop(live_guard);
                    let _ = std::fs::remove_file(&dl_part);
                    Err(e)
                }
            }
        });

        let mut next_probe_bytes = if seeking_mid {
            STREAM_SEEK_START_BYTES
        } else {
            STREAM_START_BYTES
        };

        let mut stream_started = false;
        let mut active_quality = if prefer_hq {
            StreamQuality::Hq256
        } else {
            StreamQuality::Standard
        };

        loop {
            if self.load_gen.load(Ordering::Acquire) != generation || live_ref.is_aborted() {
                live_ref.abort();
                dl_task.abort();
                self.clear_loading_if(generation);
                let _ = std::fs::remove_file(&part_path);
                return;
            }

            if let Some(live) = get_live(track_id) {
                if Arc::ptr_eq(&live, &live_ref) {
                    let written = live.written();
                    let total = live.total();
                    let ready = written >= next_probe_bytes
                        || (!live.is_running() && written > 0)
                        || (total > 0 && written >= total);
                    if ready {
                        let origin_secs = live.start_offset_secs();
                        let live_for_decode = live.clone();
                        let engine_for_decode = self.clone();
                        let built = tokio::task::spawn_blocking(move || {
                            let mut head = [0u8; 64];
                            let n = File::open(&live_for_decode.part_path)
                                .and_then(|mut f| f.read(&mut head))
                                .map_err(|e| format!("Open live stream failed: {e}"))?;
                            let opus = is_ogg_opus(&head[..n]);
                            let total = live_for_decode.total();
                            let reader = GrowingReader::open(live_for_decode)
                                .map_err(|e| format!("GrowingReader failed: {e}"))?;
                            let mixer = lock_unpoisoned(&engine_for_decode.mixer).clone();
                            let vol = *lock_unpoisoned(&engine_for_decode.volume);
                            let speed = *lock_unpoisoned(&engine_for_decode.speed);
                            create_player_from_reader(
                                reader,
                                total,
                                false,
                                opus,
                                &mixer,
                                vol,
                                speed,
                                0.0,
                                engine_for_decode.eq_params.clone(),
                                start_paused,
                            )
                        })
                        .await
                        .map_err(|e| format!("Live decode task error: {e}"))
                        .and_then(|r| r);

                        if self.load_gen.load(Ordering::Acquire) != generation
                            || live_ref.is_aborted()
                        {
                            if let Ok((p, _, _)) = built {
                                p.stop();
                            }
                            live_ref.abort();
                            dl_task.abort();
                            self.clear_loading_if(generation);
                            let _ = std::fs::remove_file(&part_path);
                            return;
                        }

                        match built {
                            Ok((player, decoded_dur, _)) => {
                                let is_preview = live_ref.is_preview();
                                if is_preview {
                                    active_quality = StreamQuality::Preview;
                                }
                                let live_dur = live_ref.resolved_duration_secs().unwrap_or(0.0);
                                let dur = if is_preview {
                                    decoded_dur
                                        .or_else(|| live_ref.resolved_duration_secs())
                                        .unwrap_or(30.0)
                                } else {
                                    fallback_duration
                                        .max(decoded_dur.unwrap_or(0.0))
                                        .max(live_dur)
                                };
                                self.commit_player(
                                    generation,
                                    player,
                                    ActiveSource {
                                        track_id,
                                        cached_path: None,
                                        duration_secs: dur,
                                        base_offset_secs: origin_secs,
                                        last_wall_pos_secs: 0.0,
                                        prefer_hq,
                                        cache_limit_mb,
                                        client: Some(client.clone()),
                                        live: Some(live_ref.clone()),
                                    },
                                    origin_secs,
                                );
                                if let Some((ps_id, mut meta, ctx)) = play_sync_start.take() {
                                    if let Some(fresh) = live_ref.telemetry() {
                                        meta.merge_fresh(&fresh);
                                    }
                                    self.begin_play_sync_session(
                                        ps_id,
                                        client.clone(),
                                        meta,
                                        ctx,
                                        prefer_hq,
                                    );
                                }
                                let _ = self.event_tx.send(AppEvent::TrackLoadReady {
                                    generation,
                                    quality: active_quality,
                                });
                                (self.repaint_notify)();
                                stream_started = true;
                                break;
                            }
                            Err(_) => {
                                // Retry after receiving additional bytes (covers late moov atoms).
                                next_probe_bytes = written.saturating_add(STREAM_RETRY_STEP_BYTES);
                            }
                        }
                    }
                }
            }

            if dl_task.is_finished() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }

        match dl_task.await {
            Ok(Ok(outcome)) => {
                if self.load_gen.load(Ordering::Acquire) != generation {
                    let _ = std::fs::remove_file(&part_path);
                    return;
                }
                active_quality = outcome.quality;
                if outcome.is_complete_from_zero {
                    self.cache.write_quality(track_id, outcome.quality);
                }

                if stream_started {
                    let resolved_dur = outcome
                        .resolved_duration_secs
                        .unwrap_or(0.0)
                        .max(live_ref.resolved_duration_secs().unwrap_or(0.0));
                    if let Some(ref mut act) = *lock_unpoisoned(&self.active) {
                        if act.track_id == track_id {
                            if outcome.quality.is_preview() {
                                act.duration_secs = if resolved_dur > 1.0 { resolved_dur } else { 30.0 };
                            } else {
                                if outcome.is_complete_from_zero {
                                    act.cached_path = Some(final_path.clone());
                                }
                                if resolved_dur > act.duration_secs {
                                    act.duration_secs = resolved_dur;
                                }
                            }
                            act.live = None;
                        }
                    }
                    let _ = self.event_tx.send(AppEvent::TrackLoadReady {
                        generation,
                        quality: active_quality,
                    });
                    (self.repaint_notify)();
                    if !outcome.is_complete_from_zero {
                        // Do not leave orphaned seek part once player finishes or re-opens.
                    }
                } else {
                    let decode_path = if outcome.is_complete_from_zero {
                        final_path.clone()
                    } else {
                        part_path.clone()
                    };
                    let seek_to = if outcome.is_complete_from_zero && seeking_mid {
                        start_offset_secs
                    } else {
                        0.0
                    };
                    let origin = if outcome.is_complete_from_zero {
                        seek_to
                    } else {
                        live_ref.start_offset_secs()
                    };
                    let engine_clone = self.clone();
                    let speed = *lock_unpoisoned(&self.speed);
                    let built = tokio::task::spawn_blocking(move || {
                        engine_clone.build_player_from_file_at_offset(
                            &decode_path,
                            start_paused,
                            speed,
                            seek_to,
                        )
                    })
                    .await
                    .map_err(|e| format!("Audio decode join failed: {e}"))
                    .and_then(|r| r);

                    if self.load_gen.load(Ordering::Acquire) != generation {
                        if let Ok((p, _, _)) = built {
                            p.stop();
                        }
                        if !outcome.is_complete_from_zero {
                            let _ = std::fs::remove_file(&part_path);
                        }
                        return;
                    }

                    match built {
                        Ok((player, decoded_dur, _)) => {
                            let dur = if outcome.quality.is_preview() {
                                decoded_dur
                                    .or(outcome.resolved_duration_secs)
                                    .or_else(|| live_ref.resolved_duration_secs())
                                    .unwrap_or(30.0)
                            } else {
                                decoded_dur
                                    .unwrap_or(fallback_duration)
                                    .max(fallback_duration)
                                    .max(outcome.resolved_duration_secs.unwrap_or(0.0))
                                    .max(live_ref.resolved_duration_secs().unwrap_or(0.0))
                            };
                            self.commit_player(
                                generation,
                                player,
                                ActiveSource {
                                    track_id,
                                    cached_path: outcome.is_complete_from_zero.then_some(final_path),
                                    duration_secs: dur,
                                    base_offset_secs: origin,
                                    last_wall_pos_secs: 0.0,
                                    prefer_hq,
                                    cache_limit_mb,
                                    client: Some(client.clone()),
                                    live: None,
                                },
                                origin,
                            );
                            if let Some((ps_id, mut meta, ctx)) = play_sync_start.take() {
                                if let Some(fresh) = live_ref.telemetry() {
                                    meta.merge_fresh(&fresh);
                                }
                                self.begin_play_sync_session(
                                    ps_id,
                                    client,
                                    meta,
                                    ctx,
                                    prefer_hq,
                                );
                            }
                            let _ = self.event_tx.send(AppEvent::TrackLoadReady {
                                generation,
                                quality: active_quality,
                            });
                        }
                        Err(e) => {
                            self.clear_loading_if(generation);
                            let _ = self.event_tx.send(AppEvent::TrackLoadFailed {
                                generation,
                                error: e,
                            });
                        }
                    }
                    if !outcome.is_complete_from_zero {
                        let _ = std::fs::remove_file(&part_path);
                    }
                    (self.repaint_notify)();
                }

                if outcome.is_complete_from_zero {
                    let cache = self.cache.clone();
                    tokio::task::spawn_blocking(move || {
                        cache.enforce_limit(cache_limit_mb, Some(track_id));
                    });
                }
            }
            Ok(Err(err)) => {
                self.clear_loading_if(generation);
                let _ = std::fs::remove_file(&part_path);
                if self.load_gen.load(Ordering::Acquire) == generation && !stream_started {
                    let _ = self.event_tx.send(AppEvent::TrackLoadFailed {
                        generation,
                        error: err,
                    });
                    (self.repaint_notify)();
                }
            }
            Err(err) => {
                self.clear_loading_if(generation);
                let _ = std::fs::remove_file(&part_path);
                if self.load_gen.load(Ordering::Acquire) == generation && !stream_started {
                    let _ = self.event_tx.send(AppEvent::TrackLoadFailed {
                        generation,
                        error: format!("Download task failed: {err}"),
                    });
                    (self.repaint_notify)();
                }
            }
        }
    }

    fn on_playback_resumed(&self) {
        let pending_session = {
            let mut guard = lock_unpoisoned(&self.play_sync);
            if let Some(ref mut state) = *guard {
                if state.play_reported {
                    state.pause_reported = false;
                    None
                } else {
                    Some(state.session_id)
                }
            } else {
                None
            }
        };
        if let Some(sid) = pending_session {
            self.schedule_play_threshold_sync(sid);
        }
    }

    pub fn play(&self) {
        if self.device_error.load(Ordering::Acquire) {
            let _ = self.audio_tx.send(AudioThreadCmd::Reconnect);
        }
        if let Some(ref p) = *lock_unpoisoned(&self.player) {
            p.play();
        }
        self.on_playback_resumed();
    }

    pub fn pause(&self) {
        if let Some(ref p) = *lock_unpoisoned(&self.player) {
            p.pause();
        }
        self.report_pause_if_needed(Some("pause"));
    }

    pub fn toggle_pause(&self) -> bool {
        let now_playing = if let Some(ref p) = *lock_unpoisoned(&self.player) {
            if p.is_paused() {
                if self.device_error.load(Ordering::Acquire) {
                    let _ = self.audio_tx.send(AudioThreadCmd::Reconnect);
                }
                p.play();
                Some(true)
            } else {
                p.pause();
                Some(false)
            }
        } else {
            None
        };
        match now_playing {
            Some(true) => {
                self.on_playback_resumed();
                true
            }
            Some(false) => {
                self.report_pause_if_needed(Some("pause"));
                false
            }
            None => false,
        }
    }

    pub fn stop(&self) {
        self.report_pause_if_needed(Some("pause"));
        self.has_track.store(false, Ordering::Relaxed);
        self.load_gen.fetch_add(1, Ordering::AcqRel);
        self.play_session_id.fetch_add(1, Ordering::AcqRel);
        self.loading_gen.store(0, Ordering::Release);
        self.seek_gen.fetch_add(1, Ordering::AcqRel);
        *lock_unpoisoned(&self.play_sync) = None;
        *lock_unpoisoned(&self.pending_seek) = None;
        self.abort_active_live();
        if let Some(old) = lock_unpoisoned(&self.player).take() {
            old.stop();
        }
        *lock_unpoisoned(&self.active) = None;
        *lock_unpoisoned(&self.position_secs) = 0.0;
    }

    pub fn set_volume(&self, vol: f32) {
        let clamped = vol.clamp(0.0, 1.0);
        *lock_unpoisoned(&self.volume) = clamped;
        if let Some(ref p) = *lock_unpoisoned(&self.player) {
            p.set_volume(clamped);
        }
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        let has_track = self.has_track.load(Ordering::Relaxed);
        if !has_track {
            return PlaybackSnapshot::default();
        }
        let is_playing = lock_unpoisoned(&self.player)
            .as_ref()
            .map(|p| !p.is_paused() && !p.empty())
            .unwrap_or(false);
        let position_secs = *lock_unpoisoned(&self.position_secs);
        let duration_secs = lock_unpoisoned(&self.active)
            .as_ref()
            .map(|a| a.duration_secs)
            .unwrap_or(0.0);

        PlaybackSnapshot {
            has_track,
            is_playing,
            position_secs,
            duration_secs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_and_offset_position_math_stays_exact() {
        let pos = advance_song_position(120.0, 0.0, 4.0, 1.5);
        assert!((pos - 126.0).abs() < 1e-6);

        let flat = advance_song_position(45.0, 10.0, 9.8, 1.0);
        assert!((flat - 45.0).abs() < 1e-6);
    }

    #[test]
    fn poisoned_preview_cache_detection_protects_fmp4_and_genuine_short_tracks() {
        assert!(is_poisoned_preview_cache(201.6, Some(30.02)));
        assert!(!is_poisoned_preview_cache(201.6, None));
        assert!(!is_poisoned_preview_cache(28.0, Some(28.0)));
        assert!(!is_poisoned_preview_cache(201.6, Some(201.6)));
    }
}
