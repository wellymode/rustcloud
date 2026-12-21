pub mod auth;
pub mod catalog;
pub mod feed;
pub mod history;
pub mod hls_crypto;
pub mod oauth_login;
pub mod oauth_stream;
pub mod recommendations;
pub mod stream;
pub mod updates;
pub mod users;

use std::sync::{Arc, OnceLock};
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

use crate::config::{normalize_oauth_api_host, normalize_oauth_token, normalize_session_id};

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
const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub(crate) const DEFAULT_SC_APP_VERSION: &str = "1797597402";

/// Error classification for optional secondary `web_discover_token` requests.
/// Allows expiring ONLY the boost token on 401 without ever disturbing the primary OAuth session.
#[derive(Debug, Clone)]
pub enum WebDiscoverRequestError {
    Unauthorized,
    Other(String),
}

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

struct SessionState {
    id: String,
    last_active: Instant,
}

/// SoundCloud API client supporting:
/// - Durable 90-day OAuth 2.1 + PKCE gateway sessions (`oauth_session_id` via `motlysuana.org` or self-hosted)
/// - Optional read-only `web_discover_token` boost paired with OAuth 2.1
/// - Direct browser `oauth_token` against `api-v2.soundcloud.com`
#[derive(Clone)]
pub struct SoundCloudClient {
    pub(crate) http: Client,
    pub(crate) media_http: Client,
    pub(crate) no_redirect_http: Arc<OnceLock<Client>>,
    pub(crate) oauth_token: Arc<RwLock<Option<String>>>,
    pub(crate) oauth_session_id: Arc<RwLock<Option<String>>>,
    pub(crate) oauth_api_host: Arc<RwLock<Option<String>>>,
    pub(crate) web_discover_token: Arc<RwLock<Option<String>>>,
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
            no_redirect_http: Arc::new(OnceLock::new()),
            oauth_token: Arc::new(RwLock::new(clean_token)),
            oauth_session_id: Arc::new(RwLock::new(None)),
            oauth_api_host: Arc::new(RwLock::new(None)),
            web_discover_token: Arc::new(RwLock::new(None)),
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

    pub(crate) fn no_redirect_http_ref(&self) -> &Client {
        self.no_redirect_http.get_or_init(|| {
            let mut headers = HeaderMap::new();
            headers.insert(USER_AGENT, HeaderValue::from_static(SC_USER_AGENT));
            headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
            Client::builder()
                .default_headers(headers)
                .redirect(reqwest::redirect::Policy::none())
                .tcp_nodelay(true)
                .connect_timeout(Duration::from_secs(6))
                .read_timeout(Duration::from_secs(12))
                .build()
                .expect("Failed to build no-redirect HTTP client")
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
        *self.oauth_token.write().await = clean;
        if self.oauth_token.read().await.is_none()
            && self.oauth_session_id.read().await.is_none()
        {
            *self.user_id.write().await = None;
            *self.analytics_id.write().await = None;
        }
    }

    pub async fn set_oauth_session_id(&self, session_id: Option<String>) {
        let clean = session_id.as_deref().and_then(normalize_session_id);
        *self.oauth_session_id.write().await = clean;
        if self.oauth_token.read().await.is_none()
            && self.oauth_session_id.read().await.is_none()
        {
            *self.user_id.write().await = None;
            *self.analytics_id.write().await = None;
        }
    }

    pub async fn set_oauth_api_host(&self, host: Option<String>) {
        let clean = host.as_deref().and_then(normalize_oauth_api_host);
        *self.oauth_api_host.write().await = clean;
    }

    pub async fn set_web_discover_token(&self, token: Option<String>) {
        let clean = token.as_deref().and_then(normalize_oauth_token);
        *self.web_discover_token.write().await = clean;
    }

    pub(crate) async fn active_oauth_hosts(&self) -> Vec<String> {
        let guard = self.oauth_api_host.read().await;
        resolve_session_hosts(guard.as_deref())
    }

    /// Best-effort server-side session revocation (`POST /auth/logout` on the pinned OAuth gateway).
    pub async fn logout_remote_session(
        http: Client,
        session_id: String,
        pinned_host: Option<String>,
    ) {
        for host in resolve_session_hosts(pinned_host.as_deref()) {
            let url = format!("{host}/auth/logout");
            match http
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

    pub async fn current_oauth_session_id(&self) -> Option<String> {
        self.oauth_session_id.read().await.clone()
    }

    pub async fn has_oauth_session(&self) -> bool {
        self.oauth_session_id.read().await.is_some()
    }

    pub async fn has_web_discover_token(&self) -> bool {
        self.web_discover_token.read().await.is_some()
    }

    pub(crate) async fn web_discover_token_value(&self) -> Option<String> {
        self.web_discover_token.read().await.clone()
    }

    pub(crate) async fn oauth_token_value(&self) -> Option<String> {
        self.oauth_token.read().await.clone()
    }

    /// Sends an authenticated request to the active OAuth 2.1 gateway (`x-session-id`).
    pub(crate) async fn gateway_request_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, String> {
        let sid = self
            .current_oauth_session_id()
            .await
            .ok_or_else(|| "Missing OAuth session".to_string())?;
        let hosts = self.active_oauth_hosts().await;
        let mut last_err = "OAuth gateway unreachable".to_string();

        for host in hosts {
            let url = format!("{host}{path}");
            let mut req = self
                .http
                .request(method.clone(), &url)
                .header("x-session-id", &sid)
                .timeout(Duration::from_secs(15));
            if let Some(ref payload) = body {
                req = req.header(CONTENT_TYPE, "application/json").json(payload);
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        let text = resp
                            .text()
                            .await
                            .map_err(|e| format!("Failed to read gateway body: {e}"))?;
                        return serde_json::from_str::<T>(&text)
                            .map_err(|e| format!("Gateway JSON decode error: {e}"));
                    }
                    let err_body = resp.text().await.unwrap_or_default();
                    let snippet: String = err_body.trim().chars().take(160).collect();
                    last_err = if snippet.is_empty() {
                        format!("HTTP {status}")
                    } else {
                        format!("HTTP {status}: {snippet}")
                    };
                    if matches!(
                        status,
                        StatusCode::UNAUTHORIZED
                            | StatusCode::FORBIDDEN
                            | StatusCode::NOT_FOUND
                            | StatusCode::BAD_REQUEST
                            | StatusCode::TOO_MANY_REQUESTS
                    ) {
                        return Err(last_err);
                    }
                }
                Err(e) => {
                    last_err = format!("Network error: {e}");
                }
            }
        }
        Err(last_err)
    }

    /// Sends an authenticated empty-response request (`2xx`) to the active OAuth 2.1 gateway.
    pub(crate) async fn gateway_send_empty(
        &self,
        method: Method,
        path: &str,
    ) -> Result<(), String> {
        let sid = self
            .current_oauth_session_id()
            .await
            .ok_or_else(|| "Missing OAuth session".to_string())?;
        let hosts = self.active_oauth_hosts().await;
        let mut last_err = "OAuth gateway unreachable".to_string();

        for host in hosts {
            let url = format!("{host}{path}");
            match self
                .http
                .request(method.clone(), &url)
                .header("x-session-id", &sid)
                .timeout(Duration::from_secs(12))
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        return Ok(());
                    }
                    let err_body = resp.text().await.unwrap_or_default();
                    let snippet: String = err_body.trim().chars().take(160).collect();
                    last_err = if snippet.is_empty() {
                        format!("HTTP {status}")
                    } else {
                        format!("HTTP {status}: {snippet}")
                    };
                    if matches!(
                        status,
                        StatusCode::UNAUTHORIZED
                            | StatusCode::FORBIDDEN
                            | StatusCode::NOT_FOUND
                            | StatusCode::BAD_REQUEST
                            | StatusCode::TOO_MANY_REQUESTS
                    ) {
                        return Err(last_err);
                    }
                }
                Err(e) => {
                    last_err = format!("Network error: {e}");
                }
            }
        }
        Err(last_err)
    }

    /// Sends a read-only GET to `api-v2.soundcloud.com` authenticated with the optional secondary
    /// `web_discover_token`. Distinguishes HTTP 401 (`Unauthorized`) so callers can expire ONLY
    /// the boost token without disturbing the primary OAuth gateway session.
    pub(crate) async fn api_request_web_discover_json<T: DeserializeOwned>(
        &self,
        url_without_cid: &str,
    ) -> Result<T, WebDiscoverRequestError> {
        let tok = self
            .web_discover_token_value()
            .await
            .ok_or(WebDiscoverRequestError::Unauthorized)?;
        let cid = self
            .get_or_fetch_client_id()
            .await
            .map_err(WebDiscoverRequestError::Other)?;
        match self
            .send_json_with_cid_and_token::<T>(Method::GET, url_without_cid, &cid, Some(&tok))
            .await
        {
            Ok(val) => Ok(val),
            Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), first_err)) => {
                let new_cid = match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(id) if id != cid => id,
                    _ => return Err(WebDiscoverRequestError::Unauthorized),
                };
                match self
                    .send_json_with_cid_and_token::<T>(
                        Method::GET,
                        url_without_cid,
                        &new_cid,
                        Some(&tok),
                    )
                    .await
                {
                    Ok(val) => Ok(val),
                    Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), _)) => {
                        Err(WebDiscoverRequestError::Unauthorized)
                    }
                    Err((_, e)) => Err(WebDiscoverRequestError::Other(if e.is_empty() {
                        first_err
                    } else {
                        e
                    })),
                }
            }
            Err((_, err)) => Err(WebDiscoverRequestError::Other(err)),
        }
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
