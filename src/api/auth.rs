use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::header::{HeaderMap, ACCEPT, CONTENT_TYPE, COOKIE, ORIGIN, REFERER, SET_COOKIE};
use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;

use crate::api::catalog::normalize_nfc;
use crate::api::{SoundCloudClient, SC_API_V2, SC_BASE_URL};
use crate::config::normalize_oauth_token;
use crate::models::User;

const SC_SECURE_OAUTH_TOKEN_URL: &str = "https://secure.soundcloud.com/oauth/token";
const SC_WEB_REFRESH_URLS: &[&str] = &[
    "https://soundcloud.com/-/refresh-token",
    "https://soundcloud.com/n/api/refresh-token",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JwtClaims {
    pub client_id: Option<String>,
    pub exp: Option<u64>,
}

/// Zero-dependency RFC 4648 base64 / base64url decoder for inspecting JWT claims.
fn decode_base64url(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4 + 3);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;

    for &b in bytes {
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

/// Parses unverified JWT claims (`client_id`, `exp`) from a SoundCloud web `oauth_token`.
/// Returns `None` for non-JWT tokens (e.g. classic `2-...` tokens).
pub(crate) fn parse_jwt_claims(token: &str) -> Option<JwtClaims> {
    let mut parts = token.trim().split('.');
    let _header = parts.next()?;
    let payload_b64 = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some() || payload_b64.is_empty() {
        return None;
    }
    let decoded = decode_base64url(payload_b64)?;
    let val: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
    let obj = val.as_object()?;
    let client_id = obj
        .get("client_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let exp = obj.get("exp").and_then(|v| v.as_u64());
    if client_id.is_none() && exp.is_none() {
        return None;
    }
    Some(JwtClaims { client_id, exp })
}

/// Returns `true` when `token` is a JWT whose `exp` is within `lead_secs` of now.
pub(crate) fn is_jwt_expiring_soon(token: &str, lead_secs: u64) -> bool {
    let Some(exp) = parse_jwt_claims(token).and_then(|c| c.exp) else {
        return false;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    now.saturating_add(lead_secs) >= exp
}

/// Extracts a cookie value from HTTP `Set-Cookie` response headers.
pub(crate) fn extract_set_cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    for val in headers.get_all(SET_COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        let first_part = raw.split(';').next().unwrap_or("").trim();
        let Some((k, v)) = first_part.split_once('=') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case(name) {
            if let Some(clean) = normalize_oauth_token(v.trim()) {
                return Some(clean);
            }
        }
    }
    None
}

#[derive(Debug, Deserialize)]
struct OAuthTokenRefreshResponse {
    access_token: Option<String>,
    oauth_token: Option<String>,
    refresh_token: Option<String>,
    oauth_refresh_token: Option<String>,
}

enum RefreshAttemptError {
    Rejected(String),
    Transient(String),
}

fn detect_go_plus_product(prod_id: &str, prod_name: &str) -> (bool, Option<String>) {
    let id_trimmed = prod_id.trim();
    let id_lower = id_trimmed.to_ascii_lowercase();
    let name_trimmed = prod_name.trim();
    let name_lower = name_trimmed.to_ascii_lowercase();

    if id_lower == "consumer-high-tier"
        || id_lower.contains("high-tier")
        || id_lower.contains("high_tier")
    {
        let label = if !name_trimmed.is_empty() && name_trimmed != id_trimmed {
            name_trimmed.to_string()
        } else {
            "SoundCloud Go+".to_string()
        };
        return (true, Some(label));
    }

    if id_lower == "consumer-mid-tier"
        || id_lower.contains("mid-tier")
        || id_lower.contains("mid_tier")
    {
        let label = if !name_trimmed.is_empty() && name_trimmed != id_trimmed {
            name_trimmed.to_string()
        } else {
            "SoundCloud Go".to_string()
        };
        return (false, Some(label));
    }

    let go_plus = id_lower.contains("high")
        || id_lower.contains("go+")
        || id_lower.contains("go")
        || id_lower.contains("pro")
        || name_lower.contains("go+");
    let label = if !name_trimmed.is_empty() {
        Some(name_trimmed.to_string())
    } else if !id_trimmed.is_empty() {
        Some(id_trimmed.to_string())
    } else {
        None
    };
    (go_plus, label)
}

fn collect_product_value(
    prod: &serde_json::Value,
    is_go_plus: &mut bool,
    plan_name: &mut Option<String>,
) {
    let prod_id = prod.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let prod_name = prod.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let (go_plus, label) = detect_go_plus_product(prod_id, prod_name);
    if go_plus {
        *is_go_plus = true;
        if let Some(lbl) = label {
            *plan_name = Some(lbl);
        }
    } else if plan_name.is_none() {
        *plan_name = label;
    }
}

fn skip_ws(s: &str) -> &str {
    s.trim_start_matches(|c: char| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

fn consume_literal<'a>(s: &'a str, lit: &str) -> Option<&'a str> {
    skip_ws(s).strip_prefix(lit)
}

/// Extracted public web bootstrap metadata from `https://soundcloud.com`.
#[derive(Debug, Clone)]
pub(crate) struct ClientBootstrap {
    pub client_id: String,
    pub app_version: Option<String>,
    pub anonymous_id: Option<String>,
}

/// Pulls SoundCloud's public web `client_id` from `window.__sc_hydration` HTML.
pub fn extract_client_id_from_hydration(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(idx) = rest.find("\"hydratable\"") {
        let after = &rest[idx + "\"hydratable\"".len()..];
        if let Some(s) = consume_literal(after, ":")
            .and_then(|s| consume_literal(s, "\"apiClient\""))
            .and_then(|s| consume_literal(s, ","))
            .and_then(|s| consume_literal(s, "\"data\""))
            .and_then(|s| consume_literal(s, ":"))
            .and_then(|s| consume_literal(s, "{"))
            .and_then(|s| consume_literal(s, "\"id\""))
            .and_then(|s| consume_literal(s, ":"))
            .and_then(|s| consume_literal(s, "\""))
        {
            if let Some(end) = s.find('"') {
                if end > 0 {
                    return Some(s[..end].to_string());
                }
            }
        }
        rest = after;
    }
    None
}

/// Pulls SoundCloud's `window.__sc_version` numeric build identifier from homepage HTML.
pub fn extract_app_version_from_html(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(idx) = rest.find("__sc_version") {
        let after = &rest[idx + "__sc_version".len()..];
        if let Some(after_eq) = consume_literal(after, "=") {
            let trimmed = skip_ws(after_eq);
            if let Some(inner) = trimmed.strip_prefix('"').or_else(|| trimmed.strip_prefix('\'')) {
                let q = trimmed.as_bytes()[0] as char;
                if let Some(end) = inner.find(q) {
                    let cand = inner[..end].trim().trim_end_matches('!');
                    if !cand.is_empty() && cand.bytes().all(|b| b.is_ascii_digit()) {
                        return Some(cand.to_string());
                    }
                }
            }
        }
        rest = after;
    }
    None
}

/// Pulls SoundCloud's `anonymousId` string (`NNNNNN-NNNNNN-NNNNNN-NNNNNN`) from hydration HTML.
pub fn extract_anonymous_id_from_hydration(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(idx) = rest.find("\"hydratable\"") {
        let after = &rest[idx + "\"hydratable\"".len()..];
        if let Some(s) = consume_literal(after, ":")
            .and_then(|s| consume_literal(s, "\"anonymousId\""))
            .and_then(|s| consume_literal(s, ","))
            .and_then(|s| consume_literal(s, "\"data\""))
            .and_then(|s| consume_literal(s, ":"))
            .and_then(|s| consume_literal(s, "\""))
        {
            if let Some(end) = s.find('"') {
                let cand = s[..end].trim();
                if !cand.is_empty() && cand != "undefined" {
                    return Some(cand.to_string());
                }
            }
        }
        rest = after;
    }
    None
}

/// Fallback: extracts SoundCloud asset script URLs from the homepage HTML.
fn extract_asset_script_urls(html: &str) -> Vec<String> {
    const PREFIX: &str = "src=\"https://a-v2.sndcdn.com/assets/";
    let mut urls = Vec::new();
    let mut rest = html;
    while let Some(idx) = rest.find(PREFIX) {
        let url_start = idx + 5; // skip `src="`
        let after = &rest[url_start..];
        if let Some(end) = after.find('"') {
            let url = &after[..end];
            if url.ends_with(".js") {
                urls.push(url.to_string());
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    urls
}

/// Fallback: extracts `client_id:"..."` from a SoundCloud JS asset bundle.
pub fn extract_client_id_from_js(js: &str) -> Option<String> {
    let mut rest = js;
    while let Some(idx) = rest.find("client_id") {
        let after = &rest[idx + "client_id".len()..];
        if let Some(after_colon) = consume_literal(after, ":") {
            let trimmed = skip_ws(after_colon);
            let quote = trimmed.as_bytes().first().copied();
            if quote == Some(b'"') || quote == Some(b'\'') {
                let q = quote.unwrap() as char;
                let inner = &trimmed[1..];
                if let Some(end) = inner.find(q) {
                    let cand = &inner[..end];
                    if (24..=40).contains(&cand.len())
                        && cand.bytes().all(|b| b.is_ascii_alphanumeric())
                    {
                        return Some(cand.to_string());
                    }
                }
            }
        }
        rest = after;
    }
    None
}

pub(crate) async fn scrape_client_bootstrap(client: &Client) -> Result<ClientBootstrap, String> {
    let html = client
        .get(SC_BASE_URL)
        .send()
        .await
        .map_err(|e| format!("Failed to reach soundcloud.com: {e}"))?
        .text()
        .await
        .map_err(|e| format!("Failed to read soundcloud.com body: {e}"))?;

    let app_version = extract_app_version_from_html(&html);
    let anonymous_id = extract_anonymous_id_from_hydration(&html);

    if let Some(cid) = extract_client_id_from_hydration(&html) {
        return Ok(ClientBootstrap {
            client_id: cid,
            app_version,
            anonymous_id,
        });
    }

    // Fallback to scanning the last few JS asset bundles (where SoundCloud keeps config).
    let scripts = extract_asset_script_urls(&html);
    for script_url in scripts.into_iter().rev().take(6) {
        let Ok(resp) = client.get(&script_url).send().await else {
            continue;
        };
        let Ok(js) = resp.text().await else {
            continue;
        };
        if let Some(cid) = extract_client_id_from_js(&js) {
            return Ok(ClientBootstrap {
                client_id: cid,
                app_version,
                anonymous_id,
            });
        }
    }

    Err("Could not extract SoundCloud client_id from homepage".to_string())
}

/// Maps a SoundCloud `api-v2` `/me` JSON payload into our `User` model.
pub(crate) fn map_me_value(val: &serde_json::Value) -> Result<User, String> {
    let id = val
        .get("id")
        .and_then(|v| v.as_u64())
        .or_else(|| {
            val.get("urn")
                .and_then(|v| v.as_str())
                .and_then(|u| u.rsplit(':').next())
                .and_then(|s| s.parse::<u64>().ok())
        })
        .ok_or_else(|| "OAuth /me response missing user ID".to_string())?;
    let username = val
        .get("username")
        .and_then(|v| v.as_str())
        .map(normalize_nfc)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("User {id}"));
    let plan_raw = val
        .get("plan")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("Free"))
        .map(str::to_string);
    let mut is_go_plus = plan_raw
        .as_deref()
        .is_some_and(|p| {
            let l = p.to_lowercase();
            l.contains("go+") || l.contains("pro") || l.contains("high") || l.contains("next")
        });
    let mut subscription_plan = plan_raw;
    if let Some(prod) = val
        .get("consumer_subscription")
        .and_then(|sub| sub.get("product"))
    {
        collect_product_value(prod, &mut is_go_plus, &mut subscription_plan);
    }
    for key in ["consumer_subscriptions", "subscriptions"] {
        if let Some(subs) = val.get(key).and_then(|v| v.as_array()) {
            for sub in subs {
                if let Some(prod) = sub.get("product") {
                    collect_product_value(prod, &mut is_go_plus, &mut subscription_plan);
                }
            }
        }
    }

    let analytics_id = val
        .get("analytics_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    Ok(User {
        id,
        urn: val
            .get("urn")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| Some(format!("soundcloud:users:{id}"))),
        analytics_id,
        username,
        avatar_url: val
            .get("avatar_url")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        permalink_url: val
            .get("permalink_url")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        subscription_plan,
        is_go_plus,
    })
}

impl SoundCloudClient {
    async fn refresh_token_pair_once(
        &self,
        current_token: Option<&str>,
        refresh_token: &str,
    ) -> Result<(String, Option<String>), RefreshAttemptError> {
        let mut last_err = RefreshAttemptError::Transient(
            "Session refresh did not return a new oauth_token".to_string(),
        );

        // 1. Direct SoundCloud Web SPA refresh (`POST https://secure.soundcloud.com/oauth/token`),
        //    matching SoundCloud's own `refreshAuthTokenCookie` flow.
        let jwt_cid = current_token
            .and_then(parse_jwt_claims)
            .and_then(|c| c.client_id);
        let fallback_cid = if jwt_cid.is_none() {
            self.get_or_fetch_client_id().await.ok()
        } else {
            None
        };
        if let Some(cid) = jwt_cid.or(fallback_cid) {
            let body = format!(
                "grant_type=refresh_token&client_id={}&refresh_token={}",
                urlencoding::encode(&cid),
                urlencoding::encode(refresh_token),
            );
            match self
                .http
                .post(SC_SECURE_OAUTH_TOKEN_URL)
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(ACCEPT, "application/json")
                .header(ORIGIN, SC_BASE_URL)
                .header(REFERER, "https://soundcloud.com/")
                .body(body)
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if status.is_success() {
                        if let Ok(parsed) =
                            serde_json::from_str::<OAuthTokenRefreshResponse>(&text)
                        {
                            let new_access = parsed
                                .access_token
                                .as_deref()
                                .or(parsed.oauth_token.as_deref())
                                .and_then(normalize_oauth_token);
                            if let Some(access) = new_access {
                                let rotated_refresh = parsed
                                    .refresh_token
                                    .as_deref()
                                    .or(parsed.oauth_refresh_token.as_deref())
                                    .and_then(normalize_oauth_token);
                                return Ok((access, rotated_refresh));
                            }
                        }
                        last_err = RefreshAttemptError::Transient(
                            "Token refresh response missing access_token".to_string(),
                        );
                    } else {
                        let snippet: String = text.trim().chars().take(160).collect();
                        let msg = if snippet.is_empty() {
                            format!("HTTP {status}")
                        } else {
                            format!("HTTP {status}: {snippet}")
                        };
                        let lower = text.to_ascii_lowercase();
                        if status == StatusCode::UNAUTHORIZED
                            || (status == StatusCode::BAD_REQUEST
                                && (lower.contains("invalid_grant")
                                    || lower.contains("invalid_token")
                                    || lower.contains("expired")))
                        {
                            last_err = RefreshAttemptError::Rejected(msg);
                        } else {
                            last_err = RefreshAttemptError::Transient(msg);
                        }
                    }
                }
                Err(e) => {
                    last_err = RefreshAttemptError::Transient(format!("Refresh network error: {e}"));
                }
            }
        }

        // 2. Fallback to SoundCloud Web cookie refresh proxy endpoints (`/-/refresh-token` and
        //    `/n/api/refresh-token`), which accept `Cookie: oauth_token=...; oauth_refresh_token=...`
        //    and return rotated cookies via `Set-Cookie` (or JSON).
        let cookie_header = match current_token {
            Some(tok) if !tok.is_empty() => {
                format!("oauth_token={tok}; oauth_refresh_token={refresh_token}")
            }
            _ => format!("oauth_refresh_token={refresh_token}"),
        };

        for endpoint in SC_WEB_REFRESH_URLS {
            let Ok(resp) = self
                .http
                .post(*endpoint)
                .header(COOKIE, &cookie_header)
                .header(ACCEPT, "application/json")
                .header(ORIGIN, SC_BASE_URL)
                .header(REFERER, "https://soundcloud.com/")
                .send()
                .await
            else {
                continue;
            };
            let status = resp.status();
            let headers = resp.headers().clone();
            let text = resp.text().await.unwrap_or_default();
            if status.is_success() {
                let mut new_access = extract_set_cookie_value(&headers, "oauth_token");
                let mut new_refresh = extract_set_cookie_value(&headers, "oauth_refresh_token");
                if new_access.is_none() || new_refresh.is_none() {
                    if let Ok(parsed) = serde_json::from_str::<OAuthTokenRefreshResponse>(&text) {
                        if new_access.is_none() {
                            new_access = parsed
                                .access_token
                                .as_deref()
                                .or(parsed.oauth_token.as_deref())
                                .and_then(normalize_oauth_token);
                        }
                        if new_refresh.is_none() {
                            new_refresh = parsed
                                .refresh_token
                                .as_deref()
                                .or(parsed.oauth_refresh_token.as_deref())
                                .and_then(normalize_oauth_token);
                        }
                    }
                }
                if let Some(access) = new_access {
                    return Ok((access, new_refresh));
                }
            } else if status == StatusCode::UNAUTHORIZED {
                last_err = RefreshAttemptError::Rejected(format!("HTTP {status}"));
            }
        }

        Err(last_err)
    }

    /// Coalesced single-flight SoundCloud web session refresh using `oauth_refresh_token`.
    /// Because SoundCloud refresh tokens are single-use, concurrent callers share one in-flight
    /// refresh under `token_refresh_gate` and immediately persist rotated credentials.
    pub(crate) async fn refresh_web_session(
        &self,
        failed_token: Option<&str>,
    ) -> Result<String, String> {
        let _guard = self.token_refresh_gate.lock().await;

        let current_tok = self.oauth_token.read().await.clone();
        if let (Some(failed), Some(cur)) = (failed_token, current_tok.as_deref()) {
            if cur != failed {
                return Ok(cur.to_string());
            }
        }

        let Some(rt) = self.oauth_refresh_token.read().await.clone() else {
            return Err("No oauth_refresh_token available".to_string());
        };

        match self
            .refresh_token_pair_once(current_tok.as_deref(), &rt)
            .await
        {
            Ok((new_access, rotated_refresh)) => {
                let effective_refresh = rotated_refresh.or(Some(rt));
                *self.oauth_token.write().await = Some(new_access.clone());
                *self.oauth_refresh_token.write().await = effective_refresh.clone();
                self.notify_tokens_refreshed(new_access.clone(), effective_refresh)
                    .await;
                Ok(new_access)
            }
            Err(RefreshAttemptError::Rejected(msg)) => {
                // Single-use refresh token was rejected/expired — clear it so we don't loop.
                *self.oauth_refresh_token.write().await = None;
                Err(msg)
            }
            Err(RefreshAttemptError::Transient(msg)) => Err(msg),
        }
    }

    async fn fetch_me_with_token(&self, token: &str) -> Result<User, (Option<StatusCode>, String)> {
        let cid = self
            .get_or_fetch_client_id()
            .await
            .map_err(|e| (None, e))?;
        let url = format!("{SC_API_V2}/me");
        let val = match self
            .send_json_with_cid_and_token::<serde_json::Value>(
                Method::GET,
                &url,
                &cid,
                Some(token),
            )
            .await
        {
            Ok(v) => v,
            Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), first_err)) => {
                let new_cid = match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(id) if id != cid => id,
                    _ => return Err((Some(StatusCode::UNAUTHORIZED), first_err)),
                };
                self.send_json_with_cid_and_token::<serde_json::Value>(
                    Method::GET,
                    &url,
                    &new_cid,
                    Some(token),
                )
                .await?
            }
            Err(err) => return Err(err),
        };
        map_me_value(&val).map_err(|e| (None, e))
    }

    /// Verifies the currently stored `oauth_token` (or refreshes it via `oauth_refresh_token`
    /// if expired/missing) against `api-v2.soundcloud.com/me` and returns the user profile.
    pub async fn verify_token_and_fetch_me(&self) -> Result<User, String> {
        self.ensure_fresh_oauth_token().await;
        let tok = match self.oauth_token_value().await {
            Some(t) => t,
            None if self.has_refresh_token().await => self.refresh_web_session(None).await?,
            None => return Err("Missing oauth_token".to_string()),
        };

        match self.fetch_me_with_token(&tok).await {
            Ok(user) => {
                self.set_user_id(Some(user.id)).await;
                self.set_analytics_id(user.analytics_id.clone()).await;
                Ok(user)
            }
            Err((Some(StatusCode::UNAUTHORIZED), first_err)) if self.has_refresh_token().await => {
                let refreshed = self
                    .refresh_web_session(Some(&tok))
                    .await
                    .map_err(|_| first_err)?;
                let user = self
                    .fetch_me_with_token(&refreshed)
                    .await
                    .map_err(|(_, e)| e)?;
                self.set_user_id(Some(user.id)).await;
                self.set_analytics_id(user.analytics_id.clone()).await;
                Ok(user)
            }
            Err((_, err)) => Err(err),
        }
    }

    /// Verifies candidate SoundCloud cookies (`oauth_token` and/or `oauth_refresh_token`)
    /// against `api-v2.soundcloud.com/me` WITHOUT overwriting the active session unless
    /// SoundCloud accepts them. If `oauth_token` is expired or omitted while a valid
    /// `oauth_refresh_token` is provided, automatically exchanges it for a fresh session.
    pub async fn verify_candidate_tokens(
        &self,
        candidate_token: Option<&str>,
        candidate_refresh: Option<&str>,
    ) -> Result<(User, String, Option<String>), String> {
        let clean_tok = candidate_token.and_then(normalize_oauth_token);
        let clean_refresh = candidate_refresh.and_then(normalize_oauth_token);
        if clean_tok.is_none() && clean_refresh.is_none() {
            return Err("Invalid oauth_token format".to_string());
        }

        let (user, final_tok, final_refresh) = match (clean_tok, clean_refresh) {
            (Some(tok), refresh_opt) => match self.fetch_me_with_token(&tok).await {
                Ok(user) => (user, tok, refresh_opt),
                Err((Some(StatusCode::UNAUTHORIZED), first_err)) => {
                    if let Some(rt) = refresh_opt {
                        let (new_tok, rotated_rt) = self
                            .refresh_token_pair_once(Some(&tok), &rt)
                            .await
                            .map_err(|_| first_err)?;
                        let user = self
                            .fetch_me_with_token(&new_tok)
                            .await
                            .map_err(|(_, e)| e)?;
                        (user, new_tok, rotated_rt.or(Some(rt)))
                    } else {
                        return Err(first_err);
                    }
                }
                Err((_, err)) => return Err(err),
            },
            (None, Some(rt)) => {
                let (new_tok, rotated_rt) = self
                    .refresh_token_pair_once(None, &rt)
                    .await
                    .map_err(|e| match e {
                        RefreshAttemptError::Rejected(m) | RefreshAttemptError::Transient(m) => m,
                    })?;
                let user = self
                    .fetch_me_with_token(&new_tok)
                    .await
                    .map_err(|(_, e)| e)?;
                (user, new_tok, rotated_rt.or(Some(rt)))
            }
            (None, None) => unreachable!(),
        };

        self.set_oauth_token(Some(final_tok.clone())).await;
        self.set_oauth_refresh_token(final_refresh.clone()).await;
        self.set_user_id(Some(user.id)).await;
        self.set_analytics_id(user.analytics_id.clone()).await;
        Ok((user, final_tok, final_refresh))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_jwt_claims_for_client_id_and_exp() {
        // {"client_id":"WebClientId123456","exp":1900000000}
        let token = "eyJhbGciOiJSUzI1NiJ9.eyJjbGllbnRfaWQiOiJXZWJDbGllbnRJZDEyMzQ1NiIsImV4cCI6MTkwMDAwMDAwMH0.sig";
        let claims = parse_jwt_claims(token).expect("JWT claims");
        assert_eq!(claims.client_id.as_deref(), Some("WebClientId123456"));
        assert_eq!(claims.exp, Some(1_900_000_000));
        assert!(!is_jwt_expiring_soon(token, 120));

        // {"exp":1000}
        let expired = "eyJhbGciOiJSUzI1NiJ9.eyJleHAiOjEwMDB9.sig";
        assert!(is_jwt_expiring_soon(expired, 120));

        // Non-JWT classic token returns None.
        assert_eq!(parse_jwt_claims("2-298612-102030-ClassicToken"), None);
    }

    #[test]
    fn extracts_tokens_from_set_cookie_headers() {
        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            "oauth_token=eyJhbGciOiJSUzI1NiJ9.payload.sig; Path=/; Secure".parse().unwrap(),
        );
        headers.append(
            SET_COOKIE,
            "oauth_refresh_token=rt_rotated_999888777; Path=/; HttpOnly; Secure"
                .parse()
                .unwrap(),
        );
        assert_eq!(
            extract_set_cookie_value(&headers, "oauth_token").as_deref(),
            Some("eyJhbGciOiJSUzI1NiJ9.payload.sig")
        );
        assert_eq!(
            extract_set_cookie_value(&headers, "oauth_refresh_token").as_deref(),
            Some("rt_rotated_999888777")
        );
        assert_eq!(extract_set_cookie_value(&headers, "missing"), None);
    }

    #[test]
    fn extracts_client_id_from_sc_hydration() {
        let html = r#"<script>window.__sc_version="1797597402";window.__sc_hydration = [{"hydratable":"anonymousId","data":"224827-239464-263414-567216"},{"hydratable":"apiClient","data":{"id":"A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6","isConsumer":true}}];</script>"#;
        assert_eq!(
            extract_client_id_from_hydration(html).as_deref(),
            Some("A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6")
        );
        assert_eq!(
            extract_app_version_from_html(html).as_deref(),
            Some("1797597402")
        );
        assert_eq!(
            extract_anonymous_id_from_hydration(html).as_deref(),
            Some("224827-239464-263414-567216")
        );
    }

    #[test]
    fn extracts_client_id_from_js_fallback() {
        let js = r#"var e={client_id:"Z9y8X7w6V5u4T3s2R1q0P9o8N7m6L5k4",env:"prod"};"#;
        assert_eq!(
            extract_client_id_from_js(js).as_deref(),
            Some("Z9y8X7w6V5u4T3s2R1q0P9o8N7m6L5k4")
        );
    }

    #[test]
    fn detects_go_plus_from_consumer_subscription_and_handles_null_subscription_arrays() {
        let raw = r#"{
            "id": 77,
            "username": "go_listener",
            "analytics_id": "01G65BHWWBQJ6P9QQ726X2WBSX",
            "subscriptions": null,
            "consumer_subscriptions": null,
            "consumer_subscription": {
                "product": { "id": "consumer-high-tier" }
            }
        }"#;
        let val: serde_json::Value = serde_json::from_str(raw).expect("Value");
        let oauth_user = map_me_value(&val).expect("map_me_value");
        assert!(oauth_user.is_go_plus);
        assert_eq!(
            oauth_user.analytics_id.as_deref(),
            Some("01G65BHWWBQJ6P9QQ726X2WBSX")
        );
        assert_eq!(
            oauth_user.subscription_plan.as_deref(),
            Some("SoundCloud Go+")
        );

        let free_raw = r#"{
            "id": 88,
            "username": "wellymode",
            "subscriptions": null,
            "consumer_subscription": null,
            "consumer_subscriptions": null
        }"#;
        let free_val: serde_json::Value = serde_json::from_str(free_raw).expect("Free Value");
        let free_user = map_me_value(&free_val).expect("map free user with null arrays");
        assert_eq!(free_user.id, 88);
        assert_eq!(free_user.username, "wellymode");
        assert!(!free_user.is_go_plus);
    }
}
