//! Library requests to SoundCloud's own `api-v2`, used when signed in without a gateway.
//!
//! Each method is the direct counterpart of a gateway request in `catalog`, `feed` or `users`.

use std::collections::HashSet;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::catalog::{
    map_playlists_from_dtos, map_raw_track, PlaylistEdit, RawPlaylistDto, RawTrackDto,
    PLAYLIST_WRITE_CAPTCHA,
};
use crate::api::feed::{parse_feed_entries, FEED_PAGE_SIZE};
use crate::api::{SoundCloudClient, SC_API_V2};
use crate::models::{FeedItem, Playlist, Track};

const MAX_LIKED_ID_PAGES: usize = 6;
const MAX_LIKED_IDS: usize = 20_000;
const MAX_PLAYLIST_PAGES: usize = 4;

/// One page of an `api-v2` list; `next_href` is the full URL of the next one.
#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Page<T> {
    collection: Option<Vec<T>>,
    next_href: Option<String>,
}

impl<T> Page<T> {
    fn split(self) -> (Vec<T>, Option<String>) {
        (
            self.collection.unwrap_or_default(),
            self.next_href.filter(|href| !href.trim().is_empty()),
        )
    }
}

#[derive(Deserialize)]
struct LikeDto {
    track: Option<RawTrackDto>,
}

/// SoundCloud guards some writes with a CAPTCHA that only a browser can show.
fn write_error(err: String) -> String {
    let lower = err.to_ascii_lowercase();
    if lower.contains("captcha-delivery") || lower.contains("datadome") {
        PLAYLIST_WRITE_CAPTCHA.to_string()
    } else {
        err
    }
}

impl SoundCloudClient {
    async fn own_id(&self) -> Result<u64, String> {
        if let Some(id) = *self.user_id.read().await {
            return Ok(id);
        }
        self.verify_session_and_fetch_me().await.map(|user| user.id)
    }

    fn toggle_method(on: bool) -> Method {
        if on {
            Method::PUT
        } else {
            Method::DELETE
        }
    }

    pub(crate) async fn direct_likes(
        &self,
        next_href: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>), String> {
        let url = match next_href {
            Some(next) => next.to_string(),
            None => format!(
                "{SC_API_V2}/users/{}/track_likes?limit=50&access=playable,preview,blocked&linked_partitioning=1",
                self.own_id().await?
            ),
        };
        let page: Page<LikeDto> = self.api_request_json(Method::GET, &url).await?;
        let (likes, next) = page.split();
        let tracks = likes
            .into_iter()
            .filter_map(|like| map_raw_track(like.track?, true))
            .collect();
        Ok((tracks, next))
    }

    pub(crate) async fn direct_liked_track_ids(&self) -> Result<HashSet<u64>, String> {
        let mut ids = HashSet::new();
        let mut next = Some(format!(
            "{SC_API_V2}/me/track_likes/ids?limit=5000&linked_partitioning=1"
        ));
        for _ in 0..MAX_LIKED_ID_PAGES {
            let Some(url) = next.take().filter(|_| ids.len() < MAX_LIKED_IDS) else {
                break;
            };
            match self.api_request_json::<Page<u64>>(Method::GET, &url).await {
                Ok(page) => {
                    let (page_ids, next_href) = page.split();
                    let room = MAX_LIKED_IDS - ids.len();
                    ids.extend(page_ids.into_iter().filter(|&id| id > 0).take(room));
                    next = next_href;
                }
                Err(e) if ids.is_empty() => return Err(e),
                Err(_) => break,
            }
        }
        Ok(ids)
    }

    pub(crate) async fn direct_set_track_liked(
        &self,
        track_id: u64,
        liked: bool,
    ) -> Result<(), String> {
        let url = format!(
            "{SC_API_V2}/users/{}/track_likes/{track_id}",
            self.own_id().await?
        );
        self.api_send(Self::toggle_method(liked), &url, None)
            .await
            .map(|_| ())
    }

    pub(crate) async fn direct_set_playlist_liked(
        &self,
        playlist_id: u64,
        liked: bool,
    ) -> Result<(), String> {
        let url = format!(
            "{SC_API_V2}/users/{}/playlist_likes/{playlist_id}",
            self.own_id().await?
        );
        self.api_send(Self::toggle_method(liked), &url, None)
            .await
            .map(|_| ())
            .map_err(write_error)
    }

    /// The listener's own and saved playlists.
    pub(crate) async fn direct_playlists(&self) -> Result<Vec<Playlist>, String> {
        let mut items: Vec<(RawPlaylistDto, bool)> = Vec::new();
        let mut next = Some(format!(
            "{SC_API_V2}/users/{}/playlists/liked_and_owned?limit=50&linked_partitioning=1",
            self.own_id().await?
        ));
        for _ in 0..MAX_PLAYLIST_PAGES {
            let Some(url) = next.take() else { break };
            match self
                .api_request_json::<Page<RawPlaylistDto>>(Method::GET, &url)
                .await
            {
                Ok(page) => {
                    let (playlists, next_href) = page.split();
                    items.extend(playlists.into_iter().map(|p| (p, false)));
                    next = next_href;
                }
                Err(e) if items.is_empty() => return Err(e),
                Err(_) => break,
            }
        }
        Ok(map_playlists_from_dtos(items))
    }

    pub(crate) async fn direct_create_playlist(
        &self,
        title: &str,
        sharing: &str,
        track_ids: &[u64],
    ) -> Result<Playlist, String> {
        let body = json!({
            "playlist": { "title": title, "sharing": sharing, "tracks": track_ids }
        });
        let text = self
            .api_send(Method::POST, &format!("{SC_API_V2}/playlists"), Some(&body))
            .await
            .map_err(write_error)?;
        let created: RawPlaylistDto =
            serde_json::from_str(&text).map_err(|e| format!("JSON decode error: {e}"))?;
        map_playlists_from_dtos(vec![(created, false)])
            .into_iter()
            .next()
            .ok_or_else(|| "SoundCloud returned an empty playlist response".to_string())
    }

    /// `api-v2` only replaces whole track lists. The list is read back right before the change, so
    /// tracks the app cannot show (removed or blocked in this country) stay in the playlist.
    pub(crate) async fn direct_edit_playlist_tracks(
        &self,
        playlist_id: u64,
        edit: &PlaylistEdit,
    ) -> Result<(), String> {
        let url = format!(
            "{SC_API_V2}/playlists/{playlist_id}?representation=full&access=playable,preview,blocked"
        );
        let current: RawPlaylistDto = self.api_request_json(Method::GET, &url).await?;
        let ids: Vec<u64> = current
            .tracks
            .iter()
            .map(RawTrackDto::resolved_id)
            .filter(|&id| id > 0)
            .collect();
        if current.track_count.is_some_and(|count| count > ids.len()) {
            return Err(
                "SoundCloud sent an incomplete track list, so the playlist was left as it was"
                    .to_string(),
            );
        }
        let body = json!({ "playlist": { "tracks": edit.apply(&ids) } });
        self.direct_update_playlist(playlist_id, &body).await
    }

    pub(crate) async fn direct_update_playlist(
        &self,
        playlist_id: u64,
        body: &Value,
    ) -> Result<(), String> {
        let url = format!("{SC_API_V2}/playlists/{playlist_id}");
        self.api_send(Method::PUT, &url, Some(body))
            .await
            .map(|_| ())
            .map_err(write_error)
    }

    pub(crate) async fn direct_delete_playlist(&self, playlist_id: u64) -> Result<(), String> {
        let url = format!("{SC_API_V2}/playlists/{playlist_id}");
        self.api_send(Method::DELETE, &url, None)
            .await
            .map(|_| ())
            .map_err(write_error)
    }

    pub(crate) async fn direct_following_feed(
        &self,
        next_href: Option<&str>,
    ) -> Result<(Vec<FeedItem>, Option<String>), String> {
        let url = match next_href {
            Some(next) => next.to_string(),
            None => format!(
                "{SC_API_V2}/stream?limit={FEED_PAGE_SIZE}&linked_partitioning=1&access=playable,preview,blocked"
            ),
        };
        let page: Page<Value> = self.api_request_json(Method::GET, &url).await?;
        let (entries, next) = page.split();
        Ok((parse_feed_entries(entries), next))
    }

    pub(crate) async fn direct_is_following(&self, my_id: u64, user_id: u64) -> bool {
        let url = format!("{SC_API_V2}/users/{my_id}/followings/{user_id}");
        self.api_send(Method::GET, &url, None).await.is_ok()
    }

    pub(crate) async fn direct_set_user_followed(
        &self,
        user_id: u64,
        follow: bool,
    ) -> Result<(), String> {
        let url = format!(
            "{SC_API_V2}/users/{}/followings/{user_id}",
            self.own_id().await?
        );
        self.api_send(Self::toggle_method(follow), &url, None)
            .await
            .map(|_| ())
    }

    /// Adds a track that is being played to the listener's history on soundcloud.com.
    pub(crate) async fn direct_report_play(&self, track_id: u64) -> Result<(), String> {
        let body = json!({ "track_urn": format!("soundcloud:tracks:{track_id}") });
        self.api_send(
            Method::POST,
            &format!("{SC_API_V2}/me/play-history"),
            Some(&body),
        )
        .await
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_accepts_nulls_and_ignores_blank_next_href() {
        let page: Page<u64> =
            serde_json::from_str(r#"{"collection":null,"next_href":" "}"#).unwrap();
        assert_eq!(page.split(), (Vec::new(), None));
        let page: Page<u64> =
            serde_json::from_str(r#"{"collection":[1,2],"next_href":"https://x/2"}"#).unwrap();
        assert_eq!(page.split(), (vec![1, 2], Some("https://x/2".to_string())));
    }

    #[test]
    fn captcha_answers_become_a_readable_error() {
        let blocked = r#"HTTP 403 Forbidden: {"url":"https://geo.captcha-delivery.com/captcha/"}"#;
        assert_eq!(write_error(blocked.to_string()), PLAYLIST_WRITE_CAPTCHA);
        assert_eq!(write_error("HTTP 404".to_string()), "HTTP 404");
    }
}
