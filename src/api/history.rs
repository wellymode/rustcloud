//! SoundCloud cloud listening history & playback telemetry synchronization.
//!
//! Mirrors SoundCloud's native web player (`api-v2.soundcloud.com`) using only the user's
//! `oauth_token` (zero extra cookies, zero polling timers):
//!
//! 1. `POST /me?client_id=...&app_version=...&app_locale=en` (SoundCloud EventGateway):
//!    - `audio_performance` (`v1.27.47`, `type: "play"`)
//!    - `audio` (`v1.27.47`, `action: "play"` with `track_authorization`, `track`, `track_owner`)
//!    - `audio` (`v1.27.47`, `action: "pause"` with final `playhead_position` on pause/skip/finish)
//!    Registers individual plays in `/me/play-history/tracks`, increments play counts, and feeds
//!    SoundCloud's personalized recommendation engine (`Mixed for you`, `Daily Drops`, etc.).
//! 2. `POST /me/play-history?client_id=...&app_version=...&app_locale=en`:
//!    - `{ "track_urn": "soundcloud:tracks:<id>", "context_urn": "<optional>" }`
//!    Updates `/me/play-history/contexts` ("Get back to it" shelf) and cloud listening history.
//! 3. `DELETE /me/play-history?client_id=...&app_version=...&app_locale=en`:
//!    - Clears cloud listening history on SoundCloud.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::api::catalog::RawUserDto;
use crate::api::stream::{rank_transcodings_for_telemetry, Transcoding};
use crate::api::{SoundCloudClient, SC_API_V2};
use crate::models::{ProfileTab, RecommendedPlaylistSource, Track};

const EVENT_GATEWAY_CLIENT_APP_ID: u64 = 46941;
const EVENT_VERSION_AUDIO: &str = "v1.27.47";
const DEFAULT_MEDIA_HOST_HLS: &str = "cf-hls-media.sndcdn.com";
const DEFAULT_MEDIA_HOST_PROG: &str = "cf-media.sndcdn.com";
const DEFAULT_PAGE_URL: &str = "https://soundcloud.com/discover";

static PRNG_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_u64_entropy() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let seq = PRNG_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    let mut x = nanos ^ (seq.wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ (pid << 32);
    // SplitMix64 finalizer
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Generates a SoundCloud-format `anonymous_id` (`NNNNNN-NNNNNN-NNNNNN-NNNNNN`).
pub(crate) fn generate_anonymous_id() -> String {
    let a = next_u64_entropy() % 1_000_000;
    let b = next_u64_entropy() % 1_000_000;
    let c = next_u64_entropy() % 1_000_000;
    let d = next_u64_entropy() % 1_000_000;
    format!("{a:06}-{b:06}-{c:06}-{d:06}")
}

/// Generates an uppercase RFC 4122 UUID v4 string matching SoundCloud's `StoringSessionProvider`.
pub(crate) fn generate_uuid_v4_upper() -> String {
    let hi = next_u64_entropy();
    let lo = next_u64_entropy();
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&hi.to_be_bytes());
    bytes[8..].copy_from_slice(&lo.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5],
        bytes[6], bytes[7],
        bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

pub(crate) fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Converts Unix epoch milliseconds into an ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SS.mmmZ`)
/// using Howard Hinnant's civil-from-days algorithm (zero external datetime dependencies).
pub(crate) fn format_iso8601_utc(epoch_ms: u64) -> String {
    let total_secs = epoch_ms / 1000;
    let millis = epoch_ms % 1000;
    let secs_of_day = total_secs % 86_400;
    let days = (total_secs / 86_400) as i64;

    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// How playback of a track was initiated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayTrigger {
    #[default]
    Manual,
    Auto,
    Repeat,
}

impl PlayTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Auto => "auto",
            Self::Repeat => "repeat",
        }
    }
}

/// Listening context passed to SoundCloud's `/me/play-history` and EventGateway so
/// "Get back to it" (`/me/play-history/contexts`) and recommendations stay fully synced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayContext {
    pub context_urn: Option<String>,
    pub in_playlist: Option<String>,
    pub playlist_position: Option<usize>,
    pub source: &'static str,
    pub trigger: PlayTrigger,
}

impl Default for PlayContext {
    fn default() -> Self {
        Self {
            context_urn: None,
            in_playlist: None,
            playlist_position: None,
            source: "search",
            trigger: PlayTrigger::Manual,
        }
    }
}

impl PlayContext {
    pub fn search() -> Self {
        Self {
            source: "search",
            ..Self::default()
        }
    }

    pub fn likes() -> Self {
        Self {
            source: "likes",
            ..Self::default()
        }
    }

    pub fn following() -> Self {
        Self {
            source: "stream",
            ..Self::default()
        }
    }

    pub fn history() -> Self {
        Self {
            source: "history",
            ..Self::default()
        }
    }

    pub fn homepage() -> Self {
        Self {
            source: "homepage",
            ..Self::default()
        }
    }

    pub fn playlist(playlist_id: u64) -> Self {
        let urn = format!("soundcloud:playlists:{playlist_id}");
        Self {
            context_urn: Some(urn.clone()),
            in_playlist: Some(urn),
            playlist_position: None,
            source: "playlist",
            trigger: PlayTrigger::Manual,
        }
    }

    pub fn recommended_playlist(playlist_id: u64, source: &RecommendedPlaylistSource) -> Self {
        match source {
            RecommendedPlaylistSource::SoundCloudPlaylist => Self::playlist(playlist_id),
            RecommendedPlaylistSource::SystemPlaylist { urn } => Self {
                context_urn: Some(urn.clone()),
                in_playlist: None,
                playlist_position: None,
                source: "system-playlist",
                trigger: PlayTrigger::Manual,
            },
            RecommendedPlaylistSource::TrackSeededMix { .. } => Self {
                context_urn: None,
                in_playlist: None,
                playlist_position: None,
                source: "homepage",
                trigger: PlayTrigger::Manual,
            },
        }
    }

    pub fn artist_profile(user_id: u64, tab: ProfileTab) -> Self {
        let source = match tab {
            ProfileTab::Popular | ProfileTab::Tracks => "user-tracks",
            ProfileTab::Reposts => "user-reposts",
            ProfileTab::Likes => "user-likes",
            ProfileTab::Playlists => "user-profile",
        };
        Self {
            context_urn: Some(format!("soundcloud:users:{user_id}")),
            in_playlist: None,
            playlist_position: None,
            source,
            trigger: PlayTrigger::Manual,
        }
    }

    pub fn for_position(&self, position: usize, trigger: PlayTrigger) -> Self {
        let mut cloned = self.clone();
        if cloned.in_playlist.is_some() || cloned.source == "system-playlist" {
            cloned.playlist_position = Some(position);
        } else {
            cloned.playlist_position = None;
        }
        cloned.trigger = trigger;
        cloned
    }
}

/// Compact per-track playback telemetry captured either from live stream resolution
/// (zero extra network requests) or hydrated on demand for cached files.
#[derive(Debug, Clone)]
pub struct TrackPlaybackMeta {
    pub track_id: u64,
    pub track_urn: String,
    pub track_owner_urn: Option<String>,
    pub track_authorization: Option<String>,
    pub duration_ms: u64,
    pub policy: Option<String>,
    pub monetization_model: Option<String>,
    pub preset: Option<String>,
    pub quality: Option<String>,
    pub protocol: Option<String>,
    pub media_host: Option<String>,
    pub startup_latency_ms: u64,
}

impl TrackPlaybackMeta {
    pub fn from_track(track: &Track) -> Self {
        let track_urn = if track.urn.trim().is_empty() {
            format!("soundcloud:tracks:{}", track.id)
        } else {
            track.urn.clone()
        };
        let track_owner_urn = track
            .artist_urn
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| track.artist_id.map(|id| format!("soundcloud:users:{id}")));

        Self {
            track_id: track.id,
            track_urn,
            track_owner_urn,
            track_authorization: track
                .track_authorization
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            duration_ms: track.duration_ms,
            policy: None,
            monetization_model: None,
            preset: None,
            quality: None,
            protocol: None,
            media_host: None,
            startup_latency_ms: 280,
        }
    }

    pub fn needs_remote_hydration(&self) -> bool {
        self.track_authorization.is_none()
            || self.track_owner_urn.is_none()
            || self.preset.is_none()
            || self.protocol.is_none()
    }

    pub fn merge_fresh(&mut self, fresh: &TrackPlaybackMeta) {
        if fresh.track_id != self.track_id {
            return;
        }
        if !fresh.track_urn.is_empty() {
            self.track_urn = fresh.track_urn.clone();
        }
        if fresh.track_owner_urn.is_some() {
            self.track_owner_urn = fresh.track_owner_urn.clone();
        }
        if fresh.track_authorization.is_some() {
            self.track_authorization = fresh.track_authorization.clone();
        }
        if fresh.duration_ms > 0 {
            self.duration_ms = fresh.duration_ms;
        }
        if fresh.policy.is_some() {
            self.policy = fresh.policy.clone();
        }
        if fresh.monetization_model.is_some() {
            self.monetization_model = fresh.monetization_model.clone();
        }
        if fresh.preset.is_some() {
            self.preset = fresh.preset.clone();
        }
        if fresh.quality.is_some() {
            self.quality = fresh.quality.clone();
        }
        if fresh.protocol.is_some() {
            self.protocol = fresh.protocol.clone();
        }
        if fresh.media_host.is_some() {
            self.media_host = fresh.media_host.clone();
        }
        if fresh.startup_latency_ms > 0 {
            self.startup_latency_ms = fresh.startup_latency_ms;
        }
    }

    fn effective_protocol(&self) -> &str {
        self.protocol
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("hls")
    }

    fn effective_player_type(&self) -> &'static str {
        match self.effective_protocol() {
            "progressive" | "http" => "HTML5Audio",
            _ => "MaestroHLSMSE",
        }
    }

    fn effective_media_host(&self) -> &str {
        if let Some(ref host) = self.media_host {
            if !host.is_empty() {
                return host.as_str();
            }
        }
        match self.effective_protocol() {
            "progressive" | "http" => DEFAULT_MEDIA_HOST_PROG,
            _ => DEFAULT_MEDIA_HOST_HLS,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct EventSessionContext {
    pub auth_token: String,
    pub user_urn: String,
    pub anonymous_id: String,
    pub session_id: String,
    pub analytics_id: Option<String>,
    pub app_version: String,
}

fn insert_common_event_attrs(
    payload: &mut Map<String, Value>,
    session: &EventSessionContext,
    ts_ms: u64,
) {
    payload.insert("anonymous_id".to_string(), json!(session.anonymous_id));
    payload.insert("client_id".to_string(), json!(EVENT_GATEWAY_CLIENT_APP_ID));
    payload.insert("ts".to_string(), json!(ts_ms));
    payload.insert("url".to_string(), json!(DEFAULT_PAGE_URL));
    payload.insert("session_id".to_string(), json!(session.session_id));
    if let Some(ref aid) = session.analytics_id {
        if !aid.is_empty() {
            payload.insert("analytics_id".to_string(), json!(aid));
        }
    }
    if !session.app_version.is_empty() {
        payload.insert("app_version".to_string(), json!(session.app_version));
    }
    payload.insert("user".to_string(), json!(session.user_urn));
}

fn build_audio_payload(
    meta: &TrackPlaybackMeta,
    ctx: &PlayContext,
    session: &EventSessionContext,
    action: &str,
    playhead_ms: u64,
    pause_reason: Option<&str>,
    ts_ms: u64,
) -> Value {
    let mut p = Map::new();
    p.insert("action".to_string(), json!(action));
    p.insert("app_state".to_string(), json!("foreground"));
    p.insert("player_type".to_string(), json!(meta.effective_player_type()));
    p.insert("protocol".to_string(), json!(meta.effective_protocol()));
    p.insert("playhead_position".to_string(), json!(playhead_ms));
    p.insert("track".to_string(), json!(meta.track_urn));
    p.insert("trigger".to_string(), json!(ctx.trigger.as_str()));

    if meta.duration_ms > 0 {
        p.insert("track_length".to_string(), json!(meta.duration_ms));
    }
    if let Some(ref owner) = meta.track_owner_urn {
        p.insert("track_owner".to_string(), json!(owner));
    }
    if action == "play" {
        if let Some(ref auth) = meta.track_authorization {
            p.insert("track_authorization".to_string(), json!(auth));
        }
    }
    if let Some(reason) = pause_reason {
        p.insert("pause_reason".to_string(), json!(reason));
    }
    if let Some(ref preset) = meta.preset {
        p.insert("preset".to_string(), json!(preset));
    }
    if let Some(ref quality) = meta.quality {
        p.insert("quality".to_string(), json!(quality));
    }
    if let Some(ref policy) = meta.policy {
        p.insert("policy".to_string(), json!(policy));
    }
    if let Some(ref model) = meta.monetization_model {
        p.insert("monetization_model".to_string(), json!(model));
    }
    if let Some(ref in_pl) = ctx.in_playlist {
        p.insert("in_playlist".to_string(), json!(in_pl));
    }
    if let Some(pos) = ctx.playlist_position {
        p.insert("playlist_position".to_string(), json!(pos));
    }
    if !ctx.source.is_empty() {
        p.insert("source".to_string(), json!(ctx.source));
    }

    insert_common_event_attrs(&mut p, session, ts_ms);
    Value::Object(p)
}

/// Builds SoundCloud's EventGateway `POST /me` payload for starting track playback
/// (`audio_performance` + `audio` `action: "play"`).
pub(crate) fn build_play_events_payload(
    meta: &TrackPlaybackMeta,
    ctx: &PlayContext,
    session: &EventSessionContext,
    ts_ms: u64,
) -> Value {
    let mut perf = Map::new();
    perf.insert("type".to_string(), json!("play"));
    perf.insert(
        "latency".to_string(),
        json!(meta.startup_latency_ms.clamp(50, 5000)),
    );
    perf.insert("protocol".to_string(), json!(meta.effective_protocol()));
    perf.insert(
        "player_type".to_string(),
        json!(meta.effective_player_type()),
    );
    perf.insert("host".to_string(), json!(meta.effective_media_host()));
    perf.insert("preloaded".to_string(), json!("no"));
    perf.insert("app_state".to_string(), json!("foreground"));
    perf.insert("track_urn".to_string(), json!(meta.track_urn));
    perf.insert("entity_type".to_string(), json!("soundcloud"));
    if let Some(ref preset) = meta.preset {
        perf.insert("preset".to_string(), json!(preset));
    }
    if let Some(ref quality) = meta.quality {
        perf.insert("quality".to_string(), json!(quality));
    }
    insert_common_event_attrs(&mut perf, session, ts_ms);

    let audio_payload = build_audio_payload(meta, ctx, session, "play", 0, None, ts_ms);

    json!({
        "events": [
            {
                "event": "audio_performance",
                "version": EVENT_VERSION_AUDIO,
                "payload": Value::Object(perf),
            },
            {
                "event": "audio",
                "version": EVENT_VERSION_AUDIO,
                "payload": audio_payload,
            }
        ],
        "sent_at": format_iso8601_utc(ts_ms),
        "auth_token": session.auth_token,
    })
}

/// Builds SoundCloud's EventGateway `POST /me` payload for pausing or finishing a track.
pub(crate) fn build_pause_event_payload(
    meta: &TrackPlaybackMeta,
    ctx: &PlayContext,
    session: &EventSessionContext,
    playhead_ms: u64,
    pause_reason: Option<&str>,
    ts_ms: u64,
) -> Value {
    let audio_payload =
        build_audio_payload(meta, ctx, session, "pause", playhead_ms, pause_reason, ts_ms);
    json!({
        "events": [
            {
                "event": "audio",
                "version": EVENT_VERSION_AUDIO,
                "payload": audio_payload,
            }
        ],
        "sent_at": format_iso8601_utc(ts_ms),
        "auth_token": session.auth_token,
    })
}

/// Builds the JSON payload for `POST /me/play-history`.
pub(crate) fn build_play_history_body(track_urn: &str, context_urn: Option<&str>) -> Value {
    let mut obj = Map::new();
    obj.insert("track_urn".to_string(), json!(track_urn));
    if let Some(ctx) = context_urn.map(str::trim).filter(|s| !s.is_empty()) {
        obj.insert("context_urn".to_string(), json!(ctx));
    }
    Value::Object(obj)
}

#[derive(Debug, Deserialize)]
struct TelemetryTrackMediaDto {
    transcodings: Option<Vec<Transcoding>>,
}

#[derive(Debug, Deserialize)]
struct TelemetryTrackDto {
    id: u64,
    urn: Option<String>,
    duration: Option<u64>,
    full_duration: Option<u64>,
    policy: Option<String>,
    monetization_model: Option<String>,
    track_authorization: Option<String>,
    user: Option<RawUserDto>,
    media: Option<TelemetryTrackMediaDto>,
}

impl SoundCloudClient {
    async fn resolve_event_session(&self) -> Result<EventSessionContext, String> {
        let auth_token = match self.oauth_token_value().await {
            Some(tok) => tok,
            None => self
                .web_discover_token_value()
                .await
                .ok_or_else(|| "Missing oauth_token".to_string())?,
        };
        let user_id = match self.current_user_id().await {
            Some(id) => id,
            None => self.verify_token_and_fetch_me().await?.id,
        };
        let anonymous_id = self.current_anonymous_id().await;
        let session_id = self.current_session_id().await;
        let analytics_id = self.current_analytics_id().await;
        let app_version = self.current_app_version().await;
        Ok(EventSessionContext {
            auth_token,
            user_urn: format!("soundcloud:users:{user_id}"),
            anonymous_id,
            session_id,
            analytics_id,
            app_version,
        })
    }

    /// Lightweight zero-audio-byte play report for OAuth 2.1 gateway sessions when playing
    /// from local cache: sends `GET /tracks/soundcloud%3Atracks%3A{id}/stream?quality=sq`
    /// with `no_redirect_http`, stopping immediately at the `302` redirect so SoundCloud still
    /// logs the play toward the user's Listening History & recommendations.
    async fn report_oauth_gateway_play(&self, track_id: u64) {
        let Some(sid) = self.current_oauth_session_id().await else {
            return;
        };
        for host in self.active_oauth_hosts().await {
            let endpoint = format!(
                "{host}/tracks/soundcloud%3Atracks%3A{track_id}/stream?quality=sq"
            );
            if let Ok(resp) = self
                .no_redirect_http_ref()
                .get(&endpoint)
                .header("x-session-id", &sid)
                .timeout(std::time::Duration::from_secs(6))
                .send()
                .await
            {
                if resp.status().is_redirection() || resp.status().is_success() {
                    break;
                }
            }
        }
    }

    /// Fetches fresh `track_authorization`, `track_owner`, and transcoding metadata for
    /// cached tracks that bypassed `stream_track_from_offset`.
    pub async fn fetch_track_playback_meta(
        &self,
        track_id: u64,
        prefer_hq: bool,
    ) -> Result<TrackPlaybackMeta, String> {
        let url = format!("{SC_API_V2}/tracks/{track_id}?access=playable,preview,blocked");
        let dto: TelemetryTrackDto = self.api_request_json(Method::GET, &url).await?;
        let track_urn = dto
            .urn
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("soundcloud:tracks:{}", dto.id));
        let track_owner_urn = dto.user.as_ref().and_then(|u| {
            u.urn
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| u.id.map(|id| format!("soundcloud:users:{id}")))
        });
        let transcodings = dto
            .media
            .and_then(|m| m.transcodings)
            .unwrap_or_default();
        let best = rank_transcodings_for_telemetry(&transcodings, prefer_hq);
        let protocol = best
            .and_then(|t| t.format.as_ref())
            .and_then(|f| f.protocol.clone());
        let preset = best.and_then(|t| t.preset.clone());
        let quality = best.and_then(|t| t.quality.clone());
        let duration_ms = dto
            .full_duration
            .filter(|&d| d > 0)
            .or(dto.duration)
            .unwrap_or(0);

        Ok(TrackPlaybackMeta {
            track_id: dto.id,
            track_urn,
            track_owner_urn,
            track_authorization: dto
                .track_authorization
                .filter(|s| !s.trim().is_empty()),
            duration_ms,
            policy: dto.policy,
            monetization_model: dto.monetization_model,
            preset,
            quality,
            protocol,
            media_host: None,
            startup_latency_ms: 120,
        })
    }

    /// Syncs a started track play to SoundCloud's cloud listening history:
    /// 1. Sends EventGateway `audio_performance` + `audio` (`action: "play"`) to `POST /me`
    ///    so SoundCloud registers the track in `/me/play-history/tracks`, play counts, and recommendations.
    /// 2. Sends `{ track_urn, context_urn? }` to `POST /me/play-history` so SoundCloud updates
    ///    `/me/play-history/contexts` ("Get back to it") and cloud play history.
    pub async fn record_play_to_cloud(
        &self,
        initial_meta: &TrackPlaybackMeta,
        ctx: &PlayContext,
        prefer_hq: bool,
    ) -> Result<TrackPlaybackMeta, String> {
        if initial_meta.track_id == 0 {
            return Ok(initial_meta.clone());
        }
        let has_web_tok =
            self.has_direct_token().await || self.has_web_discover_token().await;
        if !has_web_tok {
            if self.has_oauth_session().await {
                self.report_oauth_gateway_play(initial_meta.track_id).await;
            }
            return Ok(initial_meta.clone());
        }

        let mut meta = initial_meta.clone();
        if meta.needs_remote_hydration() {
            if let Ok(fresh) = self
                .fetch_track_playback_meta(meta.track_id, prefer_hq)
                .await
            {
                meta.merge_fresh(&fresh);
            }
        }

        let session = self.resolve_event_session().await?;
        let ts_ms = current_epoch_ms();
        let app_ver = &session.app_version;

        // Step 1: Register play event on SoundCloud EventGateway (`POST /me`).
        let eg_url = format!("{SC_API_V2}/me?app_version={app_ver}&app_locale=en");
        let eg_payload = build_play_events_payload(&meta, ctx, &session, ts_ms);
        let eg_res = match serde_json::to_string(&eg_payload) {
            Ok(body) => self.api_post_text_empty(&eg_url, &body, false).await,
            Err(e) => Err(format!("Failed to serialize play event: {e}")),
        };

        // Step 2: Append track + optional context to `/me/play-history` when direct token is active.
        let history_res = if self.has_direct_token().await {
            let history_url =
                format!("{SC_API_V2}/me/play-history?app_version={app_ver}&app_locale=en");
            let history_body =
                build_play_history_body(&meta.track_urn, ctx.context_urn.as_deref());
            self.api_post_json_empty(&history_url, &history_body).await
        } else {
            Ok(())
        };

        match (eg_res, history_res) {
            (Ok(()), Ok(())) | (Ok(()), Err(_)) | (Err(_), Ok(())) => Ok(meta),
            (Err(e1), Err(e2)) => Err(format!("eventgateway: {e1}; play-history: {e2}")),
        }
    }

    /// Reports pause / track-switch / completion playhead position to SoundCloud EventGateway
    /// so SoundCloud's recommendation engine knows how much of the track was listened to.
    pub async fn record_pause_to_cloud(
        &self,
        meta: &TrackPlaybackMeta,
        ctx: &PlayContext,
        playhead_ms: u64,
        pause_reason: Option<&str>,
    ) -> Result<(), String> {
        let has_web_tok =
            self.has_direct_token().await || self.has_web_discover_token().await;
        if !has_web_tok || meta.track_id == 0 {
            return Ok(());
        }
        let session = self.resolve_event_session().await?;
        let ts_ms = current_epoch_ms();
        let eg_url = format!(
            "{SC_API_V2}/me?app_version={}&app_locale=en",
            session.app_version
        );
        let payload =
            build_pause_event_payload(meta, ctx, &session, playhead_ms, pause_reason, ts_ms);
        let body = serde_json::to_string(&payload)
            .map_err(|e| format!("Failed to serialize pause event: {e}"))?;
        self.api_post_text_empty(&eg_url, &body, false).await
    }

    /// Clears the authenticated user's cloud listening history on SoundCloud (`DELETE /me/play-history`).
    pub async fn clear_play_history(&self) -> Result<(), String> {
        if !self.has_direct_token().await {
            return Err("Sign in to clear SoundCloud listening history".to_string());
        }
        let app_ver = self.current_app_version().await;
        let url = format!("{SC_API_V2}/me/play-history?app_version={app_ver}&app_locale=en");
        self.api_send_empty(Method::DELETE, &url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_meta() -> TrackPlaybackMeta {
        TrackPlaybackMeta {
            track_id: 987_654_321,
            track_urn: "soundcloud:tracks:987654321".to_string(),
            track_owner_urn: Some("soundcloud:users:112233".to_string()),
            track_authorization: Some("eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9.auth".to_string()),
            duration_ms: 215_000,
            policy: Some("ALLOW".to_string()),
            monetization_model: Some("NOT_APPLICABLE".to_string()),
            preset: Some("aac_160k".to_string()),
            quality: Some("sq".to_string()),
            protocol: Some("hls".to_string()),
            media_host: Some("cf-hls-media.sndcdn.com".to_string()),
            startup_latency_ms: 320,
        }
    }

    fn sample_session() -> EventSessionContext {
        EventSessionContext {
            auth_token: "2-111111-222222-testToken".to_string(),
            user_urn: "soundcloud:users:42".to_string(),
            anonymous_id: "123456-234567-345678-456789".to_string(),
            session_id: "550E8400-E29B-41D4-A716-446655440000".to_string(),
            analytics_id: Some("01G65BHWWBQJ6P9QQ726X2WBSX".to_string()),
            app_version: "1797597402".to_string(),
        }
    }

    #[test]
    fn formats_iso8601_utc_timestamps_accurately() {
        assert_eq!(format_iso8601_utc(0), "1970-01-01T00:00:00.000Z");
        // 2024-02-29T12:34:56.789Z (leap day)
        assert_eq!(
            format_iso8601_utc(1_709_210_096_789),
            "2024-02-29T12:34:56.789Z"
        );
    }

    #[test]
    fn generates_valid_anonymous_id_and_uppercase_uuid_v4() {
        let anon = generate_anonymous_id();
        let parts: Vec<&str> = anon.split('-').collect();
        assert_eq!(parts.len(), 4);
        assert!(parts
            .iter()
            .all(|p| p.len() == 6 && p.bytes().all(|b| b.is_ascii_digit())));

        let uuid = generate_uuid_v4_upper();
        let segs: Vec<&str> = uuid.split('-').collect();
        assert_eq!(segs.len(), 5);
        assert_eq!(segs[0].len(), 8);
        assert_eq!(segs[1].len(), 4);
        assert_eq!(segs[2].len(), 4);
        assert_eq!(segs[3].len(), 4);
        assert_eq!(segs[4].len(), 12);
        assert!(segs[2].starts_with('4'));
        assert!(matches!(
            segs[3].as_bytes()[0],
            b'8' | b'9' | b'A' | b'B'
        ));
    }

    #[test]
    fn builds_eventgateway_play_and_pause_payloads_matching_soundcloud_schema() {
        let meta = sample_meta();
        let ctx = PlayContext::playlist(555).for_position(3, PlayTrigger::Manual);
        let session = sample_session();
        let ts = 1_709_210_096_789u64;

        let play_body = build_play_events_payload(&meta, &ctx, &session, ts);
        assert_eq!(play_body["auth_token"], "2-111111-222222-testToken");
        assert_eq!(play_body["sent_at"], "2024-02-29T12:34:56.789Z");
        let events = play_body["events"].as_array().expect("events array");
        assert_eq!(events.len(), 2);

        assert_eq!(events[0]["event"], "audio_performance");
        assert_eq!(events[0]["version"], "v1.27.47");
        assert_eq!(events[0]["payload"]["type"], "play");
        assert_eq!(events[0]["payload"]["track_urn"], "soundcloud:tracks:987654321");
        assert_eq!(events[0]["payload"]["client_id"], 46941);
        assert_eq!(events[0]["payload"]["host"], "cf-hls-media.sndcdn.com");

        assert_eq!(events[1]["event"], "audio");
        assert_eq!(events[1]["version"], "v1.27.47");
        let ap = &events[1]["payload"];
        assert_eq!(ap["action"], "play");
        assert_eq!(ap["trigger"], "manual");
        assert_eq!(ap["playhead_position"], 0);
        assert_eq!(ap["track"], "soundcloud:tracks:987654321");
        assert_eq!(ap["track_owner"], "soundcloud:users:112233");
        assert_eq!(
            ap["track_authorization"],
            "eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9.auth"
        );
        assert_eq!(ap["in_playlist"], "soundcloud:playlists:555");
        assert_eq!(ap["playlist_position"], 3);
        assert_eq!(ap["user"], "soundcloud:users:42");
        assert_eq!(ap["analytics_id"], "01G65BHWWBQJ6P9QQ726X2WBSX");
        assert_eq!(ap["client_id"], 46941);

        let pause_body = build_pause_event_payload(&meta, &ctx, &session, 94_500, Some("pause"), ts);
        let p_events = pause_body["events"].as_array().expect("pause events");
        assert_eq!(p_events.len(), 1);
        let pp = &p_events[0]["payload"];
        assert_eq!(pp["action"], "pause");
        assert_eq!(pp["playhead_position"], 94_500);
        assert_eq!(pp["pause_reason"], "pause");
        assert!(pp.get("track_authorization").is_none());
    }

    #[test]
    fn builds_play_history_body_with_and_without_context_urn() {
        let bare = build_play_history_body("soundcloud:tracks:123", None);
        assert_eq!(bare, json!({ "track_urn": "soundcloud:tracks:123" }));

        let with_ctx = build_play_history_body(
            "soundcloud:tracks:123",
            Some("soundcloud:playlists:999"),
        );
        assert_eq!(
            with_ctx,
            json!({
                "track_urn": "soundcloud:tracks:123",
                "context_urn": "soundcloud:playlists:999"
            })
        );
    }

    #[test]
    fn play_context_resolves_playlist_system_playlist_and_artist_urns() {
        let pl = PlayContext::recommended_playlist(
            77,
            &RecommendedPlaylistSource::SoundCloudPlaylist,
        )
        .for_position(2, PlayTrigger::Auto);
        assert_eq!(pl.context_urn.as_deref(), Some("soundcloud:playlists:77"));
        assert_eq!(pl.in_playlist.as_deref(), Some("soundcloud:playlists:77"));
        assert_eq!(pl.playlist_position, Some(2));
        assert_eq!(pl.trigger, PlayTrigger::Auto);

        let mix = PlayContext::recommended_playlist(
            1,
            &RecommendedPlaylistSource::SystemPlaylist {
                urn: "soundcloud:system-playlists:discovery:99".to_string(),
            },
        )
        .for_position(0, PlayTrigger::Manual);
        assert_eq!(
            mix.context_urn.as_deref(),
            Some("soundcloud:system-playlists:discovery:99")
        );
        assert_eq!(mix.in_playlist, None);
        assert_eq!(mix.playlist_position, Some(0));

        let artist = PlayContext::artist_profile(88, ProfileTab::Reposts);
        assert_eq!(artist.context_urn.as_deref(), Some("soundcloud:users:88"));
        assert_eq!(artist.source, "user-reposts");
    }
}
