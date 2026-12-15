//! One-click browser SoundCloud OAuth ("Allow") flow and local Firefox-family cookie import.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender as CbSender;
use reqwest::{Client, Method};
use serde::Deserialize;

use crate::api::auth::map_scnative_me;
use crate::api::{FALLBACK_OAUTH_API_HOSTS, MOTLY_AUTH_API_HOST};
use crate::models::{AppEvent, User};

const OAUTH_POLL_INTERVAL_MS: u64 = 800;
const OAUTH_TIMEOUT_SECS: u64 = 180;
const PRIMARY_WITH_FALLBACK_HOSTS: &[&str] = &[
    MOTLY_AUTH_API_HOST,
    "https://api.scdinternal.site",
    "https://api.scnative.space",
];

/// Controls whether browser OAuth starts with `motlysuana.org` (+ auto-fallback)
/// or skips straight to legacy backup OAuth servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OAuthLoginMode {
    PrimaryWithFallback,
    #[allow(dead_code)]
    FallbackOnly,
}

pub fn login_candidate_hosts(mode: OAuthLoginMode) -> &'static [&'static str] {
    match mode {
        OAuthLoginMode::PrimaryWithFallback => PRIMARY_WITH_FALLBACK_HOSTS,
        OAuthLoginMode::FallbackOnly => FALLBACK_OAUTH_API_HOSTS,
    }
}

#[derive(Debug, Deserialize)]
struct StartLoginResponse {
    url: String,
    #[serde(alias = "loginRequestId", alias = "login_request_id")]
    login_request_id: String,
}

#[derive(Debug, Deserialize)]
struct LoginStatusResponse {
    status: String,
    #[serde(alias = "session_id", alias = "sessionId")]
    session_id: Option<String>,
    error: Option<String>,
}

/// Runs the one-click SoundCloud browser OAuth flow:
/// fetches an authorize URL (trying `motlysuana.org` first unless `FallbackOnly`),
/// opens the user's browser so they can click "Allow", and polls for completion before `/me`.
pub async fn run_browser_oauth_flow(
    http: Client,
    mode: OAuthLoginMode,
    cancel: Arc<AtomicBool>,
    flow_gen: u64,
    event_tx: CbSender<AppEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let mut started: Option<(&'static str, StartLoginResponse)> = None;
    let mut last_err = "Could not reach OAuth login endpoint".to_string();

    for &host in login_candidate_hosts(mode) {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let endpoint = format!("{host}/auth/login");
        match http.get(&endpoint).timeout(Duration::from_secs(8)).send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<StartLoginResponse>().await {
                Ok(parsed) => {
                    started = Some((host, parsed));
                    break;
                }
                Err(e) => {
                    last_err = format!("Login endpoint JSON decode error: {e}");
                }
            },
            Ok(resp) => {
                last_err = format!("Login endpoint returned HTTP {}", resp.status());
            }
            Err(e) => {
                last_err = format!("Login request failed: {e}");
            }
        }
    }

    let Some((active_host, login)) = started else {
        let _ = event_tx.send(AppEvent::AuthFailed(last_err));
        wake();
        return;
    };

    let _ = webbrowser::open(&login.url);
    let _ = event_tx.send(AppEvent::OAuthLoginUrlReady {
        auth_url: login.url,
        api_host: active_host.to_string(),
        flow_gen,
    });
    wake();

    let status_url = format!(
        "{active_host}/auth/login/status?id={}",
        urlencoding::encode(&login.login_request_id)
    );
    let deadline = Instant::now() + Duration::from_secs(OAUTH_TIMEOUT_SECS);

    loop {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        if Instant::now() >= deadline {
            let _ = event_tx.send(AppEvent::AuthFailed(
                "Browser sign-in timed out after 3 minutes".to_string(),
            ));
            wake();
            return;
        }

        tokio::time::sleep(Duration::from_millis(OAUTH_POLL_INTERVAL_MS)).await;
        if cancel.load(Ordering::Acquire) {
            return;
        }

        let Ok(resp) = http.get(&status_url).timeout(Duration::from_secs(8)).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(st) = resp.json::<LoginStatusResponse>().await else {
            continue;
        };

        match st.status.as_str() {
            "completed" => {
                let Some(session_id) = st.session_id.filter(|s| !s.is_empty()) else {
                    let _ = event_tx.send(AppEvent::AuthFailed(
                        "OAuth completed without a session ID".to_string(),
                    ));
                    wake();
                    return;
                };
                match fetch_scnative_me(&http, active_host, &session_id).await {
                    Ok(user) => {
                        let _ = event_tx.send(AppEvent::OAuthSessionCompleted {
                            session_id,
                            api_host: active_host.to_string(),
                            user,
                            flow_gen,
                        });
                        wake();
                        return;
                    }
                    Err(e) => {
                        let _ = event_tx.send(AppEvent::AuthFailed(format!(
                            "Failed to load profile after sign-in: {e}"
                        )));
                        wake();
                        return;
                    }
                }
            }
            "failed" | "expired" => {
                let msg = st
                    .error
                    .unwrap_or_else(|| format!("Browser sign-in {}", st.status));
                let _ = event_tx.send(AppEvent::AuthFailed(msg));
                wake();
                return;
            }
            _ => {}
        }
    }
}

pub(crate) async fn fetch_scnative_me(
    http: &Client,
    host: &str,
    session_id: &str,
) -> Result<User, String> {
    let url = format!("{host}/me");
    let resp = http
        .request(Method::GET, &url)
        .header("x-session-id", session_id)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let val: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("JSON decode error: {e}"))?;
    map_scnative_me(&val)
}

/// Scans local Firefox / LibreWolf / Zen / Floorp profile directories (read-only temp copy)
/// for an active SoundCloud `oauth_token` (`2-...`) cookie without locking the running browser.
pub fn import_firefox_oauth_token() -> Option<String> {
    let mut roots = Vec::<PathBuf>::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let base = PathBuf::from(appdata);
        roots.push(base.join("Mozilla").join("Firefox").join("Profiles"));
        roots.push(base.join("zen").join("Profiles"));
        roots.push(base.join("librewolf").join("Profiles"));
        roots.push(base.join("Floorp").join("Profiles"));
        roots.push(base.join("Waterfox").join("Profiles"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let base = PathBuf::from(home);
        roots.push(base.join(".mozilla").join("firefox"));
        roots.push(base.join(".zen"));
        roots.push(base.join(".librewolf"));
    }

    let mut db_files = Vec::new();
    for root in roots {
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let db = entry.path().join("cookies.sqlite");
                if db.is_file() {
                    let modified = db
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    db_files.push((modified, db));
                }
            }
        }
    }

    // Prefer the most recently modified browser profile first.
    db_files.sort_by_key(|a| std::cmp::Reverse(a.0));

    for (_, db_path) in db_files {
        for candidate_path in [db_path.with_file_name("cookies.sqlite-wal"), db_path] {
            if !candidate_path.is_file() {
                continue;
            }
            let tmp = std::env::temp_dir().join(format!(
                "motly_sc_cookies_{}.tmp",
                std::process::id()
            ));
            let copy_ok = fs::copy(&candidate_path, &tmp).is_ok();
            let bytes = if copy_ok {
                let data = fs::read(&tmp).ok();
                let _ = fs::remove_file(&tmp);
                data
            } else {
                fs::read(&candidate_path).ok()
            };
            if let Some(raw) = bytes {
                if let Some(tok) = scan_bytes_for_oauth_token(&raw) {
                    return Some(tok);
                }
            }
        }
    }
    None
}

/// Scans binary SQLite cookie records for a valid SoundCloud `oauth_token` string near `oauth_token`.
pub fn scan_bytes_for_oauth_token(raw: &[u8]) -> Option<String> {
    let mut search_from = 0usize;
    let needle = b"oauth_token";
    let mut best: Option<String> = None;

    while let Some(rel) = raw[search_from..].windows(needle.len()).position(|w| w == needle) {
        let pos = search_from + rel;
        let win_end = (pos + 220).min(raw.len());
        let win = &raw[pos..win_end];
        let text = String::from_utf8_lossy(win);
        if let Some(tok) = crate::config::extract_smart_token(&text) {
            if tok.starts_with("2-") {
                best = Some(tok);
            }
        }
        search_from = pos + needle.len();
    }

    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_sqlite_like_payload_for_soundcloud_oauth_token() {
        let mut fake_sqlite = b"random header noise ".to_vec();
        fake_sqlite.extend_from_slice(b"oauth_token\x02\x002-298612-102030-ValidToken9999\x00soundcloud.com");
        assert_eq!(
            scan_bytes_for_oauth_token(&fake_sqlite).as_deref(),
            Some("2-298612-102030-ValidToken9999")
        );
    }

    #[test]
    fn oauth_dtos_parse_both_motly_snake_case_and_legacy_camel_case() {
        let start: StartLoginResponse = serde_json::from_str(
            r#"{"url":"https://secure.soundcloud.com/authorize?state=s1","loginRequestId":"s1"}"#,
        )
        .expect("StartLoginResponse camelCase");
        assert_eq!(start.login_request_id, "s1");

        let start_snake: StartLoginResponse = serde_json::from_str(
            r#"{"url":"https://secure.soundcloud.com/authorize?state=s2","login_request_id":"s2"}"#,
        )
        .expect("StartLoginResponse snake_case");
        assert_eq!(start_snake.login_request_id, "s2");

        let motly_status: LoginStatusResponse = serde_json::from_str(
            r#"{"status":"completed","session_id":"motly_sid_123"}"#,
        )
        .expect("motly-auth-api snake_case session_id");
        assert_eq!(motly_status.status, "completed");
        assert_eq!(motly_status.session_id.as_deref(), Some("motly_sid_123"));

        let legacy_status: LoginStatusResponse = serde_json::from_str(
            r#"{"status":"completed","sessionId":"legacy_sid_456"}"#,
        )
        .expect("legacy camelCase sessionId");
        assert_eq!(legacy_status.session_id.as_deref(), Some("legacy_sid_456"));
    }

    #[test]
    fn login_candidate_hosts_prioritizes_motly_primary_and_supports_manual_fallback() {
        let primary = login_candidate_hosts(OAuthLoginMode::PrimaryWithFallback);
        assert_eq!(primary[0], MOTLY_AUTH_API_HOST);
        assert!(primary.len() >= 3);

        let fallback = login_candidate_hosts(OAuthLoginMode::FallbackOnly);
        assert_eq!(fallback, FALLBACK_OAUTH_API_HOSTS);
        assert!(!fallback.contains(&MOTLY_AUTH_API_HOST));
    }
}
