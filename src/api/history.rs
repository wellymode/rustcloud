//! SoundCloud cloud listening history & playback context tracking.
//!
//! For OAuth 2.1 gateway sessions, when a track plays from local disk cache, sends a single
//! lightweight zero-audio-byte play report (`GET /tracks/soundcloud%3Atracks%3A{id}/stream?quality=sq`
//! stopping immediately at `302 Redirect`) so cached listens still register in SoundCloud
//! Listening History and feed SoundCloud's recommendation engine.

use std::time::Duration;

use crate::api::SoundCloudClient;
use crate::models::{ProfileTab, RecommendedPlaylistSource, Track};

/// How playback of a track was initiated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayTrigger {
    #[default]
    Manual,
    Auto,
    Repeat,
}

/// Listening context for active queue playback.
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

/// Compact per-track playback metadata captured from live stream resolution.
#[derive(Debug, Clone)]
#[allow(dead_code)]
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
}

impl SoundCloudClient {
    /// Lightweight zero-audio-byte play report for OAuth 2.1 gateway sessions when playing
    /// from local cache: sends `GET /tracks/soundcloud%3Atracks%3A{id}/stream?quality=sq`
    /// with `no_redirect_http`, stopping immediately at the `302` redirect so SoundCloud still
    /// logs the play toward the user's Listening History & recommendations.
    async fn report_oauth_gateway_play(&self, track_id: u64) {
        let Some(sid) = self.current_oauth_session_id().await else {
            return;
        };
        for host in self.active_oauth_hosts().await {
            let endpoint =
                format!("{host}/tracks/soundcloud%3Atracks%3A{track_id}/stream?quality=sq");
            if let Ok(resp) = self
                .no_redirect_http_ref()
                .get(&endpoint)
                .header("x-session-id", &sid)
                .timeout(Duration::from_secs(6))
                .send()
                .await
            {
                if resp.status().is_redirection() || resp.status().is_success() {
                    break;
                }
            }
        }
    }

    /// Syncs a started track play to SoundCloud via the OAuth 2.1 gateway (zero audio bytes).
    pub async fn record_play_to_cloud(
        &self,
        initial_meta: &TrackPlaybackMeta,
        _ctx: &PlayContext,
        _prefer_hq: bool,
    ) -> Result<TrackPlaybackMeta, String> {
        if initial_meta.track_id > 0 && self.has_oauth_session().await {
            self.report_oauth_gateway_play(initial_meta.track_id).await;
        }
        Ok(initial_meta.clone())
    }

    pub async fn record_pause_to_cloud(
        &self,
        _meta: &TrackPlaybackMeta,
        _ctx: &PlayContext,
        _playhead_ms: u64,
        _pause_reason: Option<&str>,
    ) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_context_resolves_playlist_system_playlist_and_artist_urns() {
        let pl = PlayContext::recommended_playlist(
            42,
            &RecommendedPlaylistSource::SoundCloudPlaylist,
        )
        .for_position(2, PlayTrigger::Manual);
        assert_eq!(pl.context_urn.as_deref(), Some("soundcloud:playlists:42"));
        assert_eq!(pl.playlist_position, Some(2));

        let sp = PlayContext::recommended_playlist(
            99,
            &RecommendedPlaylistSource::SystemPlaylist {
                urn: "soundcloud:system-playlists:discovery:1".to_string(),
            },
        )
        .for_position(0, PlayTrigger::Auto);
        assert_eq!(
            sp.context_urn.as_deref(),
            Some("soundcloud:system-playlists:discovery:1")
        );
        assert_eq!(sp.playlist_position, Some(0));

        let ar = PlayContext::artist_profile(7, ProfileTab::Reposts);
        assert_eq!(ar.context_urn.as_deref(), Some("soundcloud:users:7"));
        assert_eq!(ar.source, "user-reposts");
    }
}
