pub mod auth;
pub mod browser_login;
pub mod catalog;
mod direct;
pub mod feed;
pub mod hls_crypto;
pub mod oauth_login;
pub mod oauth_stream;
pub mod recommendations;
pub mod stream;
pub mod updates;
pub mod users;
pub mod web_session;

use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::header::{
    HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, ORIGIN, REFERER, USER_AGENT,
};
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use tokio::sync::{Mutex, RwLock};

use crate::api::web_session::WebSession;
use crate::config::{normalize_oauth_api_host, normalize_session_id};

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

pub const SC_BASE_URL: &str = "https://soundcloud.com";
pub const SC_API_V2: &str = "https://api-v2.soundcloud.com";
pub const MOTLY_AUTH_API_HOST: &str = "https://motlysuana.org";
pub const FALLBACK_OAUTH_API_HOSTS: &[&str] = &[
    "https://api.scdinternal.site",
    "https://api.scnative.space",
];
pub const SC_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const CLIENT_ID_MIN_REFRESH: Duration = Duration::from_secs(30);

/// Resolves the strict OAuth gateway host list for an active session so credentials issued
/// by one gateway (e.g. `motlysuana.org` or self-hosted) are NEVER sent to another.
pub fn resolve_session_hosts(pinned_host: Option<&str>) -> Vec<String> {
    match pinned_host.and_then(normalize_oauth_api_host) {
        Some(h) if h == "https://api.scnative.space" => vec![
            "https://api.scnative.space".to_string(),
            "https://api.scdinternal.site".to_string(),
        ],
        Some(h) if h == "https://api.scdinternal.site" => vec![
            "https://api.scdinternal.site".to_string(),
            "https://api.scnative.space".to_string(),
        ],
        Some(h) => vec![h],
        None => vec![MOTLY_AUTH_API_HOST.to_string()],
    }
}

/// SoundCloud API client. Signed-in requests go either straight to `api-v2` with the listener's
/// own web session (`web`), or through an OAuth gateway (`oauth_session_id`); the web session wins
/// if both exist. Search, profiles and stations use public `api-v2` access (`client_id`).
#[derive(Clone)]
pub struct SoundCloudClient {
    pub web: WebSession,
    pub(crate) http: Client,
    pub(crate) media_http: Client,
    gateway_http: Arc<OnceLock<Client>>,
    pub(crate) stream_memo: Arc<StdMutex<Option<oauth_stream::ResolvedStream>>>,
    pub(crate) oauth_session_id: Arc<RwLock<Option<String>>>,
    pub(crate) oauth_api_host: Arc<RwLock<Option<String>>>,
    pub(crate) client_id: Arc<RwLock<Option<String>>>,
    pub(crate) user_id: Arc<RwLock<Option<u64>>>,
    pub(crate) refresh_gate: Arc<Mutex<Option<Instant>>>,
}

impl SoundCloudClient {
    pub fn new(client_id: Option<String>, web_session_path: PathBuf) -> Result<Self, String> {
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

        let clean_cid = client_id
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());

        Ok(Self {
            web: WebSession::load(web_session_path),
            http,
            media_http,
            gateway_http: Arc::new(OnceLock::new()),
            stream_memo: Arc::new(StdMutex::new(None)),
            oauth_session_id: Arc::new(RwLock::new(None)),
            oauth_api_host: Arc::new(RwLock::new(None)),
            client_id: Arc::new(RwLock::new(clean_cid)),
            user_id: Arc::new(RwLock::new(None)),
            refresh_gate: Arc::new(Mutex::new(None)),
        })
    }

    /// Client for everything that carries `x-session-id`. It never follows redirects, so the
    /// session id cannot end up on another host, and one pool keeps the gateway connection warm.
    pub fn gateway_http(&self) -> &Client {
        self.gateway_http.get_or_init(|| {
            let mut headers = HeaderMap::new();
            headers.insert(USER_AGENT, HeaderValue::from_static(SC_USER_AGENT));
            headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
            Client::builder()
                .default_headers(headers)
                .redirect(reqwest::redirect::Policy::none())
                .tcp_nodelay(true)
                .connect_timeout(Duration::from_secs(6))
                .build()
                .expect("Failed to build gateway HTTP client")
        })
    }

    pub fn http_client(&self) -> Client {
        self.http.clone()
    }

    pub async fn set_oauth_session_id(&self, session_id: Option<String>) {
        let clean = session_id.as_deref().and_then(normalize_session_id);
        let is_none = clean.is_none();
        *self.oauth_session_id.write().await = clean;
        self.forget_resolved_stream();
        if is_none {
            *self.user_id.write().await = None;
        }
    }

    pub async fn set_oauth_api_host(&self, host: Option<String>) {
        let clean = host.as_deref().and_then(normalize_oauth_api_host);
        *self.oauth_api_host.write().await = clean;
    }

    pub(crate) async fn active_oauth_hosts(&self) -> Vec<String> {
        let guard = self.oauth_api_host.read().await;
        resolve_session_hosts(guard.as_deref())
    }

    /// Best-effort server-side session revocation (`POST /auth/logout` on the pinned OAuth gateway).
    pub async fn logout_remote_session(&self, session_id: String, pinned_host: Option<String>) {
        for host in resolve_session_hosts(pinned_host.as_deref()) {
            let url = format!("{host}/auth/logout");
            match self
                .gateway_http()
                .post(&url)
                .header("x-session-id", &session_id)
                .timeout(Duration::from_secs(6))
                .send()
                .await
            {
                Ok(resp)
                    if resp.status().is_success()
                        || resp.status() == StatusCode::UNAUTHORIZED
                        || resp.status() == StatusCode::NOT_FOUND =>
                {
                    break;
                }
                _ => {}
            }
        }
    }

    pub async fn set_user_id(&self, id: Option<u64>) {
        *self.user_id.write().await = id;
    }

    pub async fn current_client_id(&self) -> Option<String> {
        self.client_id.read().await.clone()
    }

    pub async fn current_oauth_session_id(&self) -> Option<String> {
        self.oauth_session_id.read().await.clone()
    }

    /// Signed in with the listener's own web session, without a gateway.
    pub fn is_direct(&self) -> bool {
        self.web.is_active()
    }

    /// Signed in through an OAuth gateway.
    pub async fn has_oauth_session(&self) -> bool {
        !self.is_direct() && self.oauth_session_id.read().await.is_some()
    }

    pub async fn is_signed_in(&self) -> bool {
        self.is_direct() || self.oauth_session_id.read().await.is_some()
    }

    /// Sends an authenticated request to the active OAuth 2.1 gateway and returns the body.
    pub(crate) async fn gateway_send(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<String, String> {
        let sid = self
            .current_oauth_session_id()
            .await
            .ok_or_else(|| "Missing OAuth session".to_string())?;
        let mut last_err = "OAuth gateway unreachable".to_string();

        for host in self.active_oauth_hosts().await {
            let mut req = self
                .gateway_http()
                .request(method.clone(), format!("{host}{path}"))
                .header("x-session-id", &sid)
                .timeout(Duration::from_secs(15));
            if let Some(payload) = body {
                req = req.json(payload);
            }
            let resp = match req.send().await {
                Ok(resp) => resp,
                Err(e) => {
                    last_err = format!("Network error: {e}");
                    continue;
                }
            };
            let status = resp.status();
            if status.is_success() {
                return resp
                    .text()
                    .await
                    .map_err(|e| format!("Failed to read gateway body: {e}"));
            }
            let err_body = resp.text().await.unwrap_or_default();
            let snippet: String = err_body.trim().chars().take(160).collect();
            last_err = if snippet.is_empty() {
                format!("HTTP {status}")
            } else {
                format!("HTTP {status}: {snippet}")
            };
            // Only a broken host is worth retrying on its backup.
            if !status.is_server_error() {
                break;
            }
        }
        Err(last_err)
    }

    pub(crate) async fn gateway_request_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, String> {
        let text = self.gateway_send(method, path, body.as_ref()).await?;
        serde_json::from_str::<T>(&text).map_err(|e| format!("Gateway JSON decode error: {e}"))
    }

    pub(crate) async fn gateway_send_empty(
        &self,
        method: Method,
        path: &str,
    ) -> Result<(), String> {
        self.gateway_send(method, path, None).await.map(|_| ())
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
        *gate = Some(Instant::now());
        Ok(boot.client_id)
    }

    /// Sends an `api-v2` JSON request, signed with the web session if there is one.
    pub(crate) async fn api_request_json<T: DeserializeOwned>(
        &self,
        method: Method,
        url_without_cid: &str,
    ) -> Result<T, String> {
        parse_api_json(&self.api_send(method, url_without_cid, None).await?)
    }

    pub(crate) async fn api_send(
        &self,
        method: Method,
        url_without_cid: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<String, String> {
        self.api_send_as(method, url_without_cid, body, true).await
    }

    /// Sends an `api-v2` request and returns the body. A rejected web session token and a stale
    /// `client_id` are each replaced once. With `signed` off, the session is left out.
    pub(crate) async fn api_send_as(
        &self,
        method: Method,
        url_without_cid: &str,
        body: Option<&serde_json::Value>,
        signed: bool,
    ) -> Result<String, String> {
        let mut cid = self.get_or_fetch_client_id().await?;
        let mut token = if signed && is_api_v2_url(url_without_cid) {
            self.web.usable_access(&self.http, &cid).await
        } else {
            None
        };
        let mut may_renew_token = token.is_some();
        let mut may_renew_cid = true;
        loop {
            let (status, err) = match self
                .send_once(&method, url_without_cid, &cid, token.as_deref(), body)
                .await
            {
                Ok(text) => return Ok(text),
                Err(failure) => failure,
            };
            if status == Some(StatusCode::UNAUTHORIZED) && may_renew_token {
                may_renew_token = false;
                let stale = token.take().unwrap_or_default();
                match self.web.renew(&self.http, &cid, &stale).await {
                    Ok(fresh) => {
                        token = Some(fresh);
                        continue;
                    }
                    // Signed out by SoundCloud: public data is still available without a token.
                    Err(_) if !self.web.is_active() => continue,
                    Err(e) if self.web.can_renew() => return Err(e),
                    Err(_) => token = Some(stale),
                }
            }
            if matches!(
                status,
                Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
            ) && may_renew_cid
            {
                may_renew_cid = false;
                match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(fresh) if fresh != cid => {
                        cid = fresh;
                        continue;
                    }
                    _ => {}
                }
            }
            return Err(err);
        }
    }

    async fn send_once(
        &self,
        method: &Method,
        url: &str,
        cid: &str,
        token: Option<&str>,
        body: Option<&serde_json::Value>,
    ) -> Result<String, (Option<StatusCode>, String)> {
        let mut req = self
            .http
            .request(method.clone(), append_client_id(url, cid));
        if let Some(token) = token {
            req = req.header(AUTHORIZATION, format!("OAuth {token}"));
        }
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| (None, format!("Network error: {e}")))?;
        let status = resp.status();
        let text = resp.text().await;
        if status.is_success() {
            return text
                .map_err(|e| (Some(status), format!("Failed to read response body: {e}")));
        }
        let snippet: String = text.unwrap_or_default().trim().chars().take(160).collect();
        let detail = if snippet.is_empty() {
            format!("HTTP {status}")
        } else {
            format!("HTTP {status}: {snippet}")
        };
        Err((Some(status), detail))
    }
}

pub(crate) fn parse_api_json<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|e| {
        if text.trim().is_empty() {
            format!("JSON decode error: {e} (empty body)")
        } else {
            format!("JSON decode error: {e}")
        }
    })
}

/// Paging links come from server answers, so the session token is only attached after checking
/// where a URL really points.
fn is_api_v2_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https" && u.host_str() == Some("api-v2.soundcloud.com") && u.port().is_none()
    })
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

    #[test]
    fn session_token_is_only_meant_for_api_v2() {
        assert!(is_api_v2_url("https://api-v2.soundcloud.com/me?limit=1"));
        for url in [
            "http://api-v2.soundcloud.com/me",
            "https://api-v2.soundcloud.com.evil.example/me",
            "https://api-v2.soundcloud.com@evil.example/me",
            "https://api-v2.soundcloud.com:8443/me",
            "https://soundcloud.com/me",
            "gw_feed_page:2",
        ] {
            assert!(!is_api_v2_url(url), "{url}");
        }
    }
}
