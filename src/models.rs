use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: u64,
    #[serde(default)]
    pub urn: Option<String>,
    #[serde(default)]
    pub analytics_id: Option<String>,
    pub username: String,
    pub avatar_url: Option<String>,
    pub permalink_url: Option<String>,
    pub subscription_plan: Option<String>,
    pub is_go_plus: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserProfile {
    pub id: u64,
    pub urn: String,
    pub username: String,
    pub full_name: String,
    pub description: Option<String>,
    pub city: Option<String>,
    pub country_code: Option<String>,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub permalink_url: Option<String>,
    pub followers_count: u64,
    pub followings_count: u64,
    pub track_count: u64,
    pub playlist_count: u64,
    pub likes_count: u64,
    pub verified: bool,
    pub is_following: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub id: u64,
    pub urn: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub artist_id: Option<u64>,
    #[serde(default)]
    pub artist_urn: Option<String>,
    #[serde(default)]
    pub artist_avatar_url: Option<String>,
    pub duration_ms: u64,
    pub artwork_url: Option<String>,
    pub permalink_url: Option<String>,
    pub track_authorization: Option<String>,
    pub is_go_plus: bool,
    pub liked: bool,
    #[serde(default)]
    pub created_at: Option<String>,
}

impl Track {
    /// Returns the public SoundCloud web URL for sharing/copying.
    pub fn share_url(&self) -> Option<String> {
        self.permalink_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }
}

/// Single entry in the signed-in user's Following feed (upload or repost).
#[derive(Debug, Clone)]
pub struct FeedItem {
    pub track: Track,
    pub is_repost: bool,
    pub reposter: Option<String>,
    pub reposter_id: Option<u64>,
}

/// Paginated Following feed response.
#[derive(Debug, Clone)]
pub struct FeedPage {
    pub items: Vec<FeedItem>,
    pub next_href: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FeedFilter {
    #[default]
    All,
    UploadsOnly,
    RepostsOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub id: u64,
    pub title: String,
    pub creator: String,
    #[serde(default)]
    pub creator_id: Option<u64>,
    #[serde(default)]
    pub is_album: bool,
    #[serde(default)]
    pub permalink_url: Option<String>,
    pub artwork_url: Option<String>,
    pub track_count: usize,
    pub tracks: Vec<Track>,
}

impl Playlist {
    /// Returns the SoundCloud web URL for sharing/copying.
    pub fn share_url(&self) -> Option<String> {
        self.permalink_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    /// Keeps `track_count` and cover `artwork_url` in sync after editing tracks.
    pub fn sync_derived_fields(&mut self) {
        self.track_count = self.tracks.len();
        self.artwork_url = self.tracks.iter().find_map(|t| t.artwork_url.clone());
    }

    /// Moves a track within the playlist by `delta` (`-1` up, `+1` down).
    pub fn move_track(&mut self, idx: usize, delta: isize) -> bool {
        let target = idx as isize + delta;
        if idx >= self.tracks.len() || target < 0 || (target as usize) >= self.tracks.len() {
            return false;
        }
        self.tracks.swap(idx, target as usize);
        self.sync_derived_fields();
        true
    }
}

/// Sub-view inside the personalized For You tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ForYouTab {
    #[default]
    MoreOfWhatYouLike,
    RecentlyPlayed,
}

/// How a recommended mix, album, or playlist card resolves its tracks on click/play.
#[derive(Debug, Clone)]
pub enum RecommendedPlaylistSource {
    /// Official SoundCloud system playlist (`/system-playlists/{urn}`),
    /// e.g. `soundcloud:system-playlists:personalized-tracks::...`, `discovery:...`,
    /// `artist-stations:...`, or `track-stations:...`.
    SystemPlaylist { urn: String },
    /// Regular SoundCloud playlist or album (`/playlists/{id}`).
    SoundCloudPlaylist,
    /// Personalized mix anchored on the listener's own SoundCloud tracks (resolved on click
    /// via SoundCloud's `/tracks/{seed_id}/related` consensus with seed tracks at the top).
    TrackSeededMix { seed_tracks: Vec<Track> },
}

impl RecommendedPlaylistSource {
    pub fn is_regular_soundcloud_playlist(&self) -> bool {
        matches!(self, Self::SoundCloudPlaylist)
    }
}

/// Recommended mix, playlist, or album card returned by SoundCloud Home endpoints.
#[derive(Debug, Clone)]
pub struct RecommendedPlaylist {
    pub playlist: Playlist,
    pub source: RecommendedPlaylistSource,
    pub subtitle: Option<String>,
}

/// Artist profile card returned inside a SoundCloud Home shelf.
#[derive(Debug, Clone)]
pub struct HomeArtist {
    pub id: u64,
    pub username: String,
    pub avatar_url: Option<String>,
}

/// Actionable card inside a SoundCloud Home shelf.
#[derive(Debug, Clone)]
pub enum HomeItem {
    Playlist(RecommendedPlaylist),
    Track(Track),
    Artist(HomeArtist),
}

/// Single horizontal shelf on the native SoundCloud Home screen
/// (`Get back to it`, `Mixed for <username>`, `More of what you like`, etc.).
#[derive(Debug, Clone)]
pub struct HomeShelf {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub items: Vec<HomeItem>,
}

/// On-demand native SoundCloud Home payload (exact shelves + cloud play history tracks).
#[derive(Debug, Clone, Default)]
pub struct RecommendationsData {
    pub shelves: Vec<HomeShelf>,
    pub recent_tracks: Vec<Track>,
    /// `true` when an optional secondary `web_discover_token` returned 401 and was bypassed.
    pub web_discover_token_expired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMode {
    #[default]
    Tracks,
    Artists,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProfileTab {
    #[default]
    Popular,
    Tracks,
    Reposts,
    Playlists,
    Likes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    ForYou,
    Search,
    Following,
    Likes,
    Playlists,
    Queue,
    Settings,
    Profile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamQuality {
    Hq256,
    Hq160,
    SqMp3,
    SqOpus,
    Standard,
    Preview,
}

impl StreamQuality {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Hq256 => "256K AAC",
            Self::Hq160 => "160K AAC",
            Self::SqMp3 => "128K MP3",
            Self::SqOpus => "OPUS",
            Self::Standard => "SQ",
            Self::Preview => "PREVIEW 30S",
        }
    }

    pub fn is_hq(self) -> bool {
        matches!(self, Self::Hq256 | Self::Hq160)
    }

    pub fn is_preview(self) -> bool {
        matches!(self, Self::Preview)
    }
}

#[derive(Debug, Clone)]
pub struct LyricLine {
    pub time_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct LyricsData {
    pub track_name: String,
    pub artist_name: String,
    pub synced: Vec<LyricLine>,
    pub plain: Option<String>,
    pub instrumental: bool,
}

impl LyricsData {
    pub fn is_synced(&self) -> bool {
        !self.synced.is_empty()
    }

    /// Returns index of the currently active synced lyric line for `position_secs`.
    pub fn active_line_index(&self, position_secs: f64) -> Option<usize> {
        if self.synced.is_empty() {
            return None;
        }
        // Slight 0.15s lead makes transitions feel crisp to the ear.
        let t = position_secs + 0.15;
        let idx = self.synced.partition_point(|line| line.time_secs <= t);
        if idx == 0 {
            None
        } else {
            Some(idx - 1)
        }
    }
}

#[derive(Debug, Clone)]
pub enum LyricsState {
    Idle,
    Loading,
    Loaded(LyricsData),
    NotFound,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Error,
}

#[derive(Debug, Clone)]
pub struct Notice {
    pub text: String,
    pub kind: NoticeKind,
    pub created_at: f64,
}

#[derive(Debug)]
pub enum AppEvent {
    AuthVerified {
        user: User,
        client_id: Option<String>,
        token: Option<String>,
    },
    AuthFailed {
        error: String,
        from_saved_session: bool,
    },
    OAuthLoginUrlReady {
        auth_url: String,
        api_host: String,
        flow_gen: u64,
    },
    OAuthSessionCompleted {
        session_id: String,
        api_host: String,
        user: User,
        flow_gen: u64,
    },
    WebDiscoverBoostVerified {
        token: String,
    },
    WebDiscoverBoostFailed {
        error: String,
    },
    SearchResults {
        tracks: Vec<Track>,
        has_more: bool,
        append: bool,
    },
    SearchFailed(String),
    SearchUsersResults {
        users: Vec<UserProfile>,
        has_more: bool,
        append: bool,
    },
    SearchUsersFailed(String),
    ProfileLoaded {
        gen: u64,
        profile: UserProfile,
    },
    ProfileFailed {
        gen: u64,
        error: String,
    },
    ProfileTopTracksLoaded {
        gen: u64,
        tracks: Vec<Track>,
    },
    ProfileTracksLoaded {
        gen: u64,
        tracks: Vec<Track>,
        next_href: Option<String>,
        append: bool,
    },
    ProfileTracksFailed {
        gen: u64,
        error: String,
    },
    ProfileRepostsLoaded {
        gen: u64,
        tracks: Vec<Track>,
        next_href: Option<String>,
        append: bool,
    },
    ProfileRepostsFailed {
        gen: u64,
        error: String,
    },
    ProfilePlaylistsLoaded {
        gen: u64,
        playlists: Vec<Playlist>,
    },
    ProfileLikesLoaded {
        gen: u64,
        tracks: Vec<Track>,
        next_href: Option<String>,
        append: bool,
    },
    ProfileLikesFailed {
        gen: u64,
        error: String,
    },
    ProfilePlaylistTracksLoaded {
        gen: u64,
        playlist_id: u64,
        tracks: Vec<Track>,
    },
    ProfilePlaylistTracksFailed {
        gen: u64,
        error: String,
    },
    FollowToggleResult {
        user_id: u64,
        is_following: bool,
        error: Option<String>,
    },
    FeedLoaded {
        gen: u64,
        append: bool,
        page: FeedPage,
    },
    FeedFailed {
        gen: u64,
        error: String,
    },
    LikesLoaded {
        tracks: Vec<Track>,
        next_href: Option<String>,
        append: bool,
    },
    LikesFailed(String),
    LikedTrackIdsLoaded(std::collections::HashSet<u64>),
    PlayHistoryCleared,
    PlayHistoryClearFailed(String),
    PlaylistsLoaded(Vec<Playlist>),
    PlaylistsFailed(String),
    PlaylistTracksLoaded {
        playlist_id: u64,
        tracks: Vec<Track>,
    },
    PlaylistTracksFailed(String),
    CloudPlaylistCreated(Playlist),
    CloudPlaylistCreateFailed(String),
    CloudPlaylistTracksUpdated {
        playlist_id: u64,
        tracks: Vec<Track>,
    },
    CloudPlaylistTrackToggled {
        playlist_id: u64,
        playlist_title: String,
        tracks: Vec<Track>,
        added: bool,
    },
    CloudPlaylistUpdateFailed {
        playlist_id: u64,
        revert_tracks: Option<Vec<Track>>,
        error: String,
    },
    CloudPlaylistRenamed {
        playlist_id: u64,
        title: String,
    },
    CloudPlaylistRenameFailed {
        playlist_id: u64,
        revert_title: String,
        error: String,
    },
    CloudPlaylistDeleted(u64),
    CloudPlaylistDeleteFailed(String),
    PlaylistLikeToggled {
        playlist: Playlist,
        liked: bool,
        error: Option<String>,
    },
    LikeToggleFailed {
        track_id: u64,
        revert_to: bool,
        error: String,
    },
    TrackSavePathPicked {
        track: Track,
        selection: Option<crate::platform::SaveDialogSelection>,
    },
    TrackDownloadFinished {
        track_id: u64,
        title: String,
        result: Result<std::path::PathBuf, String>,
    },
    TrackBuffering {
        generation: u64,
        buffering: bool,
    },
    TrackLoadReady {
        generation: u64,
        quality: StreamQuality,
    },
    TrackLoadFailed {
        generation: u64,
        error: String,
    },
    LyricsLoaded {
        track_id: u64,
        result: Result<Option<LyricsData>, String>,
    },
    RecommendationsLoaded {
        gen: u64,
        data: RecommendationsData,
    },
    RecommendationsFailed {
        gen: u64,
        error: String,
    },
    RecommendedPlaylistTracksLoaded {
        gen: u64,
        playlist_id: u64,
        tracks: Vec<Track>,
        auto_play: bool,
    },
    RecommendedPlaylistTracksFailed {
        gen: u64,
        error: String,
    },
    UpdateCheckCompleted(crate::api::updates::UpdateStatus),
    AudioEnded,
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
    fn playlist_move_track_and_sync_derived_fields() {
        let mut pl = Playlist {
            id: 42,
            title: "Cloud Mix".to_string(),
            creator: "User".to_string(),
            creator_id: Some(7),
            is_album: false,
            permalink_url: Some("https://soundcloud.com/user/sets/cloud-mix".to_string()),
            artwork_url: None,
            track_count: 0,
            tracks: vec![
                sample_track(1, Some("https://img/1.jpg")),
                sample_track(2, Some("https://img/2.jpg")),
            ],
        };
        pl.sync_derived_fields();
        assert_eq!(pl.track_count, 2);
        assert_eq!(pl.artwork_url.as_deref(), Some("https://img/1.jpg"));
        assert!(pl.move_track(1, -1));
        assert_eq!(pl.tracks[0].id, 2);
        assert_eq!(pl.artwork_url.as_deref(), Some("https://img/2.jpg"));
        assert!(!pl.move_track(0, -1));
        assert!(!pl.move_track(1, 1));
    }
}
