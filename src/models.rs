use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: u64,
    #[serde(default)]
    pub urn: Option<String>,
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
    pub is_local: bool,
    #[serde(default)]
    pub permalink_url: Option<String>,
    pub artwork_url: Option<String>,
    pub track_count: usize,
    pub tracks: Vec<Track>,
}

impl Playlist {
    /// Returns the SoundCloud web URL for sharing/copying (absent on local-only playlists).
    pub fn share_url(&self) -> Option<String> {
        if self.is_local {
            return None;
        }
        self.permalink_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }
}

/// Sub-view inside the personalized For You tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ForYouTab {
    #[default]
    MoreOfWhatYouLike,
    RecentlyPlayed,
}

/// How a recommended mix or station card resolves its tracks on click/play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecommendedPlaylistSource {
    /// Official SoundCloud Discover system playlist (`/system-playlists/{urn}`),
    /// e.g. `soundcloud:system-playlists:artist-stations:{id}` or `track-stations:{id}`
    /// or personalized `/mixed-selections` system mixes.
    SystemPlaylist {
        urn: String,
        fallback_track_id: Option<u64>,
        fallback_artist_id: Option<u64>,
    },
    /// Regular SoundCloud playlist (`/playlists/{id}`).
    SoundCloudPlaylist,
    /// Pre-built Made-for-you mix (already populated with tracks).
    CuratedMix,
    /// Track radio built from official `track-stations` with `/tracks/{seed}/related` fallback.
    TrackStation { seed_track_id: u64 },
    /// Artist mix built from official `artist-stations` with artist top tracks + related fallback.
    ArtistMix {
        artist_id: u64,
        seed_track_id: u64,
    },
}

/// Recommended station or mix card for "More of what you like".
#[derive(Debug, Clone)]
pub struct RecommendedPlaylist {
    pub playlist: Playlist,
    pub source: RecommendedPlaylistSource,
    pub subtitle: Option<String>,
}

/// On-demand taste-based "More of what you like" payload (stations/mixes on top, tracks on bottom).
#[derive(Debug, Clone, Default)]
pub struct RecommendationsData {
    pub playlists: Vec<RecommendedPlaylist>,
    pub tracks: Vec<Track>,
    pub basis_label: Option<String>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaylistFilter {
    #[default]
    All,
    Local,
    Cloud,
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
    },
    AuthFailed(String),
    OAuthLoginUrlReady {
        auth_url: String,
        #[allow(dead_code)]
        api_host: String,
        flow_gen: u64,
    },
    OAuthSessionCompleted {
        session_id: String,
        api_host: String,
        user: User,
        flow_gen: u64,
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
    LikeToggleFailed {
        track_id: u64,
        revert_to: bool,
        error: String,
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
