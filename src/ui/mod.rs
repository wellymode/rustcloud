pub mod equalizer;
pub mod icons;
pub mod lyrics_panel;
pub mod player_bar;
pub mod profile_view;
pub mod theme;
pub mod views;
pub mod widgets;

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use egui::{
    pos2, vec2, Align, Color32, CursorIcon, Key, Layout, Modifiers, Rect, RichText, Sense, Stroke,
    StrokeKind,
};
use raw_window_handle::HasWindowHandle as _;
use winit::window::{ResizeDirection, Window};

use crate::api::feed::{append_dedup_capped, MAX_FEED_ITEMS};
use crate::api::history::{PlayContext, PlayTrigger, TrackPlaybackMeta};
use crate::api::recommendations::MAX_CLOUD_HISTORY;
use crate::api::updates::{check_github_updates, UpdateStatus};
use crate::api::SoundCloudClient;
use crate::artwork::ArtworkCache;
use crate::audio::{
    list_output_devices, AudioEngine, EqParams, HeadlessController, MediaAction, MediaController,
    PlayTrackRequest, PlaybackSnapshot,
};
use crate::config::{
    extract_smart_token, AppConfig, DownloadFormatPreference, Language, ThemeMode,
    MIN_WINDOW_OPACITY,
};
use crate::i18n::{count_files, format_limit_label, plural_ru, tr};
use crate::lyrics::{fetch_lyrics, normalize_soundcloud_meta};
use crate::models::{
    AppEvent, FeedFilter, FeedItem, ForYouTab, HomeItem, HomeShelf, LyricsData, LyricsState,
    NavTab, Notice, NoticeKind, Playlist, ProfileTab, RecommendedPlaylist, RepeatMode, SearchMode,
    StreamQuality, Track, User, UserProfile,
};
use crate::platform::{
    apply_dark_mode_chrome, is_system_transparency_enabled, resolve_effective_backdrop_mode,
    set_window_backdrop_mode, NativeApp, TrayAction, TrayController, WindowBackdropMode,
};
use crate::ui::player_bar::PLAYER_BAR_HEIGHT;
use crate::ui::theme::{
    lerp_color, mix_color, mono, regular, scale_alpha, semibold, Palette, ACCENT_MONO,
    CLOSE_HOVER_RED, ERROR_RED, RADIUS_CARD, RADIUS_CTRL, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, ZERO_RADIUS,
};

const SEARCH_PAGE_SIZE: usize = 25;
const LYRICS_CACHE_CAPACITY: usize = 32;

struct PendingTrackLoad {
    generation: u64,
    track: Track,
    queue_index: usize,
    new_queue: Option<Vec<Track>>,
    new_context: Option<PlayContext>,
}

pub struct RustCloudApp {
    rt: tokio::runtime::Handle,
    cfg_path: PathBuf,
    pub cfg: AppConfig,
    client: SoundCloudClient,
    pub audio: AudioEngine,
    pub audio_snap: PlaybackSnapshot,
    headless: HeadlessController,
    media: MediaController,
    tray: Option<TrayController>,
    pub artwork: ArtworkCache,

    event_tx: Sender<AppEvent>,
    event_rx: Receiver<AppEvent>,
    media_rx: Receiver<MediaAction>,
    tray_rx: Receiver<TrayAction>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
    hide_requested: bool,
    explicit_quit: bool,

    // Navigation & Account
    pub nav_tab: NavTab,
    pub user: Option<User>,
    pub auth_verifying: bool,
    pub token_input: String,
    pub oauth_in_progress: bool,
    pub oauth_pending_url: Option<String>,
    pub oauth_pending_host: Option<String>,
    oauth_cancel: Option<Arc<AtomicBool>>,
    oauth_flow_gen: u64,
    pub show_cookie_login: bool,
    pub web_discover_input: String,
    pub web_discover_verifying: bool,

    // Search
    pub search_mode: SearchMode,
    pub search_query: String,
    pub search_results: Vec<Track>,
    pub search_has_more: bool,
    pub search_loading: bool,
    pub search_submitted: bool,
    pub search_users_results: Vec<UserProfile>,
    pub search_users_has_more: bool,
    pub search_users_loading: bool,
    pub search_users_submitted: bool,
    pub focus_search_next_frame: bool,

    // Artist profile page
    pub active_profile_id: Option<u64>,
    pub active_profile: Option<UserProfile>,
    profile_history: Vec<u64>,
    profile_return_tab: NavTab,
    pub profile_tab: ProfileTab,
    pub profile_loading: bool,
    pub profile_error: Option<String>,
    pub profile_bio_expanded: bool,
    pub profile_follow_busy: bool,
    pub profile_top_tracks: Vec<Track>,
    pub profile_tracks: Vec<Track>,
    pub profile_tracks_next_href: Option<String>,
    pub profile_tracks_loading: bool,
    pub profile_reposts: Vec<Track>,
    pub profile_reposts_next_href: Option<String>,
    pub profile_reposts_loading: bool,
    pub profile_reposts_loaded: bool,
    pub profile_playlists: Vec<Playlist>,
    pub profile_selected_playlist_id: Option<u64>,
    pub profile_playlist_tracks_loading: bool,
    pub profile_likes: Vec<Track>,
    pub profile_likes_next_href: Option<String>,
    pub profile_likes_loading: bool,
    pub profile_likes_loaded: bool,
    profile_gen: u64,

    // Library
    pub likes: Vec<Track>,
    pub liked_track_ids: HashSet<u64>,
    pub likes_filter: String,
    pub likes_next_href: Option<String>,
    pub likes_loading: bool,

    // Following feed (strictly on-demand, capped at MAX_FEED_ITEMS)
    pub feed_items: Vec<FeedItem>,
    pub feed_filter: FeedFilter,
    pub feed_next_href: Option<String>,
    pub feed_loading: bool,
    pub feed_loaded_once: bool,
    pub feed_error: Option<String>,
    feed_gen: u64,

    // Native SoundCloud Home shelves & cloud Recently played (strictly on-demand, bounded)
    pub for_you_tab: ForYouTab,
    pub rec_shelves: Vec<HomeShelf>,
    pub cloud_play_history: Vec<Track>,
    pub history_clear_confirm: bool,
    pub history_clearing: bool,
    pub rec_loading: bool,
    pub rec_loaded_once: bool,
    pub rec_error: Option<String>,
    pub rec_selected_playlist_id: Option<u64>,
    pub rec_playlist_tracks_loading: bool,
    rec_gen: u64,

    // SoundCloud cloud playlists
    pub playlists: Vec<Playlist>,
    pub playlists_loading: bool,
    pub selected_playlist_id: Option<u64>,
    pub playlist_tracks_loading: bool,
    pub new_playlist_open: bool,
    pub new_playlist_name: String,
    pub new_playlist_public: bool,
    pub rename_playlist_open: bool,
    pub rename_playlist_name: String,
    pub delete_playlist_confirm: bool,
    pub playlist_exporting: bool,
    playlist_like_busy: HashSet<u64>,
    pub queue_save_open: bool,
    pub queue_save_name: String,
    playlist_picker_track: Option<Track>,
    playlist_picker_new_name: String,
    playlist_picker_opened_this_frame: bool,

    // On-demand track downloads (bounded concurrency, zero idle overhead)
    pub downloading_track_ids: HashSet<u64>,
    download_dialog_open: bool,
    download_sem: Arc<tokio::sync::Semaphore>,

    // Disk cache stats cache (avoids fs::read_dir every frame in Settings)
    cache_stats_cached: (u64, usize),
    cache_stats_updated_at: f64,
    pub update_status: UpdateStatus,

    // Queue & Playback
    pub queue: Vec<Track>,
    pub queue_index: Option<usize>,
    queue_context: PlayContext,
    playing_track: Option<Track>,
    pending_load: Option<PendingTrackLoad>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub active_load_gen: u64,
    pub is_buffering: bool,
    pub stream_quality: Option<StreamQuality>,
    pub muted: bool,
    pub volume_before_mute: f32,
    pub scrub_secs: Option<f64>,
    pub audio_devices: Vec<String>,
    shuffle_rng: u64,

    // Lyrics & Equalizer quick popover
    pub lyrics_open: bool,
    pub eq_open: bool,
    pub lyrics_state: LyricsState,
    pub lyrics_track_id: Option<u64>,
    lyrics_cache: lru::LruCache<u64, Option<LyricsData>>,
    pub lyrics_edit_open: bool,
    pub lyrics_manual_artist: String,
    pub lyrics_manual_title: String,
    pub lyrics_last_scrolled: Option<usize>,

    // Status notice
    notice: Option<Notice>,
    last_time: f64,

    // Live theme interpolation & native frosted-glass backdrop state
    current_accent: Color32,
    current_tint: Color32,
    last_applied_palette: Palette,
    window_hwnd: Option<isize>,
    backdrop_mode: WindowBackdropMode,
    pub system_transparency_enabled: bool,
    last_winit_blur: bool,
}

#[cfg(target_os = "windows")]
fn extract_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::RawWindowHandle;
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(target_os = "windows"))]
fn extract_hwnd(_window: &Window) -> Option<isize> {
    None
}

impl RustCloudApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        egui_ctx: &egui::Context,
        window: &Window,
        window_hidden: Arc<AtomicBool>,
        wake_tray: Arc<dyn Fn() + Send + Sync>,
        rt: tokio::runtime::Handle,
        cfg_path: PathBuf,
        cache_dir: PathBuf,
        cfg: AppConfig,
    ) -> Self {
        let init_palette = Palette::mono();
        theme::apply_theme(egui_ctx, &init_palette);

        let (event_tx, event_rx) = crossbeam_channel::unbounded();
        let (media_tx, media_rx) = crossbeam_channel::unbounded();
        let (tray_tx, tray_rx) = crossbeam_channel::unbounded();

        let ctx_wake = egui_ctx.clone();
        let hidden_wake = window_hidden.clone();
        let wake_ui: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if !hidden_wake.load(Ordering::Acquire) {
                ctx_wake.request_repaint();
            }
        });

        let client = SoundCloudClient::new(cfg.oauth_token.clone(), cfg.client_id.clone())
            .expect("HTTP client initialization failed");
        rt.block_on(async {
            client
                .set_oauth_session_id(cfg.oauth_session_id.clone())
                .await;
            client.set_oauth_api_host(cfg.oauth_api_host.clone()).await;
            client
                .set_web_discover_token(cfg.web_discover_token.clone())
                .await;
        });

        let eq_params = Arc::new(EqParams::default());
        eq_params.set(cfg.eq_enabled, &cfg.eq_gains, cfg.eq_no_clip);
        let audio = AudioEngine::new(
            rt.clone(),
            cache_dir,
            cfg.volume,
            cfg.playback_speed,
            cfg.output_device.clone(),
            eq_params,
            event_tx.clone(),
            window_hidden.clone(),
            wake_ui.clone(),
        );

        let hwnd = extract_hwnd(window);
        let system_transparency_enabled = is_system_transparency_enabled();
        let backdrop_mode = resolve_effective_backdrop_mode(
            cfg.window_opacity,
            cfg.backdrop_blur,
            system_transparency_enabled,
        );
        if let Some(h) = hwnd {
            if backdrop_mode != WindowBackdropMode::Opaque {
                set_window_backdrop_mode(h, backdrop_mode);
            } else {
                apply_dark_mode_chrome(h);
            }
        }
        let winit_blur = backdrop_mode == WindowBackdropMode::FrostedBlur;
        #[cfg(not(target_os = "windows"))]
        window.set_blur(winit_blur);
        let hwnd_ptr = hwnd.map(|h| h as *mut std::ffi::c_void);
        let media = MediaController::start(hwnd_ptr, media_tx, window_hidden.clone(), wake_ui.clone());
        let tray = TrayController::init(
            hwnd,
            tray_tx,
            window_hidden.clone(),
            wake_tray,
            cfg.language,
        );

        let headless = HeadlessController::spawn(
            rt.clone(),
            client.clone(),
            audio.clone(),
            media.clone(),
            event_tx.clone(),
            window_hidden.clone(),
            wake_ui.clone(),
        );
        audio.attach_headless_tx(headless.tx.clone());
        media.attach_headless_tx(headless.tx.clone());
        if let Some(ref t) = tray {
            t.attach_headless_tx(headless.tx.clone());
        }

        let artwork = ArtworkCache::new(rt.clone(), client.http_client(), window_hidden);
        let audio_devices = list_output_devices();
        let lyrics_open = cfg.lyrics_panel_open;
        let vol = cfg.volume;
        let startup_cache_limit = cfg.audio_cache_limit_mb;
        let audio_startup = audio.clone();
        rt.spawn(async move {
            if startup_cache_limit > 0 {
                let _ = tokio::task::spawn_blocking(move || {
                    audio_startup.enforce_cache_limit(startup_cache_limit);
                })
                .await;
            }
        });

        let mut app = Self {
            rt,
            cfg_path,
            cfg,
            client,
            audio,
            audio_snap: PlaybackSnapshot::default(),
            headless,
            media,
            tray,
            artwork,
            event_tx,
            event_rx,
            media_rx,
            tray_rx,
            wake_ui,
            hide_requested: false,
            explicit_quit: false,
            nav_tab: NavTab::Search,
            user: None,
            auth_verifying: false,
            token_input: String::new(),
            oauth_in_progress: false,
            oauth_pending_url: None,
            oauth_pending_host: None,
            oauth_cancel: None,
            oauth_flow_gen: 0,
            show_cookie_login: false,
            web_discover_input: String::new(),
            web_discover_verifying: false,
            search_mode: SearchMode::Tracks,
            search_query: String::new(),
            search_results: Vec::new(),
            search_has_more: false,
            search_loading: false,
            search_submitted: false,
            search_users_results: Vec::new(),
            search_users_has_more: false,
            search_users_loading: false,
            search_users_submitted: false,
            focus_search_next_frame: true,
            active_profile_id: None,
            active_profile: None,
            profile_history: Vec::new(),
            profile_return_tab: NavTab::Search,
            profile_tab: ProfileTab::Popular,
            profile_loading: false,
            profile_error: None,
            profile_bio_expanded: false,
            profile_follow_busy: false,
            profile_top_tracks: Vec::new(),
            profile_tracks: Vec::new(),
            profile_tracks_next_href: None,
            profile_tracks_loading: false,
            profile_reposts: Vec::new(),
            profile_reposts_next_href: None,
            profile_reposts_loading: false,
            profile_reposts_loaded: false,
            profile_playlists: Vec::new(),
            profile_selected_playlist_id: None,
            profile_playlist_tracks_loading: false,
            profile_likes: Vec::new(),
            profile_likes_next_href: None,
            profile_likes_loading: false,
            profile_likes_loaded: false,
            profile_gen: 0,
            likes: Vec::new(),
            liked_track_ids: HashSet::new(),
            likes_filter: String::new(),
            likes_next_href: None,
            likes_loading: false,
            feed_items: Vec::new(),
            feed_filter: FeedFilter::All,
            feed_next_href: None,
            feed_loading: false,
            feed_loaded_once: false,
            feed_error: None,
            feed_gen: 0,
            for_you_tab: ForYouTab::MoreOfWhatYouLike,
            rec_shelves: Vec::new(),
            cloud_play_history: Vec::new(),
            history_clear_confirm: false,
            history_clearing: false,
            rec_loading: false,
            rec_loaded_once: false,
            rec_error: None,
            rec_selected_playlist_id: None,
            rec_playlist_tracks_loading: false,
            rec_gen: 0,
            playlists: Vec::new(),
            playlists_loading: false,
            selected_playlist_id: None,
            playlist_tracks_loading: false,
            new_playlist_open: false,
            new_playlist_name: String::new(),
            new_playlist_public: false,
            rename_playlist_open: false,
            rename_playlist_name: String::new(),
            delete_playlist_confirm: false,
            playlist_exporting: false,
            playlist_like_busy: HashSet::new(),
            queue_save_open: false,
            queue_save_name: String::new(),
            playlist_picker_track: None,
            playlist_picker_new_name: String::new(),
            playlist_picker_opened_this_frame: false,
            downloading_track_ids: HashSet::new(),
            download_dialog_open: false,
            download_sem: Arc::new(tokio::sync::Semaphore::new(2)),
            cache_stats_cached: (0, 0),
            cache_stats_updated_at: -10.0,
            update_status: UpdateStatus::Idle,
            queue: Vec::new(),
            queue_index: None,
            queue_context: PlayContext::default(),
            playing_track: None,
            pending_load: None,
            shuffle: false,
            repeat: RepeatMode::Off,
            active_load_gen: 0,
            is_buffering: false,
            stream_quality: None,
            muted: vol <= 0.001,
            volume_before_mute: if vol > 0.01 { vol } else { 0.75 },
            scrub_secs: None,
            audio_devices,
            shuffle_rng: 0x9E37_79B9_7F4A_7C15,
            lyrics_open,
            eq_open: false,
            lyrics_state: LyricsState::Idle,
            lyrics_track_id: None,
            lyrics_cache: lru::LruCache::new(NonZeroUsize::new(LYRICS_CACHE_CAPACITY).unwrap()),
            lyrics_edit_open: false,
            lyrics_manual_artist: String::new(),
            lyrics_manual_title: String::new(),
            lyrics_last_scrolled: None,
            notice: None,
            last_time: 0.0,
            current_accent: ACCENT_MONO,
            current_tint: Color32::BLACK,
            last_applied_palette: init_palette,
            window_hwnd: hwnd,
            backdrop_mode,
            system_transparency_enabled,
            last_winit_blur: winit_blur,
        };

        if app.has_any_saved_auth() {
            app.verify_session();
        }
        app
    }

    pub fn lang(&self) -> Language {
        self.cfg.language
    }

    pub fn has_direct_token(&self) -> bool {
        self.cfg.oauth_token.is_some()
    }

    pub fn has_oauth_session(&self) -> bool {
        self.cfg.oauth_session_id.is_some()
    }

    pub fn has_any_saved_auth(&self) -> bool {
        self.has_direct_token() || self.has_oauth_session()
    }

    pub fn has_web_discover_boost(&self) -> bool {
        self.cfg.web_discover_token.is_some()
    }

    pub fn set_language(&mut self, lang: Language) {
        if self.cfg.language == lang {
            return;
        }
        self.cfg.language = lang;
        if let Some(ref tray) = self.tray {
            tray.set_language(lang);
        }
        self.save_config();
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.playing_track.as_ref()
    }

    pub fn loading_track_id(&self) -> Option<u64> {
        self.pending_load.as_ref().map(|p| p.track.id)
    }

    pub fn loading_queue_index(&self) -> Option<usize> {
        self.pending_load
            .as_ref()
            .filter(|p| p.new_queue.is_none())
            .map(|p| p.queue_index)
    }

    pub fn save_config(&self) {
        let _ = self.cfg.save_to(&self.cfg_path);
    }

    fn sync_backdrop_mode(&mut self) {
        self.system_transparency_enabled = is_system_transparency_enabled();
        let next_mode = resolve_effective_backdrop_mode(
            self.cfg.window_opacity,
            self.cfg.backdrop_blur,
            self.system_transparency_enabled,
        );
        if next_mode != self.backdrop_mode {
            self.backdrop_mode = next_mode;
            if let Some(hwnd) = self.window_hwnd {
                set_window_backdrop_mode(hwnd, next_mode);
            }
        }
    }

    pub fn apply_window_opacity(&mut self, opacity: f32, save: bool) {
        let clamped = opacity.clamp(MIN_WINDOW_OPACITY, 1.0);
        self.cfg.window_opacity = clamped;
        self.sync_backdrop_mode();
        if save {
            self.save_config();
        }
    }

    pub fn set_backdrop_blur(&mut self, enabled: bool) {
        self.cfg.backdrop_blur = enabled;
        self.sync_backdrop_mode();
        self.save_config();
    }

    pub fn copy_link(&mut self, ctx: &egui::Context, url: &str) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        ctx.copy_text(trimmed.to_string());
        self.push_info(tr(self.lang(), "Link copied", "Ссылка скопирована"));
    }

    pub fn is_owned_cloud_playlist(&self, pl: &Playlist) -> bool {
        self.user
            .as_ref()
            .is_some_and(|u| pl.creator_id == Some(u.id))
    }

    pub fn is_playlist_saved(&self, playlist_id: u64) -> bool {
        self.playlists.iter().any(|p| p.id == playlist_id)
    }

    pub fn is_playlist_like_busy(&self, playlist_id: u64) -> bool {
        self.playlist_like_busy.contains(&playlist_id)
    }

    pub fn is_track_downloading(&self, track_id: u64) -> bool {
        self.downloading_track_ids.contains(&track_id)
    }

    fn format_api_write_error(&self, err: &str) -> String {
        if crate::api::catalog::is_captcha_blocked_error(err) {
            tr(
                self.lang(),
                "SoundCloud requires CAPTCHA verification in a browser for this action",
                "SoundCloud требует пройти CAPTCHA в браузере для этого действия",
            )
            .to_string()
        } else {
            err.to_string()
        }
    }

    /// Saves or removes another user's SoundCloud playlist/album via native `playlist_likes`
    /// (`PUT/DELETE /users/{id}/playlist_likes/{playlist_id}`), syncing straight to Playlists.
    pub fn toggle_playlist_saved(&mut self, playlist: Playlist) {
        let Some(user_id) = self.user.as_ref().map(|u| u.id) else {
            self.push_error(tr(
                self.lang(),
                "Sign in to save playlists",
                "Войдите, чтобы сохранять плейлисты",
            ));
            return;
        };
        if self.is_owned_cloud_playlist(&playlist) || self.playlist_like_busy.contains(&playlist.id) {
            return;
        }
        let want_liked = !self.is_playlist_saved(playlist.id);
        let playlist_id = playlist.id;
        self.playlist_like_busy.insert(playlist_id);

        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            let err = client
                .set_playlist_liked(user_id, playlist_id, want_liked)
                .await
                .err();
            let _ = tx.send(AppEvent::PlaylistLikeToggled {
                playlist,
                liked: want_liked,
                error: err,
            });
            wake();
        });
    }

    /// Opens the native OS Save As dialog on a detached thread so the user can choose folder,
    /// filename, and format (`Auto / MP3 / M4A / Opus`) without blocking UI or audio.
    pub fn prompt_download_track(&mut self, track: Track) {
        let lang = self.lang();
        if self.downloading_track_ids.contains(&track.id) {
            self.push_info(tr(lang, "Track is already downloading", "Трек уже скачивается"));
            return;
        }
        if self.download_dialog_open {
            return;
        }
        self.download_dialog_open = true;

        let initial_dir = crate::download::resolve_download_dir(&self.cfg);
        let suggested_stem = crate::download::sanitize_track_stem(&track.artist, &track.title);
        let default_format = self.cfg.download_format;
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();

        let spawned = std::thread::Builder::new()
            .name("save-track-dialog".into())
            .spawn(move || {
                let selection = crate::platform::pick_save_track_path(
                    &initial_dir,
                    &suggested_stem,
                    default_format,
                    lang,
                );
                let _ = tx.send(AppEvent::TrackSavePathPicked { track, selection });
                wake();
            });
        if spawned.is_err() {
            self.download_dialog_open = false;
            self.push_error(tr(
                lang,
                "Failed to open save dialog",
                "Не удалось открыть окно сохранения",
            ));
        }
    }

    fn start_track_download(
        &mut self,
        track: Track,
        target_path: PathBuf,
        format_pref: DownloadFormatPreference,
    ) {
        if let Some(parent) = target_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            self.cfg.download_dir = Some(parent.to_string_lossy().into_owned());
        }
        self.cfg.download_format = format_pref;
        self.save_config();

        let track_id = track.id;
        let title = track.title.clone();
        self.downloading_track_ids.insert(track_id);

        let notice = match self.lang() {
            Language::En => format!("Downloading: {title}..."),
            Language::Ru => format!("Скачивание: {title}..."),
        };
        self.push_info(notice);

        let client = self.client.clone();
        let cache = self.audio.cache.clone();
        let prefer_hq = self.cfg.prefer_hq;
        let sem = self.download_sem.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();

        self.rt.spawn(async move {
            let result = match sem.acquire_owned().await {
                Ok(_permit) => {
                    crate::download::download_track_with_metadata(
                        client,
                        cache,
                        track,
                        prefer_hq,
                        format_pref,
                        target_path,
                    )
                    .await
                }
                Err(_) => Err("Download queue closed".to_string()),
            };
            let _ = tx.send(AppEvent::TrackDownloadFinished {
                track_id,
                title,
                result,
            });
            wake();
        });
    }

    pub fn open_download_folder(&mut self) {
        let dir = crate::download::resolve_download_dir(&self.cfg);
        if let Err(err) = crate::download::open_folder_in_file_manager(&dir) {
            self.push_error(err);
        }
    }

    pub fn cached_disk_usage(&mut self) -> (u64, usize) {
        if self.last_time - self.cache_stats_updated_at > 1.5 {
            self.cache_stats_cached = self.audio.cache_stats();
            self.cache_stats_updated_at = self.last_time;
        }
        self.cache_stats_cached
    }

    pub fn clear_audio_cache(&mut self) {
        match self.audio.clear_cache() {
            Ok(n) => {
                self.cache_stats_cached = self.audio.cache_stats();
                self.cache_stats_updated_at = self.last_time;
                let lang = self.lang();
                let msg = match lang {
                    Language::En => format!("Cleared {}", count_files(lang, n)),
                    Language::Ru => format!("Очищено: {}", count_files(lang, n)),
                };
                self.push_info(msg);
            }
            Err(e) => self.push_error(e),
        }
    }

    pub fn set_audio_cache_limit_mb(&mut self, limit_mb: u64) {
        self.cfg.audio_cache_limit_mb = limit_mb;
        self.sync_headless();
        self.save_config();
        let lang = self.lang();
        if limit_mb > 0 {
            let removed = self.audio.enforce_cache_limit(limit_mb);
            self.cache_stats_cached = self.audio.cache_stats();
            self.cache_stats_updated_at = self.last_time;
            let limit_lbl = format_limit_label(lang, limit_mb);
            if removed > 0 {
                let msg = match lang {
                    Language::En => format!(
                        "Cache limit set to {limit_lbl} · trimmed {} old",
                        count_files(lang, removed)
                    ),
                    Language::Ru => format!(
                        "Лимит кэша: {limit_lbl} · удалено {}",
                        count_files(lang, removed)
                    ),
                };
                self.push_info(msg);
            } else {
                let msg = match lang {
                    Language::En => format!("Cache limit set to {limit_lbl}"),
                    Language::Ru => format!("Лимит кэша: {limit_lbl}"),
                };
                self.push_info(msg);
            }
        } else {
            self.push_info(tr(
                lang,
                "Automatic cache cleanup disabled",
                "Автоочистка кэша отключена",
            ));
        }
    }

    pub fn push_info(&mut self, msg: impl Into<String>) {
        self.notice = Some(Notice {
            text: msg.into(),
            kind: NoticeKind::Info,
            created_at: self.last_time,
        });
    }

    pub fn push_error(&mut self, msg: impl Into<String>) {
        self.notice = Some(Notice {
            text: msg.into(),
            kind: NoticeKind::Error,
            created_at: self.last_time,
        });
    }

    pub fn sync_headless(&self) {
        self.headless.sync_from_ui(
            &self.queue,
            self.queue_index,
            &self.queue_context,
            self.shuffle,
            self.repeat,
            self.cfg.prefer_hq,
            self.cfg.audio_cache_limit_mb,
            self.active_load_gen,
            self.is_buffering,
        );
    }

    pub fn verify_session(&mut self) {
        if !self.has_any_saved_auth() {
            return;
        }
        self.auth_verifying = true;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.verify_token_and_fetch_me().await {
                Ok(user) => {
                    let cid = client.current_client_id().await;
                    let _ = tx.send(AppEvent::AuthVerified {
                        user,
                        client_id: cid,
                        token: None,
                    });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::AuthFailed {
                        error,
                        from_saved_session: true,
                    });
                }
            }
            wake();
        });
    }

    pub fn start_browser_oauth_login(&mut self) {
        self.cancel_browser_oauth_login();
        self.oauth_flow_gen = self.oauth_flow_gen.wrapping_add(1);
        let flow_gen = self.oauth_flow_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.oauth_cancel = Some(cancel.clone());
        self.oauth_in_progress = true;
        self.oauth_pending_url = None;
        self.oauth_pending_host = None;

        let http = self.client.http_client();
        let custom_host = self.cfg.custom_oauth_api_host.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            crate::api::oauth_login::run_browser_oauth_flow(
                http,
                custom_host,
                cancel,
                flow_gen,
                tx,
                wake,
            )
            .await;
        });
        self.push_info(tr(
            self.lang(),
            "Opening SoundCloud sign-in in your browser...",
            "Открываем вход SoundCloud в браузере...",
        ));
    }

    pub fn cancel_browser_oauth_login(&mut self) {
        if let Some(flag) = self.oauth_cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.oauth_in_progress = false;
        self.oauth_pending_url = None;
        self.oauth_pending_host = None;
    }

    pub fn submit_web_discover_boost(&mut self) {
        let lang = self.lang();
        let Some(tok) = extract_smart_token(&self.web_discover_input) else {
            self.push_error(tr(
                lang,
                "Could not extract a valid oauth_token",
                "Не удалось извлечь корректный oauth_token",
            ));
            return;
        };
        self.web_discover_input.clear();
        self.web_discover_verifying = true;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.verify_web_discover_token(&tok).await {
                Ok(clean) => {
                    let _ = tx.send(AppEvent::WebDiscoverBoostVerified { token: clean });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::WebDiscoverBoostFailed { error });
                }
            }
            wake();
        });
        self.push_info(tr(
            lang,
            "Verifying Web Discover token...",
            "Проверка токена Web Discover...",
        ));
    }

    pub fn clear_web_discover_boost(&mut self) {
        self.web_discover_verifying = false;
        self.cfg.web_discover_token = None;
        self.save_config();
        let client = self.client.clone();
        self.rt.spawn(async move {
            client.set_web_discover_token(None).await;
        });
        self.push_info(tr(
            self.lang(),
            "Web Discover Boost removed",
            "Токен Web Discover Boost удалён",
        ));
        if self.nav_tab == NavTab::ForYou {
            self.load_recommendations();
        }
    }

    pub fn check_for_updates(&mut self) {
        if matches!(self.update_status, UpdateStatus::Checking) {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        let http = self.client.http_client();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            let status = check_github_updates(&http).await;
            let _ = tx.send(AppEvent::UpdateCheckCompleted(status));
            wake();
        });
    }

    pub fn submit_manual_token(&mut self) {
        let lang = self.lang();
        let Some(tok) = extract_smart_token(&self.token_input) else {
            self.push_error(tr(
                lang,
                "Could not extract a valid oauth_token",
                "Не удалось извлечь корректный oauth_token",
            ));
            return;
        };
        self.token_input.clear();
        self.apply_direct_token(tok);
        self.push_info(tr(lang, "Verifying token...", "Проверка токена..."));
    }

    fn apply_direct_token(&mut self, token: String) {
        self.auth_verifying = true;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.verify_candidate_token(&token).await {
                Ok(user) => {
                    let cid = client.current_client_id().await;
                    let _ = tx.send(AppEvent::AuthVerified {
                        user,
                        client_id: cid,
                        token: Some(token),
                    });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::AuthFailed {
                        error,
                        from_saved_session: false,
                    });
                }
            }
            wake();
        });
    }

    pub fn sign_out(&mut self) {
        self.cancel_browser_oauth_login();
        self.auth_verifying = false;
        self.web_discover_verifying = false;
        let old_session_id = self.cfg.oauth_session_id.take();
        let old_api_host = self.cfg.oauth_api_host.take();
        self.cfg.oauth_token = None;
        self.cfg.web_discover_token = None;
        self.save_config();

        self.user = None;
        self.likes.clear();
        self.liked_track_ids.clear();
        self.liked_track_ids.shrink_to_fit();
        self.likes_next_href = None;
        self.history_clear_confirm = false;
        self.history_clearing = false;
        self.clear_feed_state();
        self.clear_recommendations_state();
        self.playlists.clear();
        self.close_playlist_detail();

        let client = self.client.clone();
        let http = client.http_client();
        self.rt.spawn(async move {
            if let Some(sid) = old_session_id {
                SoundCloudClient::logout_remote_session(http, sid, old_api_host).await;
            }
            client.set_oauth_token(None).await;
            client.set_oauth_session_id(None).await;
            client.set_oauth_api_host(None).await;
            client.set_web_discover_token(None).await;
            client.set_user_id(None).await;
            client.set_analytics_id(None).await;
        });
        self.push_info(tr(self.lang(), "Signed out", "Вы вышли из аккаунта"));
    }

    pub fn trigger_search(&mut self, append: bool) {
        let q = self.search_query.trim().to_string();
        if q.is_empty() {
            return;
        }
        let offset = if append { self.search_results.len() } else { 0 };
        self.search_loading = true;
        self.search_submitted = true;

        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.search_tracks(&q, SEARCH_PAGE_SIZE, offset).await {
                Ok((tracks, has_more)) => {
                    let _ = tx.send(AppEvent::SearchResults {
                        tracks,
                        has_more,
                        append,
                    });
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::SearchFailed(err));
                }
            }
            wake();
        });
    }

    pub fn trigger_search_users(&mut self, append: bool) {
        let q = self.search_query.trim().to_string();
        if q.is_empty() {
            return;
        }
        let offset = if append {
            self.search_users_results.len()
        } else {
            0
        };
        self.search_users_loading = true;
        self.search_users_submitted = true;

        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.search_users(&q, 20, offset).await {
                Ok((users, has_more)) => {
                    let _ = tx.send(AppEvent::SearchUsersResults {
                        users,
                        has_more,
                        append,
                    });
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::SearchUsersFailed(err));
                }
            }
            wake();
        });
    }

    pub fn open_artist(&mut self, user_id: u64) {
        if self.nav_tab == NavTab::Profile {
            if self.active_profile_id == Some(user_id) {
                self.profile_selected_playlist_id = None;
                return;
            }
            if let Some(prev) = self.active_profile_id {
                self.profile_history.push(prev);
            }
        } else {
            self.profile_return_tab = self.nav_tab;
            self.profile_history.clear();
        }
        self.nav_tab = NavTab::Profile;
        self.refresh_artist_profile(user_id);
    }

    pub fn refresh_artist_profile(&mut self, user_id: u64) {
        self.profile_gen = self.profile_gen.wrapping_add(1);
        let gen = self.profile_gen;
        self.active_profile_id = Some(user_id);
        self.active_profile = None;
        self.profile_tab = ProfileTab::Popular;
        self.profile_loading = true;
        self.profile_error = None;
        self.profile_bio_expanded = false;
        self.profile_follow_busy = false;
        self.profile_top_tracks.clear();
        self.profile_tracks.clear();
        self.profile_tracks_next_href = None;
        self.profile_tracks_loading = true;
        self.profile_reposts.clear();
        self.profile_reposts_next_href = None;
        self.profile_reposts_loading = false;
        self.profile_reposts_loaded = false;
        self.profile_playlists.clear();
        self.profile_selected_playlist_id = None;
        self.profile_playlist_tracks_loading = false;
        self.profile_likes.clear();
        self.profile_likes_next_href = None;
        self.profile_likes_loading = false;
        self.profile_likes_loaded = false;

        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            let (prof_res, top_res, tracks_res, pls_res) = tokio::join!(
                client.fetch_user_profile(user_id),
                client.fetch_user_top_tracks(user_id),
                client.fetch_user_tracks(user_id, None),
                client.fetch_user_playlists(user_id),
            );
            match prof_res {
                Ok(profile) => {
                    let _ = tx.send(AppEvent::ProfileLoaded { gen, profile });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::ProfileFailed { gen, error });
                }
            }
            if let Ok(tracks) = top_res {
                let _ = tx.send(AppEvent::ProfileTopTracksLoaded { gen, tracks });
            }
            match tracks_res {
                Ok((tracks, next_href)) => {
                    let _ = tx.send(AppEvent::ProfileTracksLoaded {
                        gen,
                        tracks,
                        next_href,
                        append: false,
                    });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::ProfileTracksFailed { gen, error });
                }
            }
            if let Ok(playlists) = pls_res {
                let _ = tx.send(AppEvent::ProfilePlaylistsLoaded { gen, playlists });
            }
            wake();
        });
    }

    pub fn navigate_profile_back(&mut self) {
        if self.profile_selected_playlist_id.is_some() {
            self.profile_selected_playlist_id = None;
            return;
        }
        if let Some(prev_id) = self.profile_history.pop() {
            self.refresh_artist_profile(prev_id);
        } else {
            self.nav_tab = self.profile_return_tab;
        }
    }

    pub fn load_profile_tracks(&mut self, append: bool) {
        let Some(uid) = self.active_profile_id else {
            return;
        };
        if self.profile_tracks_loading {
            return;
        }
        let next = if append {
            match self.profile_tracks_next_href.clone() {
                Some(h) if !h.is_empty() => Some(h),
                _ => return,
            }
        } else {
            None
        };
        let gen = self.profile_gen;
        self.profile_tracks_loading = true;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.fetch_user_tracks(uid, next.as_deref()).await {
                Ok((tracks, next_href)) => {
                    let _ = tx.send(AppEvent::ProfileTracksLoaded {
                        gen,
                        tracks,
                        next_href,
                        append,
                    });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::ProfileTracksFailed { gen, error });
                }
            }
            wake();
        });
    }

    pub fn load_profile_reposts(&mut self, append: bool) {
        let Some(uid) = self.active_profile_id else {
            return;
        };
        if self.profile_reposts_loading {
            return;
        }
        let next = if append {
            match self.profile_reposts_next_href.clone() {
                Some(h) if !h.is_empty() => Some(h),
                _ => return,
            }
        } else {
            None
        };
        let gen = self.profile_gen;
        self.profile_reposts_loading = true;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.fetch_user_reposts(uid, next.as_deref()).await {
                Ok((tracks, next_href)) => {
                    let _ = tx.send(AppEvent::ProfileRepostsLoaded {
                        gen,
                        tracks,
                        next_href,
                        append,
                    });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::ProfileRepostsFailed { gen, error });
                }
            }
            wake();
        });
    }

    pub fn load_profile_likes(&mut self, append: bool) {
        let Some(uid) = self.active_profile_id else {
            return;
        };
        if self.profile_likes_loading {
            return;
        }
        let next = if append {
            match self.profile_likes_next_href.clone() {
                Some(h) if !h.is_empty() => Some(h),
                _ => return,
            }
        } else {
            None
        };
        let gen = self.profile_gen;
        self.profile_likes_loading = true;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.fetch_user_likes(uid, next.as_deref()).await {
                Ok((tracks, next_href)) => {
                    let _ = tx.send(AppEvent::ProfileLikesLoaded {
                        gen,
                        tracks,
                        next_href,
                        append,
                    });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::ProfileLikesFailed { gen, error });
                }
            }
            wake();
        });
    }

    pub fn open_profile_playlist(&mut self, playlist_id: u64) {
        self.profile_selected_playlist_id = Some(playlist_id);
        let already_loaded = self
            .profile_playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .is_some_and(|p| !p.tracks.is_empty() && p.tracks.len() >= p.track_count);
        if already_loaded {
            return;
        }
        let gen = self.profile_gen;
        self.profile_playlist_tracks_loading = true;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.fetch_playlist_tracks(playlist_id).await {
                Ok(tracks) => {
                    let _ = tx.send(AppEvent::ProfilePlaylistTracksLoaded {
                        gen,
                        playlist_id,
                        tracks,
                    });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::ProfilePlaylistTracksFailed { gen, error });
                }
            }
            wake();
        });
    }

    pub fn toggle_follow_artist(&mut self, target_user_id: u64, follow: bool) {
        let Some(my_id) = self.user.as_ref().map(|u| u.id) else {
            self.push_error(tr(
                self.lang(),
                "Sign in to follow artists",
                "Войдите, чтобы подписываться на артистов",
            ));
            return;
        };
        if self.profile_follow_busy {
            return;
        }
        self.profile_follow_busy = true;
        if let Some(ref mut prof) = self.active_profile {
            if prof.id == target_user_id {
                prof.is_following = follow;
                if follow {
                    prof.followers_count = prof.followers_count.saturating_add(1);
                } else {
                    prof.followers_count = prof.followers_count.saturating_sub(1);
                }
            }
        }
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            let error = client
                .set_user_followed(my_id, target_user_id, follow)
                .await
                .err();
            let _ = tx.send(AppEvent::FollowToggleResult {
                user_id: target_user_id,
                is_following: follow,
                error,
            });
            wake();
        });
    }

    pub fn clear_feed_state(&mut self) {
        self.feed_gen = self.feed_gen.wrapping_add(1);
        self.feed_items.clear();
        self.feed_items.shrink_to_fit();
        self.feed_next_href = None;
        self.feed_loading = false;
        self.feed_loaded_once = false;
        self.feed_error = None;
    }

    pub fn clear_recommendations_state(&mut self) {
        self.rec_gen = self.rec_gen.wrapping_add(1);
        self.rec_shelves.clear();
        self.rec_shelves.shrink_to_fit();
        self.cloud_play_history.clear();
        self.cloud_play_history.shrink_to_fit();
        self.history_clear_confirm = false;
        self.history_clearing = false;
        self.rec_loading = false;
        self.rec_loaded_once = false;
        self.rec_error = None;
        self.rec_selected_playlist_id = None;
        self.rec_playlist_tracks_loading = false;
    }

    pub fn find_recommended_playlist(&self, playlist_id: u64) -> Option<&RecommendedPlaylist> {
        self.rec_shelves.iter().find_map(|shelf| {
            shelf.items.iter().find_map(|item| match item {
                HomeItem::Playlist(rp) if rp.playlist.id == playlist_id => Some(rp),
                _ => None,
            })
        })
    }

    pub fn close_recommended_playlist(&mut self) {
        self.rec_selected_playlist_id = None;
        self.rec_playlist_tracks_loading = false;
    }

    fn record_cloud_history_optimistic(&mut self, track: Track) {
        if self.user.is_some() && track.id > 0 {
            self.cloud_play_history.retain(|t| t.id != track.id);
            self.cloud_play_history.insert(0, track);
            self.cloud_play_history.truncate(MAX_CLOUD_HISTORY);
        }
    }

    pub fn clear_cloud_play_history(&mut self) {
        if self.history_clearing || !self.has_direct_token() {
            return;
        }
        self.history_clear_confirm = false;
        self.history_clearing = true;
        self.push_info(tr(
            self.lang(),
            "Clearing SoundCloud history...",
            "Очистка истории SoundCloud...",
        ));

        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.clear_play_history().await {
                Ok(()) => {
                    let _ = tx.send(AppEvent::PlayHistoryCleared);
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::PlayHistoryClearFailed(err));
                }
            }
            wake();
        });
    }

    /// Loads native SoundCloud Home shelves and cloud play history strictly on demand.
    /// Supports both durable OAuth 2.1 gateway sessions and direct `oauth_token`.
    pub fn load_recommendations(&mut self) {
        if self.rec_loading {
            return;
        }
        if self.user.is_none() && !self.has_any_saved_auth() {
            self.clear_recommendations_state();
            return;
        }
        self.rec_gen = self.rec_gen.wrapping_add(1);
        let gen = self.rec_gen;
        self.rec_loading = true;
        self.rec_error = None;

        let lang = self.lang();
        let username = self.user.as_ref().map(|u| u.username.clone());
        let liked_seeds: Vec<Track> = self.likes.iter().take(48).cloned().collect();
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client
                .fetch_recommendations(lang, username.as_deref(), &liked_seeds)
                .await
            {
                Ok(data) => {
                    let _ = tx.send(AppEvent::RecommendationsLoaded { gen, data });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::RecommendationsFailed { gen, error });
                }
            }
            wake();
        });
    }

    pub fn open_recommended_playlist(&mut self, playlist_id: u64, auto_play: bool) {
        let Some(rec) = self.find_recommended_playlist(playlist_id).cloned() else {
            return;
        };
        if !auto_play {
            self.rec_selected_playlist_id = Some(playlist_id);
        }

        let fully_loaded = !rec.playlist.tracks.is_empty()
            && rec.playlist.tracks.len() >= rec.playlist.track_count;
        if fully_loaded {
            if auto_play {
                let ctx = PlayContext::recommended_playlist(playlist_id, &rec.source);
                self.play_from_list_with_context(rec.playlist.tracks, 0, ctx);
            }
            return;
        }

        let gen = self.rec_gen;
        self.rec_playlist_tracks_loading = true;
        let source = rec.source;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client
                .fetch_recommended_playlist_tracks(playlist_id, &source)
                .await
            {
                Ok(tracks) => {
                    let _ = tx.send(AppEvent::RecommendedPlaylistTracksLoaded {
                        gen,
                        playlist_id,
                        tracks,
                        auto_play,
                    });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::RecommendedPlaylistTracksFailed { gen, error });
                }
            }
            wake();
        });
    }

    pub fn load_following_feed(&mut self, append: bool) {
        if self.user.is_none() || self.feed_loading {
            return;
        }
        if append && self.feed_items.len() >= MAX_FEED_ITEMS {
            self.feed_next_href = None;
            return;
        }
        let next_href = if append {
            match self.feed_next_href.clone() {
                Some(h) if !h.is_empty() => Some(h),
                _ => return,
            }
        } else {
            None
        };
        self.feed_gen = self.feed_gen.wrapping_add(1);
        let gen = self.feed_gen;
        self.feed_loading = true;
        self.feed_error = None;

        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.fetch_following_feed(next_href.as_deref()).await {
                Ok(page) => {
                    let _ = tx.send(AppEvent::FeedLoaded { gen, append, page });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::FeedFailed { gen, error });
                }
            }
            wake();
        });
    }

    pub fn load_liked_track_ids(&mut self) {
        if self.user.is_none() {
            return;
        }
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            if let Ok(ids) = client.fetch_liked_track_ids().await {
                let _ = tx.send(AppEvent::LikedTrackIdsLoaded(ids));
                wake();
            }
        });
    }

    pub fn load_likes(&mut self, append: bool) {
        let Some(uid) = self.user.as_ref().map(|u| u.id) else {
            return;
        };
        if !append {
            self.load_liked_track_ids();
        }
        let next = if append {
            self.likes_next_href.clone()
        } else {
            None
        };
        self.likes_loading = true;

        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.fetch_likes(uid, next.as_deref()).await {
                Ok((tracks, next_href)) => {
                    let _ = tx.send(AppEvent::LikesLoaded {
                        tracks,
                        next_href,
                        append,
                    });
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::LikesFailed(err));
                }
            }
            wake();
        });
    }

    pub fn load_playlists(&mut self) {
        let Some(uid) = self.user.as_ref().map(|u| u.id) else {
            return;
        };
        self.playlists_loading = true;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.fetch_playlists(uid).await {
                Ok(pls) => {
                    let _ = tx.send(AppEvent::PlaylistsLoaded(pls));
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::PlaylistsFailed(err));
                }
            }
            wake();
        });
    }

    pub fn find_playlist(&self, playlist_id: u64) -> Option<&Playlist> {
        self.playlists.iter().find(|p| p.id == playlist_id)
    }

    pub fn close_playlist_detail(&mut self) {
        self.selected_playlist_id = None;
        self.rename_playlist_open = false;
        self.rename_playlist_name.clear();
        self.delete_playlist_confirm = false;
    }

    pub fn create_cloud_playlist(&mut self, title: &str, is_public: bool, tracks: Vec<Track>) {
        if self.playlist_exporting {
            return;
        }
        if self.user.is_none() {
            self.push_error(tr(
                self.lang(),
                "Sign in to create SoundCloud playlists",
                "Войдите, чтобы создавать плейлисты SoundCloud",
            ));
            return;
        }
        let clean_title = title.trim().to_string();
        if clean_title.is_empty() {
            return;
        }
        let sharing = if is_public { "public" } else { "private" };
        let track_ids: Vec<u64> = tracks.iter().map(|t| t.id).collect();
        self.playlist_exporting = true;
        let msg = match self.lang() {
            Language::En => format!("Creating playlist {clean_title}..."),
            Language::Ru => format!("Создание плейлиста «{clean_title}»..."),
        };
        self.push_info(msg);

        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client
                .create_soundcloud_playlist(&clean_title, sharing, &track_ids)
                .await
            {
                Ok(mut created) => {
                    if created.tracks.is_empty() && !tracks.is_empty() {
                        created.tracks = tracks;
                        created.sync_derived_fields();
                    }
                    let _ = tx.send(AppEvent::CloudPlaylistCreated(created));
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::CloudPlaylistCreateFailed(err));
                }
            }
            wake();
        });
    }

    pub fn rename_playlist(&mut self, playlist_id: u64, new_title: &str) {
        let clean = new_title.trim();
        if clean.is_empty() {
            return;
        }
        if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
            let prev_title = pl.title.clone();
            pl.title = clean.to_string();
            let title_owned = clean.to_string();
            let client = self.client.clone();
            let tx = self.event_tx.clone();
            let wake = self.wake_ui.clone();
            self.rt.spawn(async move {
                match client
                    .rename_soundcloud_playlist(playlist_id, &title_owned)
                    .await
                {
                    Ok(()) => {
                        let _ = tx.send(AppEvent::CloudPlaylistRenamed {
                            playlist_id,
                            title: title_owned,
                        });
                    }
                    Err(error) => {
                        let _ = tx.send(AppEvent::CloudPlaylistRenameFailed {
                            playlist_id,
                            revert_title: prev_title,
                            error,
                        });
                    }
                }
                wake();
            });
        }
    }

    pub fn delete_playlist(&mut self, playlist_id: u64) {
        if self.playlists.iter().any(|p| p.id == playlist_id) {
            self.push_info(tr(
                self.lang(),
                "Deleting playlist...",
                "Удаление плейлиста...",
            ));
            let client = self.client.clone();
            let tx = self.event_tx.clone();
            let wake = self.wake_ui.clone();
            self.rt.spawn(async move {
                match client.delete_soundcloud_playlist(playlist_id).await {
                    Ok(()) => {
                        let _ = tx.send(AppEvent::CloudPlaylistDeleted(playlist_id));
                    }
                    Err(err) => {
                        let _ = tx.send(AppEvent::CloudPlaylistDeleteFailed(err));
                    }
                }
                wake();
            });
        }
    }

    pub fn move_playlist_track(&mut self, playlist_id: u64, idx: usize, delta: isize) {
        if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
            if pl.tracks.len() < pl.track_count {
                self.push_error(tr(
                    self.lang(),
                    "Wait for full playlist tracks to finish loading first",
                    "Дождитесь полной загрузки треков плейлиста",
                ));
                return;
            }
            let prev = pl.tracks.clone();
            if pl.move_track(idx, delta) {
                let new_ids: Vec<u64> = pl.tracks.iter().map(|t| t.id).collect();
                let new_tracks = pl.tracks.clone();
                self.sync_cloud_playlist_tracks(playlist_id, new_ids, new_tracks, prev);
            }
        }
    }

    pub fn remove_track_from_playlist(&mut self, playlist_id: u64, idx: usize) {
        if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
            if pl.tracks.len() < pl.track_count {
                self.push_error(tr(
                    self.lang(),
                    "Wait for full playlist tracks to finish loading first",
                    "Дождитесь полной загрузки треков плейлиста",
                ));
                return;
            }
            if idx < pl.tracks.len() {
                let prev = pl.tracks.clone();
                pl.tracks.remove(idx);
                pl.sync_derived_fields();
                let new_ids: Vec<u64> = pl.tracks.iter().map(|t| t.id).collect();
                let new_tracks = pl.tracks.clone();
                self.sync_cloud_playlist_tracks(playlist_id, new_ids, new_tracks, prev);
            }
        }
    }

    pub fn open_playlist_picker(&mut self, track: Track) {
        self.playlist_picker_track = Some(track);
        self.playlist_picker_new_name.clear();
        self.playlist_picker_opened_this_frame = true;
        if self.user.is_some() && self.playlists.is_empty() && !self.playlists_loading {
            self.load_playlists();
        }
    }

    pub fn toggle_track_in_any_playlist(&mut self, playlist_id: u64, track: Track) {
        if let Some(pl) = self.playlists.iter().find(|p| p.id == playlist_id).cloned() {
            let title = pl.title.clone();
            let cached_tracks = pl.tracks;
            let expected_count = pl.track_count;
            let msg = match self.lang() {
                Language::En => format!("Syncing {title}..."),
                Language::Ru => format!("Синхронизация «{title}»..."),
            };
            self.push_info(msg);
            let client = self.client.clone();
            let tx = self.event_tx.clone();
            let wake = self.wake_ui.clone();
            self.rt.spawn(async move {
                match client
                    .toggle_track_in_cloud_playlist(playlist_id, cached_tracks, expected_count, track)
                    .await
                {
                    Ok((tracks, added)) => {
                        let _ = tx.send(AppEvent::CloudPlaylistTrackToggled {
                            playlist_id,
                            playlist_title: title,
                            tracks,
                            added,
                        });
                    }
                    Err(error) => {
                        let _ = tx.send(AppEvent::CloudPlaylistUpdateFailed {
                            playlist_id,
                            revert_tracks: None,
                            error,
                        });
                    }
                }
                wake();
            });
        }
    }

    fn sync_cloud_playlist_tracks(
        &self,
        playlist_id: u64,
        track_ids: Vec<u64>,
        tracks: Vec<Track>,
        revert_tracks: Vec<Track>,
    ) {
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client
                .update_soundcloud_playlist_tracks(playlist_id, &track_ids)
                .await
            {
                Ok(()) => {
                    let _ = tx.send(AppEvent::CloudPlaylistTracksUpdated {
                        playlist_id,
                        tracks,
                    });
                }
                Err(error) => {
                    let _ = tx.send(AppEvent::CloudPlaylistUpdateFailed {
                        playlist_id,
                        revert_tracks: Some(revert_tracks),
                        error,
                    });
                }
            }
            wake();
        });
    }

    pub fn open_playlist(&mut self, playlist_id: u64) {
        self.selected_playlist_id = Some(playlist_id);
        self.rename_playlist_open = false;
        self.delete_playlist_confirm = false;
        let already_loaded = self
            .playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .is_some_and(|p| !p.tracks.is_empty() && p.tracks.len() >= p.track_count);
        if already_loaded {
            return;
        }
        self.playlist_tracks_loading = true;
        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            match client.fetch_playlist_tracks(playlist_id).await {
                Ok(tracks) => {
                    let _ = tx.send(AppEvent::PlaylistTracksLoaded {
                        playlist_id,
                        tracks,
                    });
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::PlaylistTracksFailed(err));
                }
            }
            wake();
        });
    }

    pub fn toggle_like(&mut self, track_id: u64, liked: bool) {
        let Some(uid) = self.user.as_ref().map(|u| u.id) else {
            return;
        };
        self.apply_liked_flag(track_id, liked);

        let client = self.client.clone();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        self.rt.spawn(async move {
            if let Err(err) = client.set_track_liked(uid, track_id, liked).await {
                let _ = tx.send(AppEvent::LikeToggleFailed {
                    track_id,
                    revert_to: !liked,
                    error: err,
                });
                wake();
            }
        });
    }

    fn apply_liked_flag(&mut self, track_id: u64, liked: bool) {
        if liked {
            self.liked_track_ids.insert(track_id);
        } else {
            self.liked_track_ids.remove(&track_id);
        }
        for t in &mut self.search_results {
            if t.id == track_id {
                t.liked = liked;
            }
        }
        for item in &mut self.feed_items {
            if item.track.id == track_id {
                item.track.liked = liked;
            }
        }
        for t in &mut self.queue {
            if t.id == track_id {
                t.liked = liked;
            }
        }
        if let Some(ref mut t) = self.playing_track {
            if t.id == track_id {
                t.liked = liked;
            }
        }
        if let Some(ref mut p) = self.pending_load {
            if p.track.id == track_id {
                p.track.liked = liked;
            }
            if let Some(ref mut q) = p.new_queue {
                for t in q {
                    if t.id == track_id {
                        t.liked = liked;
                    }
                }
            }
        }
        for pl in &mut self.playlists {
            for t in &mut pl.tracks {
                if t.id == track_id {
                    t.liked = liked;
                }
            }
        }
        for t in self
            .profile_top_tracks
            .iter_mut()
            .chain(self.profile_tracks.iter_mut())
            .chain(self.profile_reposts.iter_mut())
            .chain(self.profile_likes.iter_mut())
        {
            if t.id == track_id {
                t.liked = liked;
            }
        }
        for pl in &mut self.profile_playlists {
            for t in &mut pl.tracks {
                if t.id == track_id {
                    t.liked = liked;
                }
            }
        }
        for t in &mut self.cloud_play_history {
            if t.id == track_id {
                t.liked = liked;
            }
        }
        for shelf in &mut self.rec_shelves {
            for item in &mut shelf.items {
                match item {
                    HomeItem::Track(t) => {
                        if t.id == track_id {
                            t.liked = liked;
                        }
                    }
                    HomeItem::Playlist(rp) => {
                        for t in &mut rp.playlist.tracks {
                            if t.id == track_id {
                                t.liked = liked;
                            }
                        }
                    }
                    HomeItem::Artist(_) => {}
                }
            }
        }
        if liked {
            if !self.likes.iter().any(|t| t.id == track_id) {
                let found_in_shelves = self.rec_shelves.iter().find_map(|shelf| {
                    shelf.items.iter().find_map(|item| match item {
                        HomeItem::Track(t) if t.id == track_id => Some(t.clone()),
                        HomeItem::Playlist(rp) => {
                            rp.playlist.tracks.iter().find(|t| t.id == track_id).cloned()
                        }
                        _ => None,
                    })
                });
                if let Some(mut tr) = self
                    .queue
                    .iter()
                    .chain(self.search_results.iter())
                    .chain(self.feed_items.iter().map(|it| &it.track))
                    .chain(self.cloud_play_history.iter())
                    .chain(self.playlists.iter().flat_map(|p| p.tracks.iter()))
                    .chain(self.profile_top_tracks.iter())
                    .chain(self.profile_tracks.iter())
                    .chain(self.profile_reposts.iter())
                    .chain(self.profile_likes.iter())
                    .chain(self.profile_playlists.iter().flat_map(|p| p.tracks.iter()))
                    .find(|t| t.id == track_id)
                    .cloned()
                    .or(found_in_shelves)
                {
                    tr.liked = true;
                    self.likes.insert(0, tr);
                }
            }
        } else {
            self.likes.retain(|t| t.id != track_id);
        }
    }

    pub fn play_from_list_with_context(
        &mut self,
        tracks: Vec<Track>,
        index: usize,
        context: PlayContext,
    ) {
        if tracks.is_empty() {
            return;
        }
        let idx = index.min(tracks.len() - 1);
        let track = tracks[idx].clone();
        self.start_track_load(track, idx, Some(tracks), Some(context), PlayTrigger::Manual);
    }

    pub fn enqueue_track(&mut self, track: Track) {
        let title = track.title.clone();
        self.queue.push(track);
        self.sync_headless();
        let msg = match self.lang() {
            Language::En => format!("Queued: {title}"),
            Language::Ru => format!("В очереди: {title}"),
        };
        self.push_info(msg);
    }

    pub fn clear_queue(&mut self) {
        self.audio.stop();
        self.queue.clear();
        self.queue_index = None;
        self.playing_track = None;
        self.pending_load = None;
        self.is_buffering = false;
        self.stream_quality = None;
        self.lyrics_state = LyricsState::Idle;
        self.lyrics_track_id = None;
        self.media.set_playback(false, 0.0);
        if let Some(ref tray) = self.tray {
            tray.update_now_playing(None, false);
        }
        self.sync_headless();
    }

    pub fn remove_queue_index(&mut self, idx: usize) {
        if idx >= self.queue.len() {
            return;
        }
        self.queue.remove(idx);
        if let Some(ref mut pending) = self.pending_load {
            if pending.new_queue.is_none() {
                if idx < pending.queue_index {
                    pending.queue_index -= 1;
                } else if idx == pending.queue_index {
                    self.pending_load = None;
                }
            }
        }
        match self.queue_index {
            Some(cur) if idx < cur => self.queue_index = Some(cur - 1),
            Some(cur) if idx == cur => {
                if self.queue.is_empty() {
                    self.clear_queue();
                    return;
                }
                let next = cur.min(self.queue.len() - 1);
                self.play_queue_index(next);
                return;
            }
            _ => {}
        }
        self.sync_headless();
    }

    pub fn play_queue_index(&mut self, idx: usize) {
        self.play_queue_index_with_trigger(idx, PlayTrigger::Manual);
    }

    fn play_queue_index_with_trigger(&mut self, idx: usize, trigger: PlayTrigger) {
        let Some(track) = self.queue.get(idx).cloned() else {
            return;
        };
        self.start_track_load(track, idx, None, None, trigger);
    }

    /// Starts loading `track` in `AudioEngine` without switching the visible "Now Playing"
    /// state until `AppEvent::TrackLoadReady` confirms audio playback actually swapped.
    fn start_track_load(
        &mut self,
        track: Track,
        queue_index: usize,
        new_queue: Option<Vec<Track>>,
        new_context: Option<PlayContext>,
        trigger: PlayTrigger,
    ) {
        let effective_context = new_context
            .as_ref()
            .unwrap_or(&self.queue_context)
            .for_position(queue_index, trigger);
        let track_meta = TrackPlaybackMeta::from_track(&track);
        let gen = self.audio.play_track(
            self.client.clone(),
            PlayTrackRequest {
                track_id: track.id,
                duration_hint_ms: track.duration_ms,
                prefer_hq: self.cfg.prefer_hq,
                cache_limit_mb: self.cfg.audio_cache_limit_mb,
                track_meta,
                play_context: effective_context,
            },
        );
        self.active_load_gen = gen;
        self.is_buffering = true;
        self.pending_load = Some(PendingTrackLoad {
            generation: gen,
            track,
            queue_index,
            new_queue,
            new_context,
        });
    }

    fn commit_loaded_track(&mut self, mut pending: PendingTrackLoad, quality: StreamQuality) {
        if let Some(new_q) = pending.new_queue {
            self.queue = new_q;
        }
        if let Some(new_ctx) = pending.new_context {
            self.queue_context = new_ctx;
        }
        self.queue_index = Some(pending.queue_index);
        if self.liked_track_ids.contains(&pending.track.id)
            || self.likes.iter().any(|t| t.id == pending.track.id)
        {
            pending.track.liked = true;
        }
        let track = pending.track;
        self.playing_track = Some(track.clone());
        self.record_cloud_history_optimistic(track.clone());
        self.stream_quality = Some(quality);
        self.is_buffering = false;
        self.scrub_secs = None;

        self.media
            .set_metadata(&track.title, &track.artist, track.duration_ms as f64 / 1000.0);
        self.media.set_playback(true, 0.0);
        if let Some(ref tray) = self.tray {
            tray.update_now_playing(Some((&track.title, &track.artist)), true);
        }
        self.sync_headless();

        let norm = normalize_soundcloud_meta(&track.artist, &track.title);
        self.lyrics_manual_artist = norm.artist;
        self.lyrics_manual_title = norm.title;
        self.lyrics_edit_open = false;
        self.lyrics_last_scrolled = None;

        if self.lyrics_open {
            self.request_lyrics_for_current(false);
        } else {
            self.lyrics_track_id = None;
            self.lyrics_state = LyricsState::Idle;
        }
    }

    fn request_lyrics_for_current(&mut self, manual_override: bool) {
        let Some(track) = self.current_track().cloned() else {
            self.lyrics_state = LyricsState::Idle;
            self.lyrics_track_id = None;
            return;
        };

        if !manual_override {
            if let Some(cached) = self.lyrics_cache.get(&track.id).cloned() {
                self.lyrics_track_id = Some(track.id);
                self.lyrics_last_scrolled = None;
                self.lyrics_state = match cached {
                    Some(data) => LyricsState::Loaded(data),
                    None => LyricsState::NotFound,
                };
                return;
            }
        }

        self.lyrics_track_id = Some(track.id);
        self.lyrics_state = LyricsState::Loading;
        self.lyrics_last_scrolled = None;

        let http = self.client.http_client();
        let tx = self.event_tx.clone();
        let wake = self.wake_ui.clone();
        let (artist, title) = if manual_override {
            (
                self.lyrics_manual_artist.clone(),
                self.lyrics_manual_title.clone(),
            )
        } else {
            (track.artist.clone(), track.title.clone())
        };
        let dur_ms = track.duration_ms;
        let tid = track.id;

        self.rt.spawn(async move {
            let result = fetch_lyrics(&http, &artist, &title, dur_ms, manual_override).await;
            let _ = tx.send(AppEvent::LyricsLoaded {
                track_id: tid,
                result,
            });
            wake();
        });
    }

    fn next_shuffle_index_for(&mut self, len: usize, current_idx: Option<usize>) -> Option<usize> {
        if len == 0 {
            return None;
        }
        if len == 1 {
            return Some(0);
        }
        // Lightweight xorshift64 for zero-dependency shuffle.
        let mut x = self.shuffle_rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.shuffle_rng = x;
        let mut cand = (x as usize) % len;
        if Some(cand) == current_idx {
            cand = (cand + 1) % len;
        }
        Some(cand)
    }

    pub fn play_next(&mut self, auto_advance: bool) {
        let (target_len, current_idx, pending_list, pending_ctx) = match self.pending_load.as_ref() {
            Some(p) if !auto_advance => {
                let len = p
                    .new_queue
                    .as_ref()
                    .map(Vec::len)
                    .unwrap_or(self.queue.len());
                (
                    len,
                    Some(p.queue_index),
                    p.new_queue.clone(),
                    p.new_context.clone(),
                )
            }
            _ => (self.queue.len(), self.queue_index, None, None),
        };
        if target_len == 0 {
            return;
        }
        if auto_advance && self.repeat == RepeatMode::One {
            if let Some(idx) = current_idx {
                self.play_queue_index_with_trigger(idx, PlayTrigger::Repeat);
            }
            return;
        }
        let next = if self.shuffle {
            self.next_shuffle_index_for(target_len, current_idx)
        } else {
            match current_idx {
                Some(i) if i + 1 < target_len => Some(i + 1),
                _ if !auto_advance || self.repeat == RepeatMode::All => Some(0),
                _ => None,
            }
        };
        let trigger = if auto_advance {
            PlayTrigger::Auto
        } else {
            PlayTrigger::Manual
        };
        if let Some(idx) = next {
            if let Some(list) = pending_list {
                if let Some(track) = list.get(idx).cloned() {
                    self.start_track_load(track, idx, Some(list), pending_ctx, trigger);
                }
            } else {
                self.play_queue_index_with_trigger(idx, trigger);
            }
        } else if auto_advance {
            self.is_buffering = false;
            self.media.set_playback(false, 0.0);
            if let Some(ref tray) = self.tray {
                let meta = self
                    .current_track()
                    .map(|t| (t.title.as_str(), t.artist.as_str()));
                tray.update_now_playing(meta, false);
            }
        }
    }

    pub fn play_prev(&mut self) {
        if self.pending_load.is_none() && self.audio_snap.position_secs > 3.0 {
            self.seek_to(0.0);
            return;
        }
        let (target_len, current_idx, pending_list, pending_ctx) = match self.pending_load.as_ref() {
            Some(p) => {
                let len = p
                    .new_queue
                    .as_ref()
                    .map(Vec::len)
                    .unwrap_or(self.queue.len());
                (
                    len,
                    Some(p.queue_index),
                    p.new_queue.clone(),
                    p.new_context.clone(),
                )
            }
            None => (self.queue.len(), self.queue_index, None, None),
        };
        if target_len == 0 {
            return;
        }
        let prev = match current_idx {
            Some(i) if i > 0 => i - 1,
            _ => target_len - 1,
        };
        if let Some(list) = pending_list {
            if let Some(track) = list.get(prev).cloned() {
                self.start_track_load(track, prev, Some(list), pending_ctx, PlayTrigger::Manual);
            }
        } else {
            self.play_queue_index_with_trigger(prev, PlayTrigger::Manual);
        }
    }

    pub fn toggle_play_pause(&mut self) {
        if self.audio_snap.has_track {
            let now_playing = self.audio.toggle_pause();
            self.media
                .set_playback(now_playing, self.audio_snap.position_secs);
            if let Some(ref tray) = self.tray {
                let meta = self
                    .current_track()
                    .map(|t| (t.title.as_str(), t.artist.as_str()));
                tray.update_now_playing(meta, now_playing);
            }
        } else if self.pending_load.is_none() && !self.queue.is_empty() {
            self.play_queue_index(self.queue_index.unwrap_or(0));
        }
    }

    pub fn seek_to(&mut self, secs: f64) {
        let target = secs.max(0.0);
        self.audio.seek_async(self.client.clone(), target);
        self.media.set_playback(self.audio_snap.is_playing, target);
        self.lyrics_last_scrolled = None;
    }

    pub fn set_volume(&mut self, vol: f32, save: bool) {
        let v = vol.clamp(0.0, 1.0);
        self.cfg.volume = v;
        self.muted = v <= 0.001;
        if v > 0.01 {
            self.volume_before_mute = v;
        }
        self.audio.set_volume(v);
        if save {
            self.save_config();
        }
    }

    pub fn apply_eq(&self) {
        self.audio
            .set_eq(self.cfg.eq_enabled, &self.cfg.eq_gains, self.cfg.eq_no_clip);
    }

    pub fn toggle_mute(&mut self) {
        if self.muted || self.cfg.volume <= 0.001 {
            self.muted = false;
            let restored = self.volume_before_mute.clamp(0.1, 1.0);
            self.cfg.volume = restored;
            self.audio.set_volume(restored);
            self.save_config();
        } else {
            self.muted = true;
            if self.cfg.volume > 0.01 {
                self.volume_before_mute = self.cfg.volume;
            }
            self.audio.set_volume(0.0);
        }
    }

    pub fn refresh_audio_devices(&mut self) {
        self.audio_devices = list_output_devices();
        let count = self.audio_devices.len();
        let msg = match self.lang() {
            Language::En => format!(
                "Found {count} output {}",
                if count == 1 { "device" } else { "devices" }
            ),
            Language::Ru => format!(
                "Найдено {count} {}",
                plural_ru(count as u64, "устройство", "устройства", "устройств")
            ),
        };
        self.push_info(msg);
    }

    pub fn set_output_device(&mut self, dev: Option<String>) {
        self.cfg.output_device = dev.clone();
        self.audio.set_output_device(dev);
        self.save_config();
    }

    fn drain_events(&mut self) {
        if let Some(sync) = self.headless.take_ui_sync() {
            self.active_load_gen = sync.active_load_gen;
            self.is_buffering = sync.is_buffering;
            self.stream_quality = None;
            self.pending_load = None;
            let active_tid = self.audio.active_track_id();
            if let Some(tid) = active_tid {
                if let Some((idx, tr)) = self
                    .queue
                    .iter()
                    .enumerate()
                    .find(|(_, t)| t.id == tid)
                    .map(|(i, t)| (i, t.clone()))
                {
                    self.queue_index = Some(idx);
                    self.playing_track = Some(tr);
                }
            }
            if sync.is_buffering {
                if let Some(idx) = sync.queue_index {
                    if let Some(track) = self.queue.get(idx).cloned() {
                        if Some(track.id) != active_tid {
                            self.pending_load = Some(PendingTrackLoad {
                                generation: sync.active_load_gen,
                                track,
                                queue_index: idx,
                                new_queue: None,
                                new_context: None,
                            });
                        }
                    }
                }
            } else if let Some(idx) = sync.queue_index {
                self.queue_index = Some(idx);
                self.playing_track = self.queue.get(idx).cloned();
            }
            if let Some(track) = self.current_track().cloned() {
                if self.cloud_play_history.first().map(|t| t.id) != Some(track.id) {
                    self.record_cloud_history_optimistic(track.clone());
                }
                let norm = normalize_soundcloud_meta(&track.artist, &track.title);
                self.lyrics_manual_artist = norm.artist;
                self.lyrics_manual_title = norm.title;
                self.lyrics_edit_open = false;
                self.lyrics_last_scrolled = None;
                if let Some(ref tray) = self.tray {
                    tray.update_now_playing(
                        Some((&track.title, &track.artist)),
                        self.audio_snap.is_playing || self.is_buffering,
                    );
                }
            }
            if self.lyrics_open {
                self.request_lyrics_for_current(false);
            }
        }

        while let Ok(ev) = self.event_rx.try_recv() {
            match ev {
                AppEvent::AuthVerified {
                    user,
                    client_id,
                    token,
                } => {
                    self.auth_verifying = false;
                    let mut should_save = false;
                    if let Some(tok) = token {
                        self.cancel_browser_oauth_login();
                        let old_sid = self.cfg.oauth_session_id.take();
                        let old_host = self.cfg.oauth_api_host.take();
                        self.cfg.oauth_token = Some(tok);
                        self.cfg.web_discover_token = None;
                        self.clear_recommendations_state();
                        should_save = true;
                        let client = self.client.clone();
                        let http = client.http_client();
                        self.rt.spawn(async move {
                            if let Some(sid) = old_sid {
                                SoundCloudClient::logout_remote_session(http, sid, old_host).await;
                            }
                            client.set_oauth_session_id(None).await;
                            client.set_oauth_api_host(None).await;
                            client.set_web_discover_token(None).await;
                        });
                    }
                    if let Some(cid) = client_id {
                        if self.cfg.client_id.as_deref() != Some(cid.as_str()) {
                            self.cfg.client_id = Some(cid);
                            should_save = true;
                        }
                    }
                    if should_save {
                        if let Err(err) = self.cfg.save_to(&self.cfg_path) {
                            let msg = match self.lang() {
                                Language::En => format!("Failed to save session: {err}"),
                                Language::Ru => format!("Не удалось сохранить сессию: {err}"),
                            };
                            self.push_error(msg);
                        }
                    }
                    let uid = user.id;
                    let analytics_id = user.analytics_id.clone();
                    let name = user.username.clone();
                    let user_changed = self.user.as_ref().map(|u| u.id) != Some(uid);
                    self.user = Some(user);
                    if user_changed {
                        self.liked_track_ids.clear();
                        self.clear_feed_state();
                        self.clear_recommendations_state();
                    }
                    let client = self.client.clone();
                    self.rt.spawn(async move {
                        client.set_user_id(Some(uid)).await;
                        client.set_analytics_id(analytics_id).await;
                    });
                    let sign_msg = match self.lang() {
                        Language::En => format!("Signed in as {name}"),
                        Language::Ru => format!("Вы вошли как {name}"),
                    };
                    self.push_info(sign_msg);
                    self.load_likes(false);
                    self.load_playlists();
                    if self.nav_tab == NavTab::Following {
                        self.load_following_feed(false);
                    } else if self.nav_tab == NavTab::ForYou {
                        self.load_recommendations();
                    }
                }
                AppEvent::OAuthLoginUrlReady {
                    auth_url,
                    api_host,
                    flow_gen,
                } => {
                    if flow_gen != self.oauth_flow_gen {
                        continue;
                    }
                    self.oauth_pending_url = Some(auth_url);
                    self.oauth_pending_host = Some(api_host);
                }
                AppEvent::OAuthSessionCompleted {
                    session_id,
                    api_host,
                    user,
                    flow_gen,
                } => {
                    if flow_gen != self.oauth_flow_gen {
                        continue;
                    }
                    self.cancel_browser_oauth_login();
                    self.auth_verifying = false;
                    self.cfg.oauth_token = None;
                    self.cfg.oauth_session_id = Some(session_id.clone());
                    self.cfg.oauth_api_host = Some(api_host.clone());
                    if let Err(err) = self.cfg.save_to(&self.cfg_path) {
                        let msg = match self.lang() {
                            Language::En => format!("Failed to save OAuth session: {err}"),
                            Language::Ru => format!("Не удалось сохранить OAuth-сессию: {err}"),
                        };
                        self.push_error(msg);
                    }
                    let uid = user.id;
                    let analytics_id = user.analytics_id.clone();
                    let name = user.username.clone();
                    self.rt.block_on(async {
                        self.client.set_oauth_token(None).await;
                        self.client.set_oauth_session_id(Some(session_id)).await;
                        self.client.set_oauth_api_host(Some(api_host)).await;
                        self.client.set_user_id(Some(uid)).await;
                        self.client.set_analytics_id(analytics_id).await;
                    });
                    self.user = Some(user);
                    self.liked_track_ids.clear();
                    self.clear_feed_state();
                    self.clear_recommendations_state();
                    let sign_msg = match self.lang() {
                        Language::En => format!("Signed in as {name} (OAuth 2.1)"),
                        Language::Ru => format!("Вы вошли как {name} (OAuth 2.1)"),
                    };
                    self.push_info(sign_msg);
                    self.load_likes(false);
                    self.load_playlists();
                    if self.nav_tab == NavTab::Following {
                        self.load_following_feed(false);
                    } else if self.nav_tab == NavTab::ForYou {
                        self.load_recommendations();
                    }
                }
                AppEvent::WebDiscoverBoostVerified { token } => {
                    self.web_discover_verifying = false;
                    self.cfg.web_discover_token = Some(token);
                    self.save_config();
                    self.push_info(tr(
                        self.lang(),
                        "Web Discover Boost enabled",
                        "Web Discover Boost подключён",
                    ));
                    self.clear_recommendations_state();
                    if self.nav_tab == NavTab::ForYou {
                        self.load_recommendations();
                    }
                }
                AppEvent::WebDiscoverBoostFailed { error } => {
                    self.web_discover_verifying = false;
                    let msg = match self.lang() {
                        Language::En => format!("Web Discover token rejected: {error}"),
                        Language::Ru => format!("Токен Web Discover отклонён: {error}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::AuthFailed {
                    error,
                    from_saved_session,
                } => {
                    self.auth_verifying = false;
                    if !from_saved_session {
                        self.cancel_browser_oauth_login();
                    }
                    if from_saved_session
                        && (error.contains("401") || error.contains("Invalid oauth_token"))
                    {
                        self.cfg.oauth_token = None;
                        self.cfg.oauth_session_id = None;
                        self.cfg.oauth_api_host = None;
                        self.save_config();
                        let client = self.client.clone();
                        self.rt.spawn(async move {
                            client.set_oauth_token(None).await;
                            client.set_oauth_session_id(None).await;
                            client.set_oauth_api_host(None).await;
                            client.set_user_id(None).await;
                        });
                        self.push_error(tr(
                            self.lang(),
                            "Saved session expired — please sign in again",
                            "Сохранённая сессия истекла — войдите заново",
                        ));
                    } else {
                        let msg = match self.lang() {
                            Language::En => format!("Auth failed: {error}"),
                            Language::Ru => format!("Ошибка входа: {error}"),
                        };
                        self.push_error(msg);
                    }
                }
                AppEvent::SearchResults {
                    mut tracks,
                    has_more,
                    append,
                } => {
                    self.search_loading = false;
                    self.search_has_more = has_more;
                    self.stamp_known_likes(&mut tracks);
                    if append {
                        self.search_results.extend(tracks);
                    } else {
                        self.search_results = tracks;
                    }
                }
                AppEvent::SearchFailed(err) => {
                    self.search_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Search failed: {err}"),
                        Language::Ru => format!("Ошибка поиска: {err}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::SearchUsersResults {
                    users,
                    has_more,
                    append,
                } => {
                    self.search_users_loading = false;
                    self.search_users_has_more = has_more;
                    if append {
                        let existing: HashSet<u64> =
                            self.search_users_results.iter().map(|u| u.id).collect();
                        for u in users {
                            if !existing.contains(&u.id) {
                                self.search_users_results.push(u);
                            }
                        }
                    } else {
                        self.search_users_results = users;
                    }
                }
                AppEvent::SearchUsersFailed(err) => {
                    self.search_users_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Artist search failed: {err}"),
                        Language::Ru => format!("Ошибка поиска артистов: {err}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::ProfileLoaded { gen, profile } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_loading = false;
                    self.profile_error = None;
                    self.active_profile = Some(profile);
                }
                AppEvent::ProfileFailed { gen, error } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_loading = false;
                    self.profile_error = Some(error.clone());
                    let msg = match self.lang() {
                        Language::En => format!("Profile error: {error}"),
                        Language::Ru => format!("Ошибка профиля: {error}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::ProfileTopTracksLoaded { gen, mut tracks } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.stamp_known_likes(&mut tracks);
                    self.profile_top_tracks = tracks;
                }
                AppEvent::ProfileTracksLoaded {
                    gen,
                    mut tracks,
                    next_href,
                    append,
                } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_tracks_loading = false;
                    self.profile_tracks_next_href = next_href;
                    self.stamp_known_likes(&mut tracks);
                    if append {
                        let existing: HashSet<u64> =
                            self.profile_tracks.iter().map(|t| t.id).collect();
                        for t in tracks {
                            if !existing.contains(&t.id) {
                                self.profile_tracks.push(t);
                            }
                        }
                    } else {
                        self.profile_tracks = tracks;
                    }
                }
                AppEvent::ProfileTracksFailed { gen, error } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_tracks_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Artist tracks error: {error}"),
                        Language::Ru => format!("Ошибка треков артиста: {error}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::ProfileRepostsLoaded {
                    gen,
                    mut tracks,
                    next_href,
                    append,
                } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_reposts_loading = false;
                    self.profile_reposts_loaded = true;
                    self.profile_reposts_next_href = next_href;
                    self.stamp_known_likes(&mut tracks);
                    if append {
                        let existing: HashSet<u64> =
                            self.profile_reposts.iter().map(|t| t.id).collect();
                        for t in tracks {
                            if !existing.contains(&t.id) {
                                self.profile_reposts.push(t);
                            }
                        }
                    } else {
                        self.profile_reposts = tracks;
                    }
                }
                AppEvent::ProfileRepostsFailed { gen, error } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_reposts_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Artist reposts error: {error}"),
                        Language::Ru => format!("Ошибка репостов артиста: {error}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::ProfilePlaylistsLoaded { gen, playlists } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_playlists = playlists;
                }
                AppEvent::ProfileLikesLoaded {
                    gen,
                    mut tracks,
                    next_href,
                    append,
                } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_likes_loading = false;
                    self.profile_likes_loaded = true;
                    self.profile_likes_next_href = next_href;
                    self.stamp_known_likes(&mut tracks);
                    if append {
                        let existing: HashSet<u64> =
                            self.profile_likes.iter().map(|t| t.id).collect();
                        for t in tracks {
                            if !existing.contains(&t.id) {
                                self.profile_likes.push(t);
                            }
                        }
                    } else {
                        self.profile_likes = tracks;
                    }
                }
                AppEvent::ProfileLikesFailed { gen, error } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_likes_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Artist likes error: {error}"),
                        Language::Ru => format!("Ошибка лайков артиста: {error}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::ProfilePlaylistTracksLoaded {
                    gen,
                    playlist_id,
                    mut tracks,
                } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_playlist_tracks_loading = false;
                    self.stamp_known_likes(&mut tracks);
                    if let Some(pl) = self
                        .profile_playlists
                        .iter_mut()
                        .find(|p| p.id == playlist_id)
                    {
                        pl.tracks = tracks;
                    }
                }
                AppEvent::ProfilePlaylistTracksFailed { gen, error } => {
                    if gen != self.profile_gen {
                        continue;
                    }
                    self.profile_playlist_tracks_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Playlist error: {error}"),
                        Language::Ru => format!("Ошибка плейлиста: {error}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::FollowToggleResult {
                    user_id,
                    is_following,
                    error,
                } => {
                    self.profile_follow_busy = false;
                    if let Some(err) = error {
                        if let Some(ref mut prof) = self.active_profile {
                            if prof.id == user_id {
                                prof.is_following = !is_following;
                                if !is_following {
                                    prof.followers_count = prof.followers_count.saturating_add(1);
                                } else {
                                    prof.followers_count = prof.followers_count.saturating_sub(1);
                                }
                            }
                        }
                        let readable = self.format_api_write_error(&err);
                        let msg = match self.lang() {
                            Language::En => format!("Follow sync failed: {readable}"),
                            Language::Ru => format!("Ошибка подписки: {readable}"),
                        };
                        self.push_error(msg);
                    } else {
                        self.push_info(if is_following {
                            tr(self.lang(), "Following artist", "Вы подписались на артиста")
                        } else {
                            tr(self.lang(), "Unfollowed artist", "Вы отписались от артиста")
                        });
                    }
                }
                AppEvent::FeedLoaded {
                    gen,
                    append,
                    mut page,
                } => {
                    if gen != self.feed_gen || self.user.is_none() {
                        continue;
                    }
                    self.feed_loading = false;
                    self.feed_loaded_once = true;
                    self.feed_error = None;
                    for item in &mut page.items {
                        if self.is_track_liked_known(item.track.id) {
                            item.track.liked = true;
                        }
                    }
                    if !append {
                        self.feed_items.clear();
                    }
                    let capped =
                        append_dedup_capped(&mut self.feed_items, page.items, MAX_FEED_ITEMS);
                    self.feed_next_href = if capped { None } else { page.next_href };
                }
                AppEvent::FeedFailed { gen, error } => {
                    if gen != self.feed_gen {
                        continue;
                    }
                    self.feed_loading = false;
                    self.feed_error = Some(error.clone());
                    let msg = match self.lang() {
                        Language::En => format!("Following error: {error}"),
                        Language::Ru => format!("Ошибка ленты подписок: {error}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::LikesLoaded {
                    tracks,
                    next_href,
                    append,
                } => {
                    self.likes_loading = false;
                    self.likes_next_href = next_href;
                    for t in &tracks {
                        self.liked_track_ids.insert(t.id);
                    }
                    if append {
                        self.likes.extend(tracks);
                    } else {
                        self.likes = tracks;
                    }
                    self.restamp_all_loaded_likes();
                }
                AppEvent::LikedTrackIdsLoaded(ids) => {
                    self.liked_track_ids = ids;
                    for t in &self.likes {
                        self.liked_track_ids.insert(t.id);
                    }
                    self.restamp_all_loaded_likes();
                }
                AppEvent::PlayHistoryCleared => {
                    self.history_clearing = false;
                    self.history_clear_confirm = false;
                    self.cloud_play_history.clear();
                    self.rec_shelves.retain(|s| s.id != "play-history:contexts");
                    self.push_info(tr(
                        self.lang(),
                        "SoundCloud listening history cleared",
                        "История прослушиваний SoundCloud очищена",
                    ));
                }
                AppEvent::PlayHistoryClearFailed(err) => {
                    self.history_clearing = false;
                    let msg = match self.lang() {
                        Language::En => format!("Failed to clear history: {err}"),
                        Language::Ru => format!("Не удалось очистить историю: {err}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::LikesFailed(err) => {
                    self.likes_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Likes error: {err}"),
                        Language::Ru => format!("Ошибка лайков: {err}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::PlaylistsLoaded(pls) => {
                    self.playlists_loading = false;
                    self.playlists = pls;
                }
                AppEvent::PlaylistsFailed(err) => {
                    self.playlists_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Playlists error: {err}"),
                        Language::Ru => format!("Ошибка плейлистов: {err}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::PlaylistTracksLoaded {
                    playlist_id,
                    mut tracks,
                } => {
                    self.playlist_tracks_loading = false;
                    self.stamp_known_likes(&mut tracks);
                    if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
                        pl.track_count = tracks.len();
                        pl.tracks = tracks;
                    }
                }
                AppEvent::PlaylistTracksFailed(err) => {
                    self.playlist_tracks_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Playlist error: {err}"),
                        Language::Ru => format!("Ошибка плейлиста: {err}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::CloudPlaylistCreated(mut pl) => {
                    self.playlist_exporting = false;
                    if pl.creator_id.is_none() {
                        pl.creator_id = self.user.as_ref().map(|u| u.id);
                    }
                    if pl.creator == "Unknown" {
                        if let Some(ref u) = self.user {
                            pl.creator = u.username.clone();
                        }
                    }
                    let title = pl.title.clone();
                    let new_id = pl.id;
                    self.playlists.retain(|p| p.id != pl.id);
                    self.playlists.insert(0, pl);
                    if self.nav_tab == NavTab::Playlists && self.selected_playlist_id.is_none() {
                        self.selected_playlist_id = Some(new_id);
                    }
                    let msg = match self.lang() {
                        Language::En => format!("Saved to SoundCloud: {title}"),
                        Language::Ru => format!("Сохранено в SoundCloud: {title}"),
                    };
                    self.push_info(msg);
                }
                AppEvent::CloudPlaylistCreateFailed(err) => {
                    self.playlist_exporting = false;
                    let readable = self.format_api_write_error(&err);
                    let msg = match self.lang() {
                        Language::En => format!("Playlist creation failed: {readable}"),
                        Language::Ru => format!("Не удалось создать плейлист: {readable}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::CloudPlaylistTracksUpdated {
                    playlist_id,
                    mut tracks,
                } => {
                    self.stamp_known_likes(&mut tracks);
                    if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
                        pl.tracks = tracks;
                        pl.sync_derived_fields();
                    }
                }
                AppEvent::CloudPlaylistTrackToggled {
                    playlist_id,
                    playlist_title,
                    mut tracks,
                    added,
                } => {
                    self.stamp_known_likes(&mut tracks);
                    if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
                        pl.tracks = tracks;
                        pl.sync_derived_fields();
                    }
                    if added {
                        let msg = match self.lang() {
                            Language::En => format!("Added to {playlist_title}"),
                            Language::Ru => format!("Добавлено в «{playlist_title}»"),
                        };
                        self.push_info(msg);
                    } else {
                        let msg = match self.lang() {
                            Language::En => format!("Removed from {playlist_title}"),
                            Language::Ru => format!("Удалено из «{playlist_title}»"),
                        };
                        self.push_info(msg);
                    }
                }
                AppEvent::CloudPlaylistUpdateFailed {
                    playlist_id,
                    revert_tracks,
                    error,
                } => {
                    if let Some(prev) = revert_tracks {
                        if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
                            pl.tracks = prev;
                            pl.sync_derived_fields();
                        }
                    }
                    let readable = self.format_api_write_error(&error);
                    let msg = match self.lang() {
                        Language::En => format!("Playlist sync failed: {readable}"),
                        Language::Ru => format!("Ошибка синхронизации плейлиста: {readable}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::CloudPlaylistRenamed { playlist_id, title } => {
                    if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
                        pl.title = title.clone();
                    }
                    let msg = match self.lang() {
                        Language::En => format!("Renamed to {title}"),
                        Language::Ru => format!("Переименовано: {title}"),
                    };
                    self.push_info(msg);
                }
                AppEvent::CloudPlaylistRenameFailed {
                    playlist_id,
                    revert_title,
                    error,
                } => {
                    if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
                        pl.title = revert_title;
                    }
                    let readable = self.format_api_write_error(&error);
                    let msg = match self.lang() {
                        Language::En => format!("Rename failed: {readable}"),
                        Language::Ru => format!("Ошибка переименования: {readable}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::CloudPlaylistDeleted(playlist_id) => {
                    self.playlists.retain(|p| p.id != playlist_id);
                    if self.selected_playlist_id == Some(playlist_id) {
                        self.close_playlist_detail();
                    }
                    self.push_info(tr(
                        self.lang(),
                        "Playlist deleted from SoundCloud",
                        "Плейлист удалён из SoundCloud",
                    ));
                }
                AppEvent::CloudPlaylistDeleteFailed(err) => {
                    let readable = self.format_api_write_error(&err);
                    let msg = match self.lang() {
                        Language::En => format!("Delete failed: {readable}"),
                        Language::Ru => format!("Ошибка удаления: {readable}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::PlaylistLikeToggled {
                    playlist,
                    liked,
                    error,
                } => {
                    self.playlist_like_busy.remove(&playlist.id);
                    if let Some(err) = error {
                        let readable = self.format_api_write_error(&err);
                        let msg = match self.lang() {
                            Language::En => format!("Failed to update playlist: {readable}"),
                            Language::Ru => format!("Не удалось обновить плейлист: {readable}"),
                        };
                        self.push_error(msg);
                    } else if liked {
                        let title = playlist.title.clone();
                        self.playlists.retain(|p| p.id != playlist.id);
                        self.playlists.insert(0, playlist);
                        let msg = match self.lang() {
                            Language::En => format!("Saved to playlists: {title}"),
                            Language::Ru => format!("Добавлено в плейлисты: {title}"),
                        };
                        self.push_info(msg);
                    } else {
                        let title = playlist.title.clone();
                        let pid = playlist.id;
                        self.playlists.retain(|p| p.id != pid);
                        if self.selected_playlist_id == Some(pid) {
                            self.close_playlist_detail();
                        }
                        let msg = match self.lang() {
                            Language::En => format!("Removed from playlists: {title}"),
                            Language::Ru => format!("Убрано из плейлистов: {title}"),
                        };
                        self.push_info(msg);
                    }
                }
                AppEvent::TrackSavePathPicked { track, selection } => {
                    self.download_dialog_open = false;
                    if let Some(sel) = selection {
                        self.start_track_download(track, sel.path, sel.format);
                    }
                }
                AppEvent::TrackDownloadFinished {
                    track_id,
                    title,
                    result,
                } => {
                    self.downloading_track_ids.remove(&track_id);
                    match result {
                        Ok(path) => {
                            let file_name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or(title);
                            let msg = match self.lang() {
                                Language::En => format!("Saved: {file_name}"),
                                Language::Ru => format!("Сохранено: {file_name}"),
                            };
                            self.push_info(msg);
                        }
                        Err(err) => {
                            let msg = match self.lang() {
                                Language::En => format!("Download failed ({title}): {err}"),
                                Language::Ru => format!("Ошибка скачивания ({title}): {err}"),
                            };
                            self.push_error(msg);
                        }
                    }
                }
                AppEvent::LikeToggleFailed {
                    track_id,
                    revert_to,
                    error,
                } => {
                    self.apply_liked_flag(track_id, revert_to);
                    let readable = self.format_api_write_error(&error);
                    let msg = match self.lang() {
                        Language::En => format!("Like sync failed: {readable}"),
                        Language::Ru => format!("Ошибка лайка: {readable}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::TrackBuffering {
                    generation,
                    buffering,
                } => {
                    if generation >= self.active_load_gen {
                        if generation > self.active_load_gen {
                            self.active_load_gen = generation;
                            self.pending_load = None;
                        }
                        self.is_buffering = buffering;
                    }
                }
                AppEvent::TrackLoadReady {
                    generation,
                    quality,
                } => {
                    if generation == self.active_load_gen {
                        if let Some(pending) = self.pending_load.take() {
                            if pending.generation == generation {
                                self.commit_loaded_track(pending, quality);
                            } else {
                                self.is_buffering = false;
                                self.stream_quality = Some(quality);
                            }
                        } else {
                            self.is_buffering = false;
                            self.stream_quality = Some(quality);
                        }
                    }
                }
                AppEvent::TrackLoadFailed { generation, error } => {
                    if generation == self.active_load_gen {
                        self.is_buffering = false;
                        if self
                            .pending_load
                            .as_ref()
                            .is_some_and(|p| p.generation == generation)
                        {
                            self.pending_load = None;
                        }
                        let msg = match self.lang() {
                            Language::En => format!("Playback error: {error}"),
                            Language::Ru => format!("Ошибка воспроизведения: {error}"),
                        };
                        self.push_error(msg);
                    }
                }
                AppEvent::LyricsLoaded { track_id, result } => {
                    if self.lyrics_track_id != Some(track_id) {
                        continue;
                    }
                    match result {
                        Ok(Some(data)) => {
                            self.lyrics_cache.put(track_id, Some(data.clone()));
                            self.lyrics_state = LyricsState::Loaded(data);
                        }
                        Ok(None) => {
                            self.lyrics_cache.put(track_id, None);
                            self.lyrics_state = LyricsState::NotFound;
                        }
                        Err(err) => {
                            self.lyrics_state = LyricsState::Error(err);
                        }
                    }
                }
                AppEvent::RecommendationsLoaded { gen, mut data } => {
                    if gen != self.rec_gen {
                        continue;
                    }
                    self.rec_loading = false;
                    self.rec_loaded_once = true;
                    self.rec_error = None;
                    if data.web_discover_token_expired && self.cfg.web_discover_token.is_some() {
                        self.cfg.web_discover_token = None;
                        self.save_config();
                        let client = self.client.clone();
                        self.rt.spawn(async move {
                            client.set_web_discover_token(None).await;
                        });
                        self.push_info(tr(
                            self.lang(),
                            "Web Discover Boost token expired — continuing with your OAuth session",
                            "Токен Web Discover Boost истёк — продолжаем через вашу OAuth-сессию",
                        ));
                    }
                    self.stamp_known_likes(&mut data.recent_tracks);
                    for shelf in &mut data.shelves {
                        for item in &mut shelf.items {
                            match item {
                                HomeItem::Track(t) => {
                                    self.stamp_known_likes(std::slice::from_mut(t));
                                }
                                HomeItem::Playlist(rp) => {
                                    self.stamp_known_likes(&mut rp.playlist.tracks);
                                }
                                HomeItem::Artist(_) => {}
                            }
                        }
                    }
                    self.rec_shelves = data.shelves;
                    self.cloud_play_history = data.recent_tracks;
                }
                AppEvent::RecommendationsFailed { gen, error } => {
                    if gen != self.rec_gen {
                        continue;
                    }
                    self.rec_loading = false;
                    self.rec_error = Some(error.clone());
                    let msg = match self.lang() {
                        Language::En => format!("Recommendations error: {error}"),
                        Language::Ru => format!("Ошибка рекомендаций: {error}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::RecommendedPlaylistTracksLoaded {
                    gen,
                    playlist_id,
                    mut tracks,
                    auto_play,
                } => {
                    if gen != self.rec_gen {
                        continue;
                    }
                    self.rec_playlist_tracks_loading = false;
                    self.stamp_known_likes(&mut tracks);
                    for shelf in &mut self.rec_shelves {
                        for item in &mut shelf.items {
                            if let HomeItem::Playlist(rp) = item {
                                if rp.playlist.id == playlist_id {
                                    rp.playlist.track_count =
                                        rp.playlist.track_count.max(tracks.len());
                                    rp.playlist.tracks = tracks.clone();
                                }
                            }
                        }
                    }
                    if auto_play && !tracks.is_empty() {
                        let ctx = self
                            .find_recommended_playlist(playlist_id)
                            .map(|rp| PlayContext::recommended_playlist(playlist_id, &rp.source))
                            .unwrap_or_else(|| PlayContext::playlist(playlist_id));
                        self.play_from_list_with_context(tracks, 0, ctx);
                    }
                }
                AppEvent::RecommendedPlaylistTracksFailed { gen, error } => {
                    if gen != self.rec_gen {
                        continue;
                    }
                    self.rec_playlist_tracks_loading = false;
                    let msg = match self.lang() {
                        Language::En => format!("Playlist error: {error}"),
                        Language::Ru => format!("Ошибка плейлиста: {error}"),
                    };
                    self.push_error(msg);
                }
                AppEvent::UpdateCheckCompleted(status) => {
                    let lang = self.lang();
                    match &status {
                        UpdateStatus::UpToDate { latest } => {
                            let msg = match lang {
                                Language::En => format!("RustCloud is up to date ({latest})"),
                                Language::Ru => format!("Установлена актуальная версия ({latest})"),
                            };
                            self.push_info(msg);
                        }
                        UpdateStatus::UpdateAvailable { latest, .. } => {
                            let msg = match lang {
                                Language::En => format!("Update available: {latest}"),
                                Language::Ru => format!("Доступно обновление: {latest}"),
                            };
                            self.push_info(msg);
                        }
                        UpdateStatus::NoReleasesYet => {
                            self.push_info(tr(
                                lang,
                                "No public releases published yet",
                                "Публичных релизов пока нет",
                            ));
                        }
                        UpdateStatus::Error(err) => {
                            let msg = match lang {
                                Language::En => format!("Update check failed: {err}"),
                                Language::Ru => format!("Ошибка проверки обновлений: {err}"),
                            };
                            self.push_error(msg);
                        }
                        UpdateStatus::Idle | UpdateStatus::Checking => {}
                    }
                    self.update_status = status;
                }
                AppEvent::AudioEnded => {
                    if self.pending_load.is_none() {
                        self.play_next(true);
                    }
                }
            }
        }

        while let Ok(m) = self.media_rx.try_recv() {
            match m {
                MediaAction::Play => {
                    self.audio.play();
                    self.media.set_playback(true, self.audio_snap.position_secs);
                    if let Some(ref tray) = self.tray {
                        let meta = self
                            .current_track()
                            .map(|t| (t.title.as_str(), t.artist.as_str()));
                        tray.update_now_playing(meta, true);
                    }
                }
                MediaAction::Pause => {
                    self.audio.pause();
                    self.media
                        .set_playback(false, self.audio_snap.position_secs);
                    if let Some(ref tray) = self.tray {
                        let meta = self
                            .current_track()
                            .map(|t| (t.title.as_str(), t.artist.as_str()));
                        tray.update_now_playing(meta, false);
                    }
                }
                MediaAction::Toggle => self.toggle_play_pause(),
                MediaAction::Next => self.play_next(false),
                MediaAction::Previous => self.play_prev(),
                MediaAction::SeekTo(s) => self.seek_to(s),
                MediaAction::SeekRelative(d) => self.seek_to(self.audio_snap.position_secs + d),
            }
        }

        while let Ok(t) = self.tray_rx.try_recv() {
            match t {
                TrayAction::HideRequested => self.hide_requested = true,
                TrayAction::ShowRequested => self.hide_requested = false,
                TrayAction::PlayPause => self.toggle_play_pause(),
                TrayAction::Next => self.play_next(false),
                TrayAction::Previous => self.play_prev(),
                TrayAction::Quit => self.explicit_quit = true,
            }
        }
    }

    fn is_track_liked_known(&self, track_id: u64) -> bool {
        self.liked_track_ids.contains(&track_id) || self.likes.iter().any(|t| t.id == track_id)
    }

    fn stamp_known_likes(&self, tracks: &mut [Track]) {
        if (self.liked_track_ids.is_empty() && self.likes.is_empty()) || tracks.is_empty() {
            return;
        }
        for t in tracks {
            if self.is_track_liked_known(t.id) {
                t.liked = true;
            }
        }
    }

    fn restamp_all_loaded_likes(&mut self) {
        if self.liked_track_ids.is_empty() && self.likes.is_empty() {
            return;
        }
        let ids: HashSet<u64> = self
            .liked_track_ids
            .iter()
            .copied()
            .chain(self.likes.iter().map(|t| t.id))
            .collect();
        for t in self
            .search_results
            .iter_mut()
            .chain(self.queue.iter_mut())
            .chain(self.profile_top_tracks.iter_mut())
            .chain(self.profile_tracks.iter_mut())
            .chain(self.profile_reposts.iter_mut())
            .chain(self.profile_likes.iter_mut())
            .chain(self.cloud_play_history.iter_mut())
        {
            if ids.contains(&t.id) {
                t.liked = true;
            }
        }
        for item in &mut self.feed_items {
            if ids.contains(&item.track.id) {
                item.track.liked = true;
            }
        }
        if let Some(ref mut t) = self.playing_track {
            if ids.contains(&t.id) {
                t.liked = true;
            }
        }
        for pl in self
            .playlists
            .iter_mut()
            .chain(self.profile_playlists.iter_mut())
        {
            for t in &mut pl.tracks {
                if ids.contains(&t.id) {
                    t.liked = true;
                }
            }
        }
        for shelf in &mut self.rec_shelves {
            for item in &mut shelf.items {
                match item {
                    HomeItem::Track(t) => {
                        if ids.contains(&t.id) {
                            t.liked = true;
                        }
                    }
                    HomeItem::Playlist(rp) => {
                        for t in &mut rp.playlist.tracks {
                            if ids.contains(&t.id) {
                                t.liked = true;
                            }
                        }
                    }
                    HomeItem::Artist(_) => {}
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.wants_keyboard_input();

        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::F)) {
            self.nav_tab = NavTab::Search;
            self.focus_search_next_frame = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::L)) {
            self.toggle_lyrics_panel();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::E)) {
            self.eq_open = !self.eq_open;
        }
        if !typing && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::ArrowRight)) {
            self.play_next(false);
        }
        if !typing && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::ArrowLeft)) {
            self.play_prev();
        }
        if !typing && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space)) {
            self.toggle_play_pause();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.playlist_picker_track.is_some() {
                self.playlist_picker_track = None;
            } else if self.eq_open {
                self.eq_open = false;
            } else if self.nav_tab == NavTab::Profile {
                self.navigate_profile_back();
            } else if self.nav_tab == NavTab::ForYou && self.rec_selected_playlist_id.is_some() {
                self.close_recommended_playlist();
            } else if self.nav_tab == NavTab::ForYou && self.history_clear_confirm {
                self.history_clear_confirm = false;
            } else if self.nav_tab == NavTab::Playlists && self.selected_playlist_id.is_some() {
                if self.rename_playlist_open {
                    self.rename_playlist_open = false;
                } else if self.delete_playlist_confirm {
                    self.delete_playlist_confirm = false;
                } else {
                    self.close_playlist_detail();
                }
            } else if self.new_playlist_open {
                self.new_playlist_open = false;
            } else if self.queue_save_open {
                self.queue_save_open = false;
            }
        }
    }

    fn toggle_lyrics_panel(&mut self) {
        self.lyrics_open = !self.lyrics_open;
        self.cfg.lyrics_panel_open = self.lyrics_open;
        self.save_config();
        if self.lyrics_open {
            let cur_id = self.current_track().map(|t| t.id);
            if cur_id.is_some() && self.lyrics_track_id != cur_id {
                self.request_lyrics_for_current(false);
            }
        }
    }

    fn paint_panel_bg(ui: &egui::Ui, fill: Color32) {
        let panel = ui.max_rect();
        if panel.width() > 0.0 && panel.height() > 0.0 {
            ui.painter().rect_filled(panel, ZERO_RADIUS, fill);
        }
    }

    fn resolve_live_palette(&mut self, ctx: &egui::Context) -> Palette {
        let (target_accent, target_tint) = match self.cfg.theme_mode {
            ThemeMode::CoverArt => {
                let cover = self
                    .current_track()
                    .and_then(|t| self.artwork.accent_for(t.artwork_url.as_deref()));
                (cover.unwrap_or(ACCENT_MONO), cover.unwrap_or(Color32::BLACK))
            }
            ThemeMode::Mono => (ACCENT_MONO, Color32::BLACK),
        };

        if self.current_accent != target_accent || self.current_tint != target_tint {
            self.current_accent = lerp_color(self.current_accent, target_accent, 0.16);
            self.current_tint = lerp_color(self.current_tint, target_tint, 0.16);
            if self.current_accent != target_accent || self.current_tint != target_tint {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }

        let pal = Palette::tinted_with_opacity(
            self.current_accent,
            self.current_tint,
            self.cfg.window_opacity,
        );
        if pal != self.last_applied_palette {
            theme::apply_palette_visuals(ctx, &pal);
            self.last_applied_palette = pal;
        }
        pal
    }

    fn handle_resize_edges(ctx: &egui::Context, window: &Window) {
        if !cfg!(target_os = "windows") || window.is_maximized() {
            return;
        }
        // Do not hijack pointer while an inner widget (seek bar, volume, text selection) is being dragged.
        if ctx.is_using_pointer() {
            return;
        }
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };

        const EDGE: f32 = 6.0;
        const CORNER: f32 = 14.0;

        let s = ctx.content_rect();
        let left = pos.x <= s.left() + EDGE;
        let right = pos.x >= s.right() - EDGE;
        let top = pos.y <= s.top() + EDGE;
        let bottom = pos.y >= s.bottom() - EDGE;
        let near_left = pos.x <= s.left() + CORNER;
        let near_right = pos.x >= s.right() - CORNER;
        let near_top = pos.y <= s.top() + CORNER;
        let near_bottom = pos.y >= s.bottom() - CORNER;

        let dir = match (left, right, top, bottom) {
            (true, _, true, _) => Some(ResizeDirection::NorthWest),
            (_, true, true, _) => Some(ResizeDirection::NorthEast),
            (true, _, _, true) => Some(ResizeDirection::SouthWest),
            (_, true, _, true) => Some(ResizeDirection::SouthEast),
            (true, _, _, _) if near_top => Some(ResizeDirection::NorthWest),
            (true, _, _, _) if near_bottom => Some(ResizeDirection::SouthWest),
            (_, true, _, _) if near_top => Some(ResizeDirection::NorthEast),
            (_, true, _, _) if near_bottom => Some(ResizeDirection::SouthEast),
            (_, _, true, _) if near_left => Some(ResizeDirection::NorthWest),
            (_, _, true, _) if near_right => Some(ResizeDirection::NorthEast),
            (_, _, _, true) if near_left => Some(ResizeDirection::SouthWest),
            (_, _, _, true) if near_right => Some(ResizeDirection::SouthEast),
            (true, _, _, _) => Some(ResizeDirection::West),
            (_, true, _, _) => Some(ResizeDirection::East),
            (_, _, true, _) => Some(ResizeDirection::North),
            (_, _, _, true) => Some(ResizeDirection::South),
            _ => None,
        };

        if let Some(dir) = dir {
            let cursor = match dir {
                ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
                ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
                ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
                ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
            };
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                let _ = window.drag_resize_window(dir);
            }
        }
    }

    fn show_titlebar(&mut self, ctx: &egui::Context, window: &Window, pal: &Palette) {
        egui::TopBottomPanel::top("titlebar")
            .exact_height(40.0)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                Self::paint_panel_bg(ui, pal.bg_panel_sidebar);
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        pos2(rect.left(), rect.bottom()),
                        pos2(rect.right(), rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, pal.border_subtle),
                );

                // Leave top 5px free for North window resize border when not maximized.
                let top_inset = if window.is_maximized() { 0.0 } else { 5.0 };
                let drag_rect = Rect::from_min_max(
                    pos2(rect.left() + 6.0, rect.top() + top_inset),
                    pos2((rect.right() - 132.0).max(rect.left() + 80.0), rect.bottom()),
                );
                let drag_resp =
                    ui.interact(drag_rect, ui.id().with("titlebar_drag"), Sense::click_and_drag());
                if drag_resp.drag_started() {
                    let _ = window.drag_window();
                }
                if drag_resp.double_clicked() {
                    window.set_maximized(!window.is_maximized());
                }

                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.add_space(16.0);
                        let (mark_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        icons::draw_brand_mark(ui.painter(), mark_rect.center(), pal.accent);
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("RustCloud")
                                .font(semibold(13.0))
                                .color(TEXT_PRIMARY),
                        );

                        if let Some(track) = self.current_track() {
                            let avail_w = (rect.right() - 140.0 - ui.cursor().left()).max(0.0);
                            if avail_w > 24.0 {
                                ui.add_space(12.0);
                                let clip = Rect::from_min_size(
                                    pos2(ui.cursor().left(), rect.top()),
                                    vec2((avail_w - 12.0).max(0.0), rect.height()),
                                );
                                widgets::paint_clipped_text(
                                    ui,
                                    clip,
                                    &format!("{} — {}", track.artist, track.title),
                                    regular(12.0),
                                    TEXT_MUTED,
                                );
                            }
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;

                            // Close
                            let (c_rect, c_resp) =
                                ui.allocate_exact_size(vec2(44.0, 39.0), Sense::click());
                            let c_hov =
                                ctx.animate_bool_with_time(c_resp.id.with("h"), c_resp.hovered(), 0.09);
                            if c_hov > 0.01 {
                                let col = Color32::from_rgba_unmultiplied(
                                    CLOSE_HOVER_RED.r(),
                                    CLOSE_HOVER_RED.g(),
                                    CLOSE_HOVER_RED.b(),
                                    (c_hov * 255.0).round() as u8,
                                );
                                ui.painter().rect_filled(c_rect, ZERO_RADIUS, col);
                            }
                            icons::draw_close(
                                ui.painter(),
                                c_rect.center(),
                                mix_color(TEXT_SECONDARY, Color32::WHITE, c_hov),
                            );
                            if c_resp.clicked() {
                                if self.cfg.close_to_tray {
                                    self.hide_requested = true;
                                } else {
                                    self.explicit_quit = true;
                                }
                            }

                            // Maximize
                            let (m_rect, m_resp) =
                                ui.allocate_exact_size(vec2(44.0, 39.0), Sense::click());
                            let m_hov =
                                ctx.animate_bool_with_time(m_resp.id.with("h"), m_resp.hovered(), 0.09);
                            if m_hov > 0.01 {
                                ui.painter()
                                    .rect_filled(m_rect, ZERO_RADIUS, scale_alpha(pal.bg_hover, m_hov));
                            }
                            icons::draw_maximize(
                                ui.painter(),
                                m_rect.center(),
                                mix_color(TEXT_SECONDARY, Color32::WHITE, m_hov),
                            );
                            if m_resp.clicked() {
                                window.set_maximized(!window.is_maximized());
                            }

                            // Minimize
                            let (n_rect, n_resp) =
                                ui.allocate_exact_size(vec2(44.0, 39.0), Sense::click());
                            let n_hov =
                                ctx.animate_bool_with_time(n_resp.id.with("h"), n_resp.hovered(), 0.09);
                            if n_hov > 0.01 {
                                ui.painter()
                                    .rect_filled(n_rect, ZERO_RADIUS, scale_alpha(pal.bg_hover, n_hov));
                            }
                            icons::draw_minimize(
                                ui.painter(),
                                n_rect.center(),
                                mix_color(TEXT_SECONDARY, Color32::WHITE, n_hov),
                            );
                            if n_resp.clicked() {
                                window.set_minimized(true);
                            }
                        });
                    },
                );
            });
    }

    fn show_sidebar(&mut self, ctx: &egui::Context, pal: &Palette) {
        egui::SidePanel::left("nav_rail")
            .exact_width(224.0)
            .resizable(false)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                Self::paint_panel_bg(ui, pal.bg_panel_sidebar);
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        pos2(rect.right(), rect.top()),
                        pos2(rect.right(), rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, pal.border_subtle),
                );

                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(12, 12))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;

                        let lang = self.lang();
                        let items: [(NavTab, &str, Option<usize>); 7] = [
                            (NavTab::ForYou, tr(lang, "For you", "Для вас"), None),
                            (NavTab::Search, tr(lang, "Search", "Поиск"), None),
                            (
                                NavTab::Following,
                                tr(lang, "Following", "Подписки"),
                                (!self.feed_items.is_empty()).then_some(self.feed_items.len()),
                            ),
                            (
                                NavTab::Likes,
                                tr(lang, "Likes", "Лайки"),
                                (!self.likes.is_empty()).then_some(self.likes.len()),
                            ),
                            (
                                NavTab::Playlists,
                                tr(lang, "Playlists", "Плейлисты"),
                                (!self.playlists.is_empty()).then_some(self.playlists.len()),
                            ),
                            (
                                NavTab::Queue,
                                tr(lang, "Queue", "Очередь"),
                                (!self.queue.is_empty()).then_some(self.queue.len()),
                            ),
                            (NavTab::Settings, tr(lang, "Settings", "Настройки"), None),
                        ];

                        let mut active_indicator_rect: Option<Rect> = None;

                        for (tab, label, count) in items {
                            let active = self.nav_tab == tab;
                            let (r, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 36.0),
                                Sense::click(),
                            );
                            if active {
                                active_indicator_rect = Some(r);
                            }
                            if ui.is_rect_visible(r) {
                                let hov_t = ctx.animate_bool_with_time(
                                    resp.id.with("nav_h"),
                                    resp.hovered() && !active,
                                    0.10,
                                );
                                let act_t = ctx.animate_bool_with_time(
                                    resp.id.with("nav_a"),
                                    active,
                                    0.12,
                                );
                                let p = ui.painter();
                                if act_t > 0.01 {
                                    p.rect_filled(r, RADIUS_CTRL, scale_alpha(pal.bg_elevated, act_t));
                                }
                                if hov_t > 0.01 {
                                    p.rect_filled(r, RADIUS_CTRL, scale_alpha(pal.bg_hover, hov_t));
                                }

                                let fg = mix_color(
                                    mix_color(TEXT_SECONDARY, TEXT_PRIMARY, hov_t),
                                    TEXT_PRIMARY,
                                    act_t,
                                );
                                let icon_col = mix_color(
                                    mix_color(TEXT_MUTED, TEXT_PRIMARY, hov_t),
                                    pal.accent,
                                    act_t,
                                );

                                // Fixed 16px icon column aligned across every row
                                let icon_c = pos2(r.left() + 18.0, r.center().y);
                                match tab {
                                    NavTab::ForYou => {
                                        icons::draw_discover(p, icon_c, 6.2, icon_col)
                                    }
                                    NavTab::Search => icons::draw_search(p, icon_c, 6.2, icon_col),
                                    NavTab::Following => {
                                        icons::draw_following(p, icon_c, 6.2, icon_col)
                                    }
                                    NavTab::Likes => {
                                        icons::draw_heart(p, icon_c, 6.0, active, icon_col)
                                    }
                                    NavTab::Playlists => {
                                        icons::draw_playlists(p, icon_c, 6.2, icon_col)
                                    }
                                    NavTab::Queue => icons::draw_queue(p, icon_c, 6.2, icon_col),
                                    NavTab::Settings => {
                                        icons::draw_settings(p, icon_c, 6.2, icon_col)
                                    }
                                    NavTab::Profile => icons::draw_user(p, icon_c, 6.2, icon_col),
                                }

                                let g = p.layout_no_wrap(label.to_string(), regular(13.0), fg);
                                p.galley(
                                    pos2(r.left() + 36.0, r.center().y - g.size().y * 0.5),
                                    g,
                                    fg,
                                );

                                if let Some(c) = count {
                                    let cg =
                                        p.layout_no_wrap(c.to_string(), mono(11.0), TEXT_MUTED);
                                    p.galley(
                                        pos2(
                                            r.right() - cg.size().x - 12.0,
                                            r.center().y - cg.size().y * 0.5,
                                        ),
                                        cg,
                                        TEXT_MUTED,
                                    );
                                }
                            }
                            if resp.clicked() {
                                self.nav_tab = tab;
                                if tab == NavTab::ForYou
                                    && self.user.is_some()
                                    && !self.rec_loaded_once
                                    && !self.rec_loading
                                {
                                    self.load_recommendations();
                                } else if tab == NavTab::Search {
                                    self.focus_search_next_frame = true;
                                } else if tab == NavTab::Following
                                    && self.user.is_some()
                                    && !self.feed_loaded_once
                                    && !self.feed_loading
                                {
                                    self.load_following_feed(false);
                                }
                            }
                        }

                        // Signature 2px vertical accent bar smoothly gliding between active tabs (140ms).
                        if let Some(target_r) = active_indicator_rect {
                            let anim_cy = ctx.animate_value_with_time(
                                egui::Id::new("nav_active_bar_y"),
                                target_r.center().y,
                                0.14,
                            );
                            let bar = Rect::from_min_max(
                                pos2(target_r.left(), anim_cy - 10.0),
                                pos2(target_r.left() + 2.0, anim_cy + 10.0),
                            );
                            ui.painter().rect_filled(bar, ZERO_RADIUS, pal.accent);
                        }
                    });

                // Bottom pinned account row (56px, subtle top hairline, unified icon column).
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    let footer_rect = Rect::from_min_max(
                        pos2(rect.left(), rect.bottom() - 56.0),
                        pos2(rect.right() - 1.0, rect.bottom()),
                    );
                    let resp =
                        ui.interact(footer_rect, ui.id().with("sidebar_account"), Sense::click());
                    let p = ui.painter();
                    p.line_segment(
                        [
                            pos2(footer_rect.left(), footer_rect.top()),
                            pos2(footer_rect.right(), footer_rect.top()),
                        ],
                        Stroke::new(1.0_f32, pal.border_subtle),
                    );
                    let inner = footer_rect.shrink2(vec2(12.0, 8.0));
                    let f_hov =
                        ctx.animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.10);
                    if f_hov > 0.01 {
                        p.rect_filled(inner, RADIUS_CTRL, scale_alpha(pal.bg_hover, f_hov));
                    }

                    let lang = self.lang();
                    let (title, sub, signed_in) = match &self.user {
                        Some(u) => (
                            u.username.as_str(),
                            if u.is_go_plus {
                                "SoundCloud Go+"
                            } else {
                                tr(lang, "Connected", "Подключено")
                            },
                            true,
                        ),
                        None => (
                            tr(lang, "Sign in", "Войти"),
                            tr(lang, "Connect SoundCloud", "Подключить SoundCloud"),
                            false,
                        ),
                    };

                    let icon_c = pos2(inner.left() + 18.0, inner.center().y);
                    icons::draw_user(
                        p,
                        icon_c,
                        6.5,
                        if signed_in { pal.accent } else { TEXT_MUTED },
                    );

                    let text_left = inner.left() + 36.0;
                    let text_w = (inner.right() - text_left - 8.0).max(40.0);
                    let t_clip =
                        Rect::from_min_size(pos2(text_left, inner.top() + 3.0), vec2(text_w, 18.0));
                    let s_clip = Rect::from_min_size(
                        pos2(text_left, inner.top() + 21.0),
                        vec2(text_w, 16.0),
                    );

                    let tg = p.layout_no_wrap(title.to_string(), semibold(12.0), TEXT_PRIMARY);
                    p.with_clip_rect(t_clip)
                        .galley(t_clip.left_top(), tg, TEXT_PRIMARY);
                    let sg = p.layout_no_wrap(sub.to_string(), regular(11.0), TEXT_MUTED);
                    p.with_clip_rect(s_clip)
                        .galley(s_clip.left_top(), sg, TEXT_MUTED);

                    if resp.clicked() {
                        self.nav_tab = NavTab::Settings;
                    }
                });
            });
    }
    fn show_eq_popover(&mut self, ctx: &egui::Context, pal: &Palette) {
        let anim_t = ctx.animate_bool_with_time(
            egui::Id::new("eq_popover_open_anim"),
            self.eq_open,
            0.12,
        );
        if !self.eq_open && anim_t <= 0.01 {
            return;
        }

        let pop_w = (ctx.content_rect().width() - 32.0).clamp(360.0, 504.0);
        let rise_y = (1.0 - anim_t) * 6.0;
        let area_resp = egui::Area::new(egui::Id::new("eq_quick_popover"))
            .order(egui::Order::Foreground)
            .anchor(
                egui::Align2::RIGHT_BOTTOM,
                vec2(-16.0, -(PLAYER_BAR_HEIGHT + 12.0) + rise_y),
            )
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(pal.bg_popover)
                    .corner_radius(RADIUS_CARD)
                    .stroke(Stroke::new(1.0_f32, pal.border_strong))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(pop_w - 32.0);
                        ui.set_max_width(pop_w - 32.0);

                        let lang = self.lang();
                        // Header strip with title and close icon
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr(lang, "Equalizer", "Эквалайзер"))
                                    .font(semibold(13.0))
                                    .color(TEXT_PRIMARY),
                            );
                            ui.label(
                                RichText::new(tr(lang, "10-band RBJ", "10 полос RBJ"))
                                    .font(mono(11.0))
                                    .color(TEXT_MUTED),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if widgets::ghost_icon_btn(
                                    ui,
                                    vec2(28.0, 28.0),
                                    false,
                                    false,
                                    tr(lang, "Close (Esc)", "Закрыть (Esc)"),
                                    pal,
                                    |p, c, col| icons::draw_close(p, c, col),
                                )
                                .clicked()
                                {
                                    self.eq_open = false;
                                }
                            });
                        });

                        ui.add_space(12.0);

                        let eq_res = equalizer::show_equalizer_body(
                            ui,
                            "popover_eq",
                            &mut self.cfg.eq_enabled,
                            &mut self.cfg.eq_no_clip,
                            &mut self.cfg.eq_gains,
                            true,
                            lang,
                            pal,
                        );
                        if eq_res.changed {
                            self.apply_eq();
                        }
                        if eq_res.commit_config {
                            self.save_config();
                        }
                    });
            });

        // Clicking outside the popover & player bar closes it cleanly.
        if self.eq_open && ctx.input(|i| i.pointer.primary_clicked()) {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                let in_pop = area_resp.response.rect.contains(pos);
                let in_bar = pos.y >= ctx.content_rect().bottom() - PLAYER_BAR_HEIGHT;
                if !in_pop && !in_bar {
                    self.eq_open = false;
                }
            }
        }
    }

    fn show_playlist_picker_popover(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(track) = self.playlist_picker_track.clone() else {
            return;
        };

        let pop_w = (ctx.content_rect().width() - 48.0).clamp(304.0, 384.0);
        let my_uid = self.user.as_ref().map(|u| u.id);

        let mut toggle_pl_id: Option<u64> = None;
        let mut create_and_add: Option<String> = None;
        let mut close_picker = false;

        let area_resp = egui::Area::new(egui::Id::new("playlist_picker_popover"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, -24.0))
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(pal.bg_popover)
                    .corner_radius(RADIUS_CARD)
                    .stroke(Stroke::new(1.0_f32, pal.border_strong))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(pop_w - 32.0);
                        ui.set_max_width(pop_w - 32.0);

                        let lang = self.lang();
                        // Header
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr(lang, "Add to playlist", "Добавить в плейлист"))
                                    .font(semibold(13.0))
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if widgets::ghost_icon_btn(
                                    ui,
                                    vec2(28.0, 28.0),
                                    false,
                                    false,
                                    tr(lang, "Close (Esc)", "Закрыть (Esc)"),
                                    pal,
                                    |p, c, col| icons::draw_close(p, c, col),
                                )
                                .clicked()
                                {
                                    close_picker = true;
                                }
                            });
                        });

                        let (meta_clip, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 16.0),
                            Sense::hover(),
                        );
                        widgets::paint_clipped_text(
                            ui,
                            meta_clip,
                            &format!("{} — {}", track.artist, track.title),
                            regular(11.0),
                            TEXT_MUTED,
                        );

                        ui.add_space(12.0);

                        // Cloud-only: show all owned SoundCloud playlists.
                        let mut targets: Vec<(u64, String, usize, bool)> = Vec::new();
                        if let Some(uid) = my_uid {
                            for p in &self.playlists {
                                if p.creator_id == Some(uid) {
                                    targets.push((
                                        p.id,
                                        p.title.clone(),
                                        p.tracks.len().max(p.track_count),
                                        p.tracks.iter().any(|t| t.id == track.id),
                                    ));
                                }
                            }
                        }

                        if targets.is_empty() {
                            let empty_msg = if self.user.is_none() {
                                tr(
                                    lang,
                                    "Sign in to sync SoundCloud playlists",
                                    "Войдите для синхронизации плейлистов SoundCloud",
                                )
                            } else if self.playlists_loading {
                                tr(
                                    lang,
                                    "Loading SoundCloud playlists...",
                                    "Загрузка плейлистов SoundCloud...",
                                )
                            } else {
                                tr(
                                    lang,
                                    "No SoundCloud playlists yet — create one below",
                                    "Плейлистов SoundCloud пока нет — создайте ниже",
                                )
                            };
                            ui.label(
                                RichText::new(empty_msg)
                                    .font(regular(12.0))
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("playlist_picker_list")
                                .max_height(220.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    for (pid, title, count, has_track) in targets {
                                        let (r, resp) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), 36.0),
                                            Sense::click(),
                                        );
                                        if ui.is_rect_visible(r) {
                                            let hov_t = ctx.animate_bool_with_time(
                                                resp.id.with("pk_h"),
                                                resp.hovered(),
                                                0.09,
                                            );
                                            let bg = if has_track {
                                                mix_color(pal.bg_elevated, pal.bg_hover, hov_t)
                                            } else {
                                                mix_color(pal.bg_base, pal.bg_hover, hov_t)
                                            };
                                            let border = if has_track {
                                                pal.border_strong
                                            } else {
                                                pal.border_subtle
                                            };
                                            let p = ui.painter();
                                            p.rect_filled(r, RADIUS_CTRL, bg);
                                            p.rect_stroke(
                                                r,
                                                RADIUS_CTRL,
                                                Stroke::new(1.0_f32, border),
                                                StrokeKind::Inside,
                                            );

                                            let right_reserve = if has_track { 76.0 } else { 56.0 };
                                            let title_clip = Rect::from_min_max(
                                                pos2(r.left() + 12.0, r.top()),
                                                pos2(
                                                    (r.right() - right_reserve).max(r.left() + 60.0),
                                                    r.bottom(),
                                                ),
                                            );
                                            widgets::paint_clipped_text(
                                                ui,
                                                title_clip,
                                                &title,
                                                regular(12.0),
                                                if has_track { pal.accent } else { TEXT_PRIMARY },
                                            );

                                            let meta_txt = format!("{count}");
                                            let p = ui.painter();
                                            let mg = p.layout_no_wrap(meta_txt, mono(11.0), TEXT_MUTED);
                                            let meta_right = if has_track {
                                                r.right() - 28.0
                                            } else {
                                                r.right() - 12.0
                                            };
                                            p.galley(
                                                pos2(
                                                    meta_right - mg.size().x,
                                                    r.center().y - mg.size().y * 0.5,
                                                ),
                                                mg,
                                                TEXT_MUTED,
                                            );

                                            if has_track {
                                                icons::draw_check(
                                                    p,
                                                    pos2(r.right() - 14.0, r.center().y),
                                                    5.0,
                                                    pal.accent,
                                                );
                                            }
                                        }
                                        if resp.clicked() {
                                            toggle_pl_id = Some(pid);
                                        }
                                    }
                                });
                        }

                        if self.user.is_some() {
                            ui.add_space(12.0);
                            let (div_r, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 1.0),
                                Sense::hover(),
                            );
                            ui.painter().line_segment(
                                [
                                    pos2(div_r.left(), div_r.center().y),
                                    pos2(div_r.right(), div_r.center().y),
                                ],
                                Stroke::new(1.0_f32, pal.border_subtle),
                            );
                            ui.add_space(12.0);

                            // Quick inline create cloud SoundCloud playlist & add track
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let input_w = (ui.available_width() - 96.0).max(120.0);
                                let resp = widgets::styled_text_input(
                                    ui,
                                    "picker_new_playlist_input",
                                    &mut self.playlist_picker_new_name,
                                    tr(
                                        lang,
                                        "New SoundCloud playlist",
                                        "Новый плейлист SoundCloud",
                                    ),
                                    input_w,
                                    32.0,
                                    false,
                                    None,
                                    false,
                                    pal,
                                );
                                let enter = resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if widgets::ui_button(
                                    ui,
                                    tr(lang, "Create", "Создать"),
                                    true,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                    || enter
                                {
                                    create_and_add = Some(self.playlist_picker_new_name.clone());
                                }
                            });
                        }
                    });
            });

        if let Some(pid) = toggle_pl_id {
            self.toggle_track_in_any_playlist(pid, track.clone());
        }
        if let Some(name) = create_and_add {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                self.create_cloud_playlist(trimmed, false, vec![track]);
                self.playlist_picker_new_name.clear();
                self.playlist_picker_track = None;
                return;
            }
        }
        if close_picker {
            self.playlist_picker_track = None;
            return;
        }
        if !self.playlist_picker_opened_this_frame && ctx.input(|i| i.pointer.primary_clicked()) {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                if !area_resp.response.rect.contains(pos) {
                    self.playlist_picker_track = None;
                }
            }
        }
    }
}

impl NativeApp for RustCloudApp {
    fn update(&mut self, ctx: &egui::Context, window: &Window) {
        self.last_time = ctx.input(|i| i.time);
        self.playlist_picker_opened_this_frame = false;
        self.artwork.drain_ready(ctx);
        self.drain_events();
        self.audio_snap = self.audio.snapshot();
        self.handle_shortcuts(ctx);

        let pal = self.resolve_live_palette(ctx);

        // Expire status notice after 3.5s.
        if let Some(ref n) = self.notice {
            if self.last_time - n.created_at > 3.5 {
                self.notice = None;
            }
        }

        // Adaptive low-CPU repaint cadence while playing/buffering (0 repaints when paused & idle).
        if self.audio_snap.is_playing || self.is_buffering || self.notice.is_some() {
            let focused = window.has_focus();
            let interval_ms = if focused || self.is_buffering {
                200
            } else if self.lyrics_open {
                280
            } else {
                500
            };
            ctx.request_repaint_after(Duration::from_millis(interval_ms));
        }

        self.show_titlebar(ctx, window, &pal);

        // Bottom sharp player bar.
        let bar_action = egui::TopBottomPanel::bottom("player_bar")
            .exact_height(PLAYER_BAR_HEIGHT)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                Self::paint_panel_bg(ui, pal.bg_panel_player);
                let current = self.playing_track.as_ref();
                let loading = self.pending_load.as_ref().map(|p| &p.track);
                let eq_active = self.audio.eq_active();
                let is_downloading = current.is_some_and(|t| self.is_track_downloading(t.id));
                player_bar::show_player_bar(
                    ui,
                    ctx,
                    &mut self.artwork,
                    current,
                    loading,
                    self.audio_snap.is_playing,
                    self.is_buffering,
                    self.audio_snap.position_secs,
                    self.audio_snap.duration_secs,
                    self.stream_quality,
                    self.shuffle,
                    self.repeat,
                    self.cfg.volume,
                    self.muted,
                    self.lyrics_open,
                    self.eq_open,
                    eq_active,
                    self.user.is_some(),
                    is_downloading,
                    &mut self.scrub_secs,
                    self.cfg.language,
                    &pal,
                )
            })
            .inner;

        if bar_action.toggle_play {
            self.toggle_play_pause();
        }
        if bar_action.next {
            self.play_next(false);
        }
        if bar_action.prev {
            self.play_prev();
        }
        if bar_action.toggle_shuffle {
            self.shuffle = !self.shuffle;
            self.sync_headless();
        }
        if bar_action.cycle_repeat {
            self.repeat = self.repeat.next();
            self.sync_headless();
        }
        if let Some(secs) = bar_action.seek_to {
            self.seek_to(secs);
        }
        if bar_action.toggle_like {
            if let Some((id, liked)) = self.current_track().map(|t| (t.id, t.liked)) {
                self.toggle_like(id, !liked);
            }
        }
        if bar_action.download {
            if let Some(track) = self.current_track().cloned() {
                self.prompt_download_track(track);
            }
        }
        if bar_action.copy_link {
            if let Some(url) = self.current_track().and_then(|t| t.share_url()) {
                self.copy_link(ctx, &url);
            }
        }
        if bar_action.add_to_playlist {
            if let Some(track) = self.current_track().cloned() {
                self.open_playlist_picker(track);
            }
        }
        if let Some(aid) = bar_action.open_artist {
            self.open_artist(aid);
        }
        if bar_action.toggle_lyrics {
            self.toggle_lyrics_panel();
        }
        if bar_action.toggle_eq {
            self.eq_open = !self.eq_open;
        }
        if let Some(v) = bar_action.set_volume {
            self.set_volume(v, bar_action.commit_volume);
        } else if bar_action.commit_volume {
            self.save_config();
        }
        if bar_action.toggle_mute {
            self.toggle_mute();
        }

        self.show_sidebar(ctx, &pal);

        // Right collapsible Lyrics panel.
        if self.lyrics_open {
            let lyr_out = egui::SidePanel::right("lyrics_panel")
                .exact_width(336.0)
                .resizable(false)
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    Self::paint_panel_bg(ui, pal.bg_panel_base);
                    let rect = ui.max_rect();
                    ui.painter().line_segment(
                        [
                            pos2(rect.left(), rect.top()),
                            pos2(rect.left(), rect.bottom()),
                        ],
                        Stroke::new(1.0_f32, pal.border_subtle),
                    );
                    let cur = self.playing_track.as_ref();
                    lyrics_panel::show_lyrics_panel(
                        ui,
                        cur,
                        self.audio_snap.position_secs,
                        &self.lyrics_state,
                        &mut self.lyrics_edit_open,
                        &mut self.lyrics_manual_artist,
                        &mut self.lyrics_manual_title,
                        &mut self.lyrics_last_scrolled,
                        self.cfg.language,
                        &pal,
                    )
                })
                .inner;

            if lyr_out.close_panel {
                self.toggle_lyrics_panel();
            }
            if let Some(secs) = lyr_out.seek_to_secs {
                self.seek_to(secs);
            }
            if let Some((artist, title)) = lyr_out.manual_search {
                self.lyrics_manual_artist = artist;
                self.lyrics_manual_title = title;
                self.request_lyrics_for_current(true);
            }
        }

        // Main center content area.
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                Self::paint_panel_bg(ui, pal.bg_panel_base);
                match self.nav_tab {
                    NavTab::ForYou => views::show_recommendations(self, ui, ctx, &pal),
                    NavTab::Search => views::show_search(self, ui, ctx, &pal),
                    NavTab::Following => views::show_following(self, ui, ctx, &pal),
                    NavTab::Likes => views::show_likes(self, ui, ctx, &pal),
                    NavTab::Playlists => views::show_playlists(self, ui, ctx, &pal),
                    NavTab::Queue => views::show_queue(self, ui, ctx, &pal),
                    NavTab::Settings => views::show_settings(self, ui, &pal),
                    NavTab::Profile => profile_view::show_profile(self, ui, ctx, &pal),
                }
            });

        // Quick-access Equalizer popover above the player bar.
        self.show_eq_popover(ctx, &pal);

        // Quick-access "Add to playlist" picker popover.
        self.show_playlist_picker_popover(ctx, &pal);

        // Frameless 8-way resize hit borders (must run after widgets so cursor wins at edges).
        Self::handle_resize_edges(ctx, window);

        let want_winit_blur = self.backdrop_mode == WindowBackdropMode::FrostedBlur;
        if self.last_winit_blur != want_winit_blur {
            #[cfg(not(target_os = "windows"))]
            window.set_blur(want_winit_blur);
            self.last_winit_blur = want_winit_blur;
        }

        // Crisp 1px outer border framing the frameless black window against dark desktops.
        let screen = ctx.content_rect();
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("outer_window_frame"),
        ))
        .rect_stroke(
            screen,
            ZERO_RADIUS,
            Stroke::new(1.0_f32, pal.border_strong),
            StrokeKind::Inside,
        );

        // Minimal bottom-right status notice above player bar (with subtle 120ms entrance).
        if let Some(ref notice) = self.notice {
            let age = (self.last_time - notice.created_at).max(0.0);
            let enter_t = (age / 0.12).clamp(0.0, 1.0) as f32;
            if enter_t < 1.0 {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            let fg = match notice.kind {
                NoticeKind::Info => TEXT_PRIMARY,
                NoticeKind::Error => ERROR_RED,
            };
            let border = match notice.kind {
                NoticeKind::Info => pal.border_strong,
                NoticeKind::Error => ERROR_RED,
            };
            let rise = (1.0 - enter_t) * 6.0;
            let (anchor, offset) = if self.eq_open {
                (
                    egui::Align2::LEFT_BOTTOM,
                    vec2(240.0, -(PLAYER_BAR_HEIGHT + 12.0) + rise),
                )
            } else {
                (
                    egui::Align2::RIGHT_BOTTOM,
                    vec2(-16.0, -(PLAYER_BAR_HEIGHT + 12.0) + rise),
                )
            };
            egui::Area::new(egui::Id::new("status_notice"))
                .order(egui::Order::Foreground)
                .anchor(anchor, offset)
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(pal.bg_popover)
                        .corner_radius(RADIUS_CTRL)
                        .stroke(Stroke::new(1.0_f32, border))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&notice.text).font(regular(12.0)).color(fg));
                        });
                });
        }
    }

    fn take_hide_request(&mut self) -> bool {
        let req = self.hide_requested;
        self.hide_requested = false;
        req
    }

    fn should_close_to_tray(&self) -> bool {
        self.cfg.close_to_tray
    }

    fn explicit_quit_requested(&self) -> bool {
        self.explicit_quit || self.tray.as_ref().is_some_and(|t| t.quit_requested())
    }

    fn on_hide_to_tray(&mut self, _ctx: &egui::Context, _window: &Window) {
        self.artwork.release_gpu_textures();
        if let Some(ref tray) = self.tray {
            tray.hide_now();
        }
    }

    fn on_restore_from_tray(&mut self) {
        if let Some(ref tray) = self.tray {
            tray.mark_shown();
        }
        self.system_transparency_enabled = is_system_transparency_enabled();
        self.backdrop_mode = resolve_effective_backdrop_mode(
            self.cfg.window_opacity,
            self.cfg.backdrop_blur,
            self.system_transparency_enabled,
        );
        if let Some(hwnd) = self.window_hwnd {
            if self.backdrop_mode != WindowBackdropMode::Opaque {
                set_window_backdrop_mode(hwnd, self.backdrop_mode);
            }
        }
    }

    fn on_focus_gained(&mut self) {
        self.sync_backdrop_mode();
    }

    fn on_exit(&mut self) {
        self.save_config();
        self.audio.stop();
    }
}
