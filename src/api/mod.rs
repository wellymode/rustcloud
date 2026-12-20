pub mod auth;
pub mod catalog;
pub mod feed;
pub mod history;
pub mod hls_crypto;
pub mod recommendations;
pub mod stream;
pub mod updates;
pub mod users;

use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN, REFERER, USER_AGENT};
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use tokio::sync::{Mutex, RwLock};

/// Deserializes either a missing field OR an explicit JSON `null` as `T::default()`.
/// Prevents `serde` from failing when SoundCloud `api-v2` returns `"tracks": null`
/// or `"collection": null` instead of `[]`.
pub(crate) fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

use crate::config::normalize_oauth_token;

pub const SC_BASE_URL: &str = "https://soundcloud.com";
pub const SC_API_V2: &str = "https://api-v2.soundcloud.com";
pub const SC_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const CLIENT_ID_MIN_REFRESH: Duration = Duration::from_secs(30);
const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub(crate) const DEFAULT_SC_APP_VERSION: &str = "1797597402";

struct SessionState {
    id: String,
    last_active: Instant,
}

/// Direct SoundCloud API v2 client authenticated with the user's browser `oauth_token` (`2-...`).
#[derive(Clone)]
pub struct SoundCloudClient {
    pub(crate) http: Client,
    pub(crate) media_http: Client,
    pub(crate) oauth_token: Arc<RwLock<Option<String>>>,
    pub(crate) client_id: Arc<RwLock<Option<String>>>,
    pub(crate) user_id: Arc<RwLock<Option<u64>>>,
    pub(crate) analytics_id: Arc<RwLock<Option<String>>>,
    pub(crate) app_version: Arc<RwLock<String>>,
    pub(crate) anonymous_id: Arc<RwLock<String>>,
    session: Arc<Mutex<SessionState>>,
    pub(crate) refresh_gate: Arc<Mutex<Option<Instant>>>,
}

impl SoundCloudClient {
    pub fn new(oauth_token: Option<String>, client_id: Option<String>) -> Result<Self, String> {
        let mut default_headers = HeaderMap::new();
        default_headers.insert(USER_AGENT, HeaderValue::from_static(SC_USER_AGENT));
        default_headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/javascript, */*; q=0.01"),
        );
        default_headers.insert(ORIGIN, HeaderValue::from_static(SC_BASE_URL));
        default_headers.insert(REFERER, HeaderValue::from_static("https://soundcloud.com/"));

        let http = Client::builder()
            .default_headers(default_headers)
            .redirect(reqwest::redirect::Policy::limited(10))
            .tcp_nodelay(true)
            .pool_max_idle_per_host(4)
            .connect_timeout(Duration::from_secs(6))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("Failed to build HTTP client: {e}"))?;

        let mut media_headers = HeaderMap::new();
        media_headers.insert(USER_AGENT, HeaderValue::from_static(SC_USER_AGENT));
        media_headers.insert(ACCEPT, HeaderValue::from_static("*/*"));

        let media_http = Client::builder()
            .default_headers(media_headers)
            .redirect(reqwest::redirect::Policy::limited(10))
            .tcp_nodelay(true)
            .pool_max_idle_per_host(8)
            .connect_timeout(Duration::from_secs(6))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("Failed to build media HTTP client: {e}"))?;

        let clean_token = oauth_token.as_deref().and_then(normalize_oauth_token);
        let clean_cid = client_id
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());

        Ok(Self {
            http,
            media_http,
            oauth_token: Arc::new(RwLock::new(clean_token)),
            client_id: Arc::new(RwLock::new(clean_cid)),
            user_id: Arc::new(RwLock::new(None)),
            analytics_id: Arc::new(RwLock::new(None)),
            app_version: Arc::new(RwLock::new(DEFAULT_SC_APP_VERSION.to_string())),
            anonymous_id: Arc::new(RwLock::new(history::generate_anonymous_id())),
            session: Arc::new(Mutex::new(SessionState {
                id: history::generate_uuid_v4_upper(),
                last_active: Instant::now(),
            })),
            refresh_gate: Arc::new(Mutex::new(None)),
        })
    }

    pub fn http_client(&self) -> Client {
        self.http.clone()
    }

    #[allow(dead_code)]
    pub fn media_http_client(&self) -> Client {
        self.media_http.clone()
    }

    pub async fn set_oauth_token(&self, token: Option<String>) {
        let clean = token.as_deref().and_then(normalize_oauth_token);
        let is_none = clean.is_none();
        *self.oauth_token.write().await = clean;
        if is_none {
            *self.user_id.write().await = None;
            *self.analytics_id.write().await = None;
        }
    }

    pub async fn set_user_id(&self, id: Option<u64>) {
        *self.user_id.write().await = id;
    }

    pub async fn set_analytics_id(&self, id: Option<String>) {
        *self.analytics_id.write().await = id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }

    pub(crate) async fn current_app_version(&self) -> String {
        self.app_version.read().await.clone()
    }

    pub(crate) async fn current_anonymous_id(&self) -> String {
        self.anonymous_id.read().await.clone()
    }

    pub(crate) async fn current_analytics_id(&self) -> Option<String> {
        self.analytics_id.read().await.clone()
    }

    pub(crate) async fn current_user_id(&self) -> Option<u64> {
        *self.user_id.read().await
    }

    /// Returns the active SoundCloud session UUID, rolling over after 30 minutes of inactivity.
    pub(crate) async fn current_session_id(&self) -> String {
        let mut s = self.session.lock().await;
        if s.last_active.elapsed() > SESSION_IDLE_TIMEOUT {
            s.id = history::generate_uuid_v4_upper();
        }
        s.last_active = Instant::now();
        s.id.clone()
    }

    pub async fn current_client_id(&self) -> Option<String> {
        self.client_id.read().await.clone()
    }

    pub async fn has_direct_token(&self) -> bool {
        self.oauth_token.read().await.is_some()
    }


    pub(crate) async fn oauth_token_value(&self) -> Option<String> {
        self.oauth_token.read().await.clone()
    }

    pub(crate) async fn get_or_fetch_client_id(&self) -> Result<String, String> {
        if let Some(cid) = self.client_id.read().await.clone() {
            return Ok(cid);
        }
        self.coalesced_refresh_client_id(None).await
    }

    pub(crate) async fn coalesced_refresh_client_id(
        &self,
        failed_id: Option<&str>,
    ) -> Result<String, String> {
        let mut gate = self.refresh_gate.lock().await;
        if let Some(last) = *gate {
            if let Some(cached) = self.client_id.read().await.clone() {
                if last.elapsed() < CLIENT_ID_MIN_REFRESH
                    || failed_id.is_some_and(|f| f != cached)
                {
                    return Ok(cached);
                }
            }
        }
        let boot = auth::scrape_client_bootstrap(&self.http).await?;
        *self.client_id.write().await = Some(boot.client_id.clone());
        if let Some(ver) = boot.app_version {
            *self.app_version.write().await = ver;
        }
        if let Some(anon) = boot.anonymous_id {
            *self.anonymous_id.write().await = anon;
        }
        *gate = Some(Instant::now());
        Ok(boot.client_id)
    }

    /// Sends an authenticated SoundCloud API request and automatically refreshes
    /// `client_id` once if SoundCloud rejects a stale `client_id` with 401/403.
    pub(crate) async fn api_request_json<T: DeserializeOwned>(
        &self,
        method: Method,
        url_without_cid: &str,
    ) -> Result<T, String> {
        let cid = self.get_or_fetch_client_id().await?;
        match self
            .send_json_with_cid::<T>(method.clone(), url_without_cid, &cid)
            .await
        {
            Ok(val) => Ok(val),
            Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), first_err)) => {
                // Only retry if scraping yields a different client_id; otherwise the OAuth token itself is rejected.
                let new_cid = match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(id) if id != cid => id,
                    _ => return Err(first_err),
                };
                self.send_json_with_cid::<T>(method, url_without_cid, &new_cid)
                    .await
                    .map_err(|(_, e)| e)
            }
            Err((_, err)) => Err(err),
        }
    }

    /// Sends an authenticated SoundCloud API request with a JSON body and refreshes
    /// `client_id` once if rejected with 401/403.
    pub(crate) async fn api_request_json_with_body<T: DeserializeOwned>(
        &self,
        method: Method,
        url_without_cid: &str,
        body: &serde_json::Value,
    ) -> Result<T, String> {
        let cid = self.get_or_fetch_client_id().await?;
        match self
            .send_json_body_with_cid::<T>(method.clone(), url_without_cid, &cid, body)
            .await
        {
            Ok(val) => Ok(val),
            Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), first_err)) => {
                let new_cid = match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(id) if id != cid => id,
                    _ => return Err(first_err),
                };
                self.send_json_body_with_cid::<T>(method, url_without_cid, &new_cid, body)
                    .await
                    .map_err(|(_, e)| e)
            }
            Err((_, err)) => Err(err),
        }
    }

    pub(crate) async fn api_send_empty(
        &self,
        method: Method,
        url_without_cid: &str,
    ) -> Result<(), String> {
        let cid = self.get_or_fetch_client_id().await?;
        match self
            .send_empty_with_cid(method.clone(), url_without_cid, &cid)
            .await
        {
            Ok(()) => Ok(()),
            Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), first_err)) => {
                let new_cid = match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(id) if id != cid => id,
                    _ => return Err(first_err),
                };
                self.send_empty_with_cid(method, url_without_cid, &new_cid)
                    .await
                    .map_err(|(_, e)| e)
            }
            Err((_, err)) => Err(err),
        }
    }

    /// Sends an authenticated JSON request expecting any 2xx response (`200`, `201`, `204`),
    /// refreshing `client_id` once if rejected with 401/403.
    pub(crate) async fn api_post_json_empty(
        &self,
        url_without_cid: &str,
        body: &serde_json::Value,
    ) -> Result<(), String> {
        let cid = self.get_or_fetch_client_id().await?;
        match self
            .send_json_body_empty_with_cid(Method::POST, url_without_cid, &cid, body)
            .await
        {
            Ok(()) => Ok(()),
            Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), first_err)) => {
                let new_cid = match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(id) if id != cid => id,
                    _ => return Err(first_err),
                };
                self.send_json_body_empty_with_cid(Method::POST, url_without_cid, &new_cid, body)
                    .await
                    .map_err(|(_, e)| e)
            }
            Err((_, err)) => Err(err),
        }
    }

    /// Sends a `text/plain;charset=UTF-8` POST body (SoundCloud EventGateway wire format),
    /// refreshing `client_id` once if rejected with 401/403.
    pub(crate) async fn api_post_text_empty(
        &self,
        url_without_cid: &str,
        body: &str,
        send_auth_header: bool,
    ) -> Result<(), String> {
        let cid = self.get_or_fetch_client_id().await?;
        match self
            .send_text_body_empty_with_cid(url_without_cid, &cid, body, send_auth_header)
            .await
        {
            Ok(()) => Ok(()),
            Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), first_err)) => {
                let new_cid = match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(id) if id != cid => id,
                    _ => return Err(first_err),
                };
                self.send_text_body_empty_with_cid(url_without_cid, &new_cid, body, send_auth_header)
                    .await
                    .map_err(|(_, e)| e)
            }
            Err((_, err)) => Err(err),
        }
    }

    async fn send_json_with_cid<T: DeserializeOwned>(
        &self,
        method: Method,
        url: &str,
        cid: &str,
    ) -> Result<T, (Option<StatusCode>, String)> {
        let tok = self.oauth_token.read().await.clone();
        self.send_json_with_cid_and_token(method, url, cid, tok.as_deref())
            .await
    }

    pub(crate) async fn send_json_with_cid_and_token<T: DeserializeOwned>(
        &self,
        method: Method,
        url: &str,
        cid: &str,
        token: Option<&str>,
    ) -> Result<T, (Option<StatusCode>, String)> {
        let full_url = append_client_id(url, cid);
        let mut req = self.http.request(method, &full_url);
        if let Some(tok) = token {
            req = req.header(AUTHORIZATION, format!("OAuth {tok}"));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| (None, format!("Network error: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let detail = if body.trim().is_empty() {
                format!("HTTP {status}")
            } else {
                let snippet: String = body.trim().chars().take(160).collect();
                format!("HTTP {status}: {snippet}")
            };
            return Err((Some(status), detail));
        }
        let text = resp
            .text()
            .await
            .map_err(|e| (Some(status), format!("Failed to read response body: {e}")))?;
        serde_json::from_str::<T>(&text).map_err(|e| {
            let preview: String = text.trim().chars().take(120).collect();
            if preview.is_empty() {
                (Some(status), format!("JSON decode error: {e} (empty body)"))
            } else {
                (Some(status), format!("JSON decode error: {e}"))
            }
        })
    }

    async fn send_json_body_with_cid<T: DeserializeOwned>(
        &self,
        method: Method,
        url: &str,
        cid: &str,
        body: &serde_json::Value,
    ) -> Result<T, (Option<StatusCode>, String)> {
        let full_url = append_client_id(url, cid);
        let mut req = self
            .http
            .request(method, &full_url)
            .header(CONTENT_TYPE, "application/json")
            .json(body);
        if let Some(tok) = self.oauth_token.read().await.as_deref() {
            req = req.header(AUTHORIZATION, format!("OAuth {tok}"));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| (None, format!("Network error: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let detail = if text.trim().is_empty() {
                format!("HTTP {status}")
            } else {
                let snippet: String = text.trim().chars().take(160).collect();
                format!("HTTP {status}: {snippet}")
            };
            return Err((Some(status), detail));
        }
        let text = resp
            .text()
            .await
            .map_err(|e| (Some(status), format!("Failed to read response body: {e}")))?;
        serde_json::from_str::<T>(&text).map_err(|e| {
            let preview: String = text.trim().chars().take(120).collect();
            if preview.is_empty() {
                (Some(status), format!("JSON decode error: {e} (empty body)"))
            } else {
                (Some(status), format!("JSON decode error: {e}"))
            }
        })
    }

    async fn send_empty_with_cid(
        &self,
        method: Method,
        url: &str,
        cid: &str,
    ) -> Result<(), (Option<StatusCode>, String)> {
        let full_url = append_client_id(url, cid);
        let mut req = self.http.request(method, &full_url);
        if let Some(tok) = self.oauth_token.read().await.as_deref() {
            req = req.header(AUTHORIZATION, format!("OAuth {tok}"));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| (None, format!("Network error: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let detail = if text.trim().is_empty() {
                format!("HTTP {status}")
            } else {
                let snippet: String = text.trim().chars().take(160).collect();
                format!("HTTP {status}: {snippet}")
            };
            return Err((Some(status), detail));
        }
        Ok(())
    }

    async fn send_json_body_empty_with_cid(
        &self,
        method: Method,
        url: &str,
        cid: &str,
        body: &serde_json::Value,
    ) -> Result<(), (Option<StatusCode>, String)> {
        let full_url = append_client_id(url, cid);
        let mut req = self
            .http
            .request(method, &full_url)
            .header(CONTENT_TYPE, "application/json")
            .json(body);
        if let Some(tok) = self.oauth_token.read().await.as_deref() {
            req = req.header(AUTHORIZATION, format!("OAuth {tok}"));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| (None, format!("Network error: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let detail = if text.trim().is_empty() {
                format!("HTTP {status}")
            } else {
                let snippet: String = text.trim().chars().take(160).collect();
                format!("HTTP {status}: {snippet}")
            };
            return Err((Some(status), detail));
        }
        Ok(())
    }

    async fn send_text_body_empty_with_cid(
        &self,
        url: &str,
        cid: &str,
        body: &str,
        send_auth_header: bool,
    ) -> Result<(), (Option<StatusCode>, String)> {
        let full_url = append_client_id(url, cid);
        let mut req = self
            .http
            .post(&full_url)
            .header(CONTENT_TYPE, "text/plain;charset=UTF-8")
            .body(body.to_string());
        if send_auth_header {
            if let Some(tok) = self.oauth_token.read().await.as_deref() {
                req = req.header(AUTHORIZATION, format!("OAuth {tok}"));
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| (None, format!("Network error: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let detail = if text.trim().is_empty() {
                format!("HTTP {status}")
            } else {
                let snippet: String = text.trim().chars().take(160).collect();
                format!("HTTP {status}: {snippet}")
            };
            return Err((Some(status), detail));
        }
        Ok(())
    }
}

pub(crate) fn append_client_id(url: &str, client_id: &str) -> String {
    if url.contains("client_id=") {
        return url.to_string();
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}client_id={client_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_client_id_preserves_existing_query_and_avoids_duplication() {
        assert_eq!(
            append_client_id("https://api-v2.soundcloud.com/me", "abc"),
            "https://api-v2.soundcloud.com/me?client_id=abc"
        );
        assert_eq!(
            append_client_id("https://api-v2.soundcloud.com/search/tracks?q=lofi", "abc"),
            "https://api-v2.soundcloud.com/search/tracks?q=lofi&client_id=abc"
        );
        assert_eq!(
            append_client_id("https://api-v2.soundcloud.com/me?client_id=xyz", "abc"),
            "https://api-v2.soundcloud.com/me?client_id=xyz"
        );
    }
}
