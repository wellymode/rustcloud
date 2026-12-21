//! One-click browser SoundCloud OAuth 2.1 (PKCE) login flow via an OAuth gateway
//! (`motlysuana.org` primary — 90-day auto-refreshing sessions + `/discover/*` proxy —
//! or user-configured / backup gateway hosts).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender as CbSender;
use reqwest::{Client, Method};
use serde::Deserialize;

use crate::api::auth::map_me_value;
use crate::api::{FALLBACK_OAUTH_API_HOSTS, MOTLY_AUTH_API_HOST};
use crate::config::normalize_oauth_api_host;
use crate::models::{AppEvent, User};

const OAUTH_POLL_INTERVAL_MS: u64 = 900;
const OAUTH_TIMEOUT_SECS: u64 = 180;

/// Builds the ordered list of OAuth gateway candidate hosts for a fresh browser sign-in.
/// `motlysuana.org` leads the built-in list because it keeps 90-day AES-GCM auto-refreshing
/// sessions AND proxies SoundCloud's `/discover/selections`, `/discover/system-playlists/{urn}`,
/// `/discover/play-history`, and `/me/feed/tracks`.
pub fn login_candidate_hosts(custom_host: Option<&str>) -> Vec<String> {
    let mut hosts = Vec::with_capacity(4);
    if let Some(custom) = custom_host.and_then(normalize_oauth_api_host) {
        hosts.push(custom);
    }
    if !hosts.iter().any(|h| h == MOTLY_AUTH_API_HOST) {
        hosts.push(MOTLY_AUTH_API_HOST.to_string());
    }
    for &fallback in FALLBACK_OAUTH_API_HOSTS {
        if !hosts.iter().any(|h| h == fallback) {
            hosts.push(fallback.to_string());
        }
    }
    hosts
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

/// Runs the one-click SoundCloud browser OAuth 2.1 flow:
/// fetches an authorize URL (trying `custom_host`, then `motlysuana.org`, then fallbacks),
/// opens the user's browser so they can click "Allow", and polls for completion before `/me`.
pub async fn run_browser_oauth_flow(
    http: Client,
    custom_host: Option<String>,
    cancel: Arc<AtomicBool>,
    flow_gen: u64,
    event_tx: CbSender<AppEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let mut started: Option<(String, StartLoginResponse)> = None;
    let mut last_err = "Could not reach OAuth login gateway".to_string();

    for host in login_candidate_hosts(custom_host.as_deref()) {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let endpoint = format!("{host}/auth/login");
        match http
            .get(&endpoint)
            .timeout(Duration::from_secs(8))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                match resp.json::<StartLoginResponse>().await {
                    Ok(parsed) => {
                        started = Some((host, parsed));
                        break;
                    }
                    Err(e) => {
                        last_err = format!("Login gateway JSON decode error: {e}");
                    }
                }
            }
            Ok(resp) => {
                last_err = format!("Login gateway returned HTTP {}", resp.status());
            }
            Err(e) => {
                last_err = format!("Login gateway request failed: {e}");
            }
        }
    }

    let Some((active_host, login)) = started else {
        let _ = event_tx.send(AppEvent::AuthFailed {
            error: last_err,
            from_saved_session: false,
        });
        wake();
        return;
    };

    let _ = webbrowser::open(&login.url);
    let _ = event_tx.send(AppEvent::OAuthLoginUrlReady {
        auth_url: login.url,
        api_host: active_host.clone(),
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
            let _ = event_tx.send(AppEvent::AuthFailed {
                error: "Browser sign-in timed out after 3 minutes".to_string(),
                from_saved_session: false,
            });
            wake();
            return;
        }

        tokio::time::sleep(Duration::from_millis(OAUTH_POLL_INTERVAL_MS)).await;
        if cancel.load(Ordering::Acquire) {
            return;
        }

        let Ok(resp) = http
            .get(&status_url)
            .timeout(Duration::from_secs(8))
            .send()
            .await
        else {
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
                    let _ = event_tx.send(AppEvent::AuthFailed {
                        error: "OAuth completed without a session ID".to_string(),
                        from_saved_session: false,
                    });
                    wake();
                    return;
                };
                match fetch_gateway_me(&http, &active_host, &session_id).await {
                    Ok(user) => {
                        let _ = event_tx.send(AppEvent::OAuthSessionCompleted {
                            session_id,
                            api_host: active_host,
                            user,
                            flow_gen,
                        });
                        wake();
                        return;
                    }
                    Err(e) => {
                        let _ = event_tx.send(AppEvent::AuthFailed {
                            error: format!("Failed to load profile after sign-in: {e}"),
                            from_saved_session: false,
                        });
                        wake();
                        return;
                    }
                }
            }
            "failed" | "expired" => {
                let msg = st
                    .error
                    .unwrap_or_else(|| format!("Browser sign-in {}", st.status));
                let _ = event_tx.send(AppEvent::AuthFailed {
                    error: msg,
                    from_saved_session: false,
                });
                wake();
                return;
            }
            _ => {}
        }
    }
}

pub(crate) async fn fetch_gateway_me(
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
    map_me_value(&val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth_dtos_parse_both_motly_and_legacy_shapes() {
        let start: StartLoginResponse = serde_json::from_str(
            r#"{"url":"https://secure.soundcloud.com/authorize?state=s1","loginRequestId":"s1"}"#,
        )
        .expect("camelCase");
        assert_eq!(start.login_request_id, "s1");

        let start_snake: StartLoginResponse = serde_json::from_str(
            r#"{"url":"https://secure.soundcloud.com/authorize?state=s2","login_request_id":"s2"}"#,
        )
        .expect("snake_case");
        assert_eq!(start_snake.login_request_id, "s2");

        let motly_status: LoginStatusResponse = serde_json::from_str(
            r#"{"status":"completed","session_id":"motly_sid_123"}"#,
        )
        .expect("snake_case session_id");
        assert_eq!(motly_status.session_id.as_deref(), Some("motly_sid_123"));

        let legacy_status: LoginStatusResponse = serde_json::from_str(
            r#"{"status":"completed","sessionId":"legacy_sid_456"}"#,
        )
        .expect("camelCase sessionId");
        assert_eq!(legacy_status.session_id.as_deref(), Some("legacy_sid_456"));
    }

    #[test]
    fn login_candidate_hosts_prioritizes_custom_then_motly_then_fallbacks() {
        let default_hosts = login_candidate_hosts(None);
        assert_eq!(default_hosts[0], MOTLY_AUTH_API_HOST);
        assert!(default_hosts.len() >= 3);

        let custom_hosts = login_candidate_hosts(Some("https://auth.example.com/"));
        assert_eq!(custom_hosts[0], "https://auth.example.com");
        assert_eq!(custom_hosts[1], MOTLY_AUTH_API_HOST);
    }
}
