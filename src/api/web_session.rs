//! The listener's own SoundCloud web session, used when signed in without a gateway.
//!
//! SoundCloud access tokens live for about an hour and are renewed with a single-use refresh
//! token: every renewal returns the next one. Losing one link of that chain signs the listener
//! out, so this module makes sure that
//! - a renewal runs detached, and skipping a track cannot abandon it halfway;
//! - the new pair is on disk before anyone uses it, even while the window sits in the tray;
//! - only SoundCloud's explicit `invalid_grant` ends the session, never a network problem.
//!
//! Renewal happens right before a request that needs it. There are no background timers.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::CONTENT_TYPE;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::platform::secrets::{decode_base64, protect_secret, unprotect_secret};

const TOKEN_URL: &str = "https://secure.soundcloud.com/oauth/token";
const SIGN_OUT_URL: &str = "https://secure.soundcloud.com/sign-out";
const RENEW_LEAD_SECS: u64 = 120;
const RENEW_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_RETRY_DELAY: Duration = Duration::from_millis(600);
const SETTLE_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_TOKEN_LEN: usize = 8192;

/// Deliberately not `Debug`: these values are as good as a password.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct WebTokens {
    access: String,
    refresh: Option<String>,
}

impl WebTokens {
    pub fn new(access: &str, refresh: Option<&str>) -> Option<Self> {
        Some(Self {
            access: clean_token(access)?,
            refresh: refresh.and_then(clean_token),
        })
    }

    pub fn can_renew(&self) -> bool {
        self.refresh.is_some()
    }
}

fn clean_token(raw: &str) -> Option<String> {
    let token = raw.trim().trim_matches('"');
    let valid = (8..=MAX_TOKEN_LEN).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b',' | b'"'));
    valid.then(|| token.to_string())
}

#[derive(Deserialize)]
struct JwtClaims {
    exp: Option<u64>,
    client_id: Option<String>,
}

/// Reads the claims without checking the signature. Older `2-...` tokens carry none.
fn jwt_claims(token: &str) -> Option<JwtClaims> {
    let mut parts = token.split('.');
    let (_header, payload, _signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let mut b64 = payload.replace('-', "+").replace('_', "/");
    while !b64.len().is_multiple_of(4) {
        b64.push('=');
    }
    serde_json::from_slice(&decode_base64(&b64).ok()?).ok()
}

fn expires_within(token: &str, lead_secs: u64) -> bool {
    let Some(exp) = jwt_claims(token).and_then(|c| c.exp) else {
        return false;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    now + lead_secs >= exp
}

#[derive(Deserialize)]
struct RenewResponse {
    access_token: String,
    refresh_token: Option<String>,
}

enum RenewError {
    /// SoundCloud no longer accepts this refresh token.
    Ended,
    /// Anything else; the same refresh token is worth trying again later.
    Temporary(String),
}

type EndedCallback = Box<dyn Fn() + Send + Sync>;

struct Inner {
    path: PathBuf,
    token_url: String,
    tokens: RwLock<Option<WebTokens>>,
    gate: tokio::sync::Mutex<()>,
    on_ended: OnceLock<EndedCallback>,
}

#[derive(Clone)]
pub struct WebSession {
    inner: Arc<Inner>,
}

impl WebSession {
    pub fn load(path: PathBuf) -> Self {
        Self::with_token_url(path, TOKEN_URL.to_string())
    }

    pub(crate) fn with_token_url(path: PathBuf, token_url: String) -> Self {
        let tokens = read_tokens(&path);
        Self {
            inner: Arc::new(Inner {
                path,
                token_url,
                tokens: RwLock::new(tokens),
                gate: tokio::sync::Mutex::new(()),
                on_ended: OnceLock::new(),
            }),
        }
    }

    /// Called once SoundCloud has ended the session. Only the first callback is kept.
    pub fn on_ended(&self, callback: impl Fn() + Send + Sync + 'static) {
        let _ = self.inner.on_ended.set(Box::new(callback));
    }

    fn tokens(&self) -> Option<WebTokens> {
        self.inner
            .tokens
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_tokens(&self, tokens: Option<WebTokens>) {
        *self
            .inner
            .tokens
            .write()
            .unwrap_or_else(|e| e.into_inner()) = tokens;
    }

    pub fn is_active(&self) -> bool {
        self.inner
            .tokens
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub fn can_renew(&self) -> bool {
        self.tokens().is_some_and(|t| t.can_renew())
    }

    pub fn access(&self) -> Option<String> {
        self.tokens().map(|t| t.access)
    }

    /// Starts using a fresh sign-in. The session works even if it could not be saved.
    pub fn install(&self, tokens: WebTokens) -> Result<(), String> {
        let saved = write_tokens(&self.inner.path, &tokens);
        self.set_tokens(Some(tokens));
        saved
    }

    /// Forgets the session on this computer and returns its access token, if there was one.
    pub fn clear(&self) -> Option<String> {
        let old = self.access();
        self.set_tokens(None);
        let _ = fs::remove_file(&self.inner.path);
        old
    }

    /// Drops a session SoundCloud no longer accepts and tells the app about it.
    pub(crate) fn end(&self) {
        self.clear();
        if let Some(callback) = self.inner.on_ended.get() {
            callback();
        }
    }

    /// Access token for the next request, renewed first if it is about to expire.
    pub async fn usable_access(&self, http: &Client, web_client_id: &str) -> Option<String> {
        let tokens = self.tokens()?;
        if !tokens.can_renew() || !expires_within(&tokens.access, RENEW_LEAD_SECS) {
            return Some(tokens.access);
        }
        match self.renew(http, web_client_id, &tokens.access).await {
            Ok(fresh) => Some(fresh),
            // The old token may still be good for a moment; after `invalid_grant` there is none.
            Err(_) => self.access(),
        }
    }

    /// Replaces `stale` with a new access token. Concurrent callers share one renewal.
    pub async fn renew(
        &self,
        http: &Client,
        web_client_id: &str,
        stale: &str,
    ) -> Result<String, String> {
        let session = self.clone();
        let http = http.clone();
        let web_client_id = web_client_id.to_string();
        let stale = stale.to_string();
        // Spawned so that dropping the caller (a skipped track, a closed page) cannot cancel the
        // request after SoundCloud has already retired the old refresh token.
        tokio::spawn(async move { session.renew_exclusive(&http, &web_client_id, &stale).await })
            .await
            .map_err(|e| format!("Session renewal failed: {e}"))?
    }

    async fn renew_exclusive(
        &self,
        http: &Client,
        web_client_id: &str,
        stale: &str,
    ) -> Result<String, String> {
        let _gate = self.inner.gate.lock().await;
        let current = self.tokens().ok_or("Signed out")?;
        if current.access != stale {
            return Ok(current.access);
        }
        let refresh = current
            .refresh
            .clone()
            .ok_or("This session cannot be renewed")?;
        // A refresh token only works for the client it was issued to.
        let client_id = jwt_claims(&current.access)
            .and_then(|c| c.client_id)
            .unwrap_or_else(|| web_client_id.to_string());

        let answer = self.request_renewal(http, &client_id, &refresh).await;
        if self.tokens().as_ref() != Some(&current) {
            // Signed out or signed in again in the meantime.
            return self.access().ok_or_else(|| "Signed out".to_string());
        }
        match answer {
            Ok(response) => {
                let next = WebTokens::new(
                    &response.access_token,
                    Some(response.refresh_token.as_deref().unwrap_or(&refresh)),
                )
                .ok_or("SoundCloud returned an unusable token")?;
                let access = next.access.clone();
                let _ = self.install(next);
                Ok(access)
            }
            Err(RenewError::Ended) => {
                self.end();
                Err("SoundCloud ended this session".to_string())
            }
            Err(RenewError::Temporary(e)) => Err(format!("Session renewal failed: {e}")),
        }
    }

    async fn request_renewal(
        &self,
        http: &Client,
        client_id: &str,
        refresh: &str,
    ) -> Result<RenewResponse, RenewError> {
        let body = format!(
            "grant_type=refresh_token&client_id={}&refresh_token={}",
            urlencoding::encode(client_id),
            urlencoding::encode(refresh),
        );
        let send = || {
            http.post(&self.inner.token_url)
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .timeout(RENEW_TIMEOUT)
                .body(body.clone())
                .send()
        };
        let sent = match send().await {
            // Nothing reached the server, so the refresh token is certainly still unused.
            Err(e) if e.is_connect() => {
                tokio::time::sleep(CONNECT_RETRY_DELAY).await;
                send().await
            }
            other => other,
        };
        let response = sent.map_err(|e| RenewError::Temporary(format!("network error: {e}")))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| RenewError::Temporary(format!("network error: {e}")))?;
        if status.is_success() {
            return serde_json::from_str(&text)
                .map_err(|_| RenewError::Temporary("unexpected answer".to_string()));
        }
        let error = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("error")?.as_str().map(str::to_string));
        if error.as_deref() == Some("invalid_grant") {
            Err(RenewError::Ended)
        } else {
            Err(RenewError::Temporary(format!("HTTP {status}")))
        }
    }

    /// Lets a renewal in flight finish before the app exits.
    pub async fn settle(&self) {
        let _ = tokio::time::timeout(SETTLE_TIMEOUT, self.inner.gate.lock()).await;
    }
}

/// Best-effort sign-out on SoundCloud's side for a token that is no longer kept here.
pub async fn revoke(http: &Client, access: &str) {
    let _ = http
        .post(SIGN_OUT_URL)
        .timeout(Duration::from_secs(6))
        .json(&serde_json::json!({ "access_token": access }))
        .send()
        .await;
}

fn read_tokens(path: &Path) -> Option<WebTokens> {
    let sealed = fs::read_to_string(path).ok()?;
    let json = unprotect_secret(sealed.trim()).ok()?;
    let raw: WebTokens = serde_json::from_str(&json).ok()?;
    WebTokens::new(&raw.access, raw.refresh.as_deref())
}

fn write_tokens(path: &Path, tokens: &WebTokens) -> Result<(), String> {
    let json = serde_json::to_string(tokens).map_err(|e| e.to_string())?;
    let sealed = protect_secret(&json)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    write_private(&tmp, sealed.as_bytes())
        .and_then(|()| fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("Failed to save the session: {e}")
        })
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const LIVE_JWT: &str = "h.eyJjbGllbnRfaWQiOiJqd3RfY2xpZW50IiwiZXhwIjo5OTk5OTk5OTk5fQ.s";
    const EXPIRED_JWT: &str = "h.eyJjbGllbnRfaWQiOiJqd3RfY2xpZW50IiwiZXhwIjoxMDAwfQ.s";

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rustcloud_{name}_{}.dat", std::process::id()))
    }

    /// Answers every token request with `body` after `delay` and records what was sent.
    fn token_server(
        status: &'static str,
        body: &'static str,
        delay: Duration,
    ) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(std::sync::Mutex::new(String::new()));
        let (counter, log) = (hits.clone(), seen.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut request = String::new();
                let mut buf = [0u8; 4096];
                while !request.contains("refresh_token=") {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    request.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
                counter.fetch_add(1, Ordering::SeqCst);
                log.lock().unwrap().push_str(&request);
                std::thread::sleep(delay);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (url, hits, seen)
    }

    fn signed_in(name: &str, url: String, access: &str) -> (WebSession, PathBuf) {
        let path = temp_path(name);
        let _ = fs::remove_file(&path);
        let session = WebSession::with_token_url(path.clone(), url);
        let tokens = WebTokens::new(access, Some("refresh_one")).unwrap();
        session.install(tokens).unwrap();
        (session, path)
    }

    #[test]
    fn reads_expiry_and_client_from_jwt_but_not_from_legacy_tokens() {
        assert!(expires_within(EXPIRED_JWT, 0));
        assert!(!expires_within(LIVE_JWT, RENEW_LEAD_SECS));
        assert_eq!(
            jwt_claims(LIVE_JWT).and_then(|c| c.client_id).as_deref(),
            Some("jwt_client")
        );
        assert!(!expires_within("2-298612-123456-AbCdEf", u64::MAX / 2));
    }

    #[test]
    fn rejects_unusable_tokens() {
        assert!(WebTokens::new("short", None).is_none());
        assert!(WebTokens::new("has space inside", None).is_none());
        assert!(WebTokens::new("good_token_1;evil=1", None).is_none());
        assert!(WebTokens::new(&"a".repeat(1200), None).is_some());
    }

    #[test]
    fn saved_session_is_sealed_and_survives_a_restart() {
        let (session, path) = signed_in("sealed", TOKEN_URL.to_string(), LIVE_JWT);
        let on_disk = fs::read_to_string(&path).unwrap();
        if cfg!(target_os = "windows") {
            assert!(!on_disk.contains("refresh_one"));
        }
        let reopened = WebSession::load(path.clone());
        assert_eq!(reopened.access().as_deref(), Some(LIVE_JWT));
        assert!(reopened.can_renew());

        session.clear();
        assert!(!path.exists());
        assert!(!WebSession::load(path).is_active());
    }

    #[tokio::test]
    async fn concurrent_requests_share_one_renewal_and_save_the_next_pair() {
        let (url, hits, seen) = token_server(
            "200 OK",
            r#"{"access_token":"access_two","refresh_token":"refresh_two"}"#,
            Duration::from_millis(60),
        );
        let (session, path) = signed_in("shared", url, EXPIRED_JWT);
        let http = Client::new();
        let (a, b, c) = tokio::join!(
            session.usable_access(&http, "web"),
            session.usable_access(&http, "web"),
            session.usable_access(&http, "web"),
        );
        assert_eq!((a.as_deref(), &a, &a), (Some("access_two"), &b, &c));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        let request = seen.lock().unwrap().clone();
        assert!(request.contains("client_id=jwt_client"));
        assert!(request.contains("refresh_token=refresh_one"));

        let reopened = WebSession::load(path.clone()).tokens().unwrap();
        assert!(reopened == WebTokens::new("access_two", Some("refresh_two")).unwrap());
        let _ = fs::remove_file(path);
    }

    #[tokio::test]
    async fn abandoned_caller_does_not_abandon_the_renewal() {
        let (url, _, _) = token_server(
            "200 OK",
            r#"{"access_token":"access_two","refresh_token":"refresh_two"}"#,
            Duration::from_millis(150),
        );
        let (session, path) = signed_in("abandoned", url, EXPIRED_JWT);
        let http = Client::new();
        let dropped = tokio::time::timeout(
            Duration::from_millis(40),
            session.usable_access(&http, "web"),
        )
        .await;
        assert!(dropped.is_err());

        session.settle().await;
        assert!(
            WebSession::load(path.clone()).tokens()
                == WebTokens::new("access_two", Some("refresh_two"))
        );
        let _ = fs::remove_file(path);
    }

    #[tokio::test]
    async fn only_invalid_grant_ends_the_session() {
        for (name, status, body) in [
            ("busy", "503 Service Unavailable", ""),
            ("unauthorized", "401 Unauthorized", r#"{"error":"invalid_client"}"#),
            ("garbled", "200 OK", "<html>"),
        ] {
            let (url, _, _) = token_server(status, body, Duration::ZERO);
            let (session, path) = signed_in(name, url, EXPIRED_JWT);
            let result = session.renew(&Client::new(), "web", EXPIRED_JWT).await;
            assert!(result.is_err());
            assert!(session.can_renew(), "{name} must not sign out");
            assert!(path.exists());
            let _ = fs::remove_file(path);
        }

        let (url, _, _) = token_server(
            "400 Bad Request",
            r#"{"error":"invalid_grant"}"#,
            Duration::ZERO,
        );
        let (session, path) = signed_in("ended", url, EXPIRED_JWT);
        let notified = Arc::new(AtomicUsize::new(0));
        let counter = notified.clone();
        session.on_ended(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(session.usable_access(&Client::new(), "web").await, None);
        assert_eq!(notified.load(Ordering::SeqCst), 1);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn renewal_finishing_after_sign_out_does_not_bring_the_session_back() {
        let (url, _, _) = token_server(
            "200 OK",
            r#"{"access_token":"access_two","refresh_token":"refresh_two"}"#,
            Duration::from_millis(120),
        );
        let (session, path) = signed_in("signed_out", url, EXPIRED_JWT);
        let http = Client::new();
        let (renewed, ()) = tokio::join!(session.usable_access(&http, "web"), async {
            tokio::time::sleep(Duration::from_millis(40)).await;
            session.clear();
        });
        assert_eq!(renewed, None);
        assert!(!session.is_active());
        assert!(!path.exists());
    }
}
