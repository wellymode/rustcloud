use reqwest::{Client, Method, StatusCode};

use crate::api::catalog::normalize_nfc;
use crate::api::{SoundCloudClient, SC_API_V2, SC_BASE_URL};
use crate::models::User;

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
    /// Verifies either the direct `oauth_token` (`api-v2`) or the OAuth 2.1 gateway `session_id`
    /// and returns the authenticated user profile.
    pub async fn verify_token_and_fetch_me(&self) -> Result<User, String> {
        if let Some(tok) = self.oauth_token_value().await {
            return self.verify_candidate_token(&tok).await;
        }

        if let Some(sid) = self.current_oauth_session_id().await {
            let mut last_err = "OAuth session expired".to_string();
            for host in self.active_oauth_hosts().await {
                match crate::api::oauth_login::fetch_gateway_me(&self.http, &host, &sid).await {
                    Ok(user) => {
                        self.set_user_id(Some(user.id)).await;
                        self.set_analytics_id(user.analytics_id.clone()).await;
                        return Ok(user);
                    }
                    Err(e) => {
                        last_err = e;
                        if last_err.contains("401") {
                            break;
                        }
                    }
                }
            }
            return Err(last_err);
        }

        Err("Missing oauth_token or OAuth session".to_string())
    }

    /// Validates an optional secondary `web_discover_token` against `api-v2.soundcloud.com/me`
    /// without altering the primary OAuth gateway session.
    pub async fn verify_web_discover_token(&self, candidate: &str) -> Result<String, String> {
        let clean = crate::config::normalize_oauth_token(candidate)
            .ok_or_else(|| "Invalid oauth_token format".to_string())?;
        let cid = self.get_or_fetch_client_id().await?;
        let url = format!("{SC_API_V2}/me");
        let val = match self
            .send_json_with_cid_and_token::<serde_json::Value>(
                Method::GET,
                &url,
                &cid,
                Some(&clean),
            )
            .await
        {
            Ok(v) => v,
            Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), first_err)) => {
                let new_cid = match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(id) if id != cid => id,
                    _ => return Err(first_err),
                };
                self.send_json_with_cid_and_token::<serde_json::Value>(
                    Method::GET,
                    &url,
                    &new_cid,
                    Some(&clean),
                )
                .await
                .map_err(|(_, e)| e)?
            }
            Err((_, err)) => return Err(err),
        };
        let user = map_me_value(&val)?;
        if let Some(aid) = user.analytics_id {
            self.set_analytics_id(Some(aid)).await;
        }
        self.set_web_discover_token(Some(clean.clone())).await;
        Ok(clean)
    }

    /// Verifies a candidate `oauth_token` against `api-v2.soundcloud.com/me` WITHOUT
    /// overwriting the active client token unless SoundCloud accepts it.
    pub async fn verify_candidate_token(&self, candidate: &str) -> Result<User, String> {
        let clean = crate::config::normalize_oauth_token(candidate)
            .ok_or_else(|| "Invalid oauth_token format".to_string())?;
        let cid = self.get_or_fetch_client_id().await?;
        let url = format!("{SC_API_V2}/me");
        let val = match self
            .send_json_with_cid_and_token::<serde_json::Value>(
                Method::GET,
                &url,
                &cid,
                Some(&clean),
            )
            .await
        {
            Ok(v) => v,
            Err((Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), first_err)) => {
                let new_cid = match self.coalesced_refresh_client_id(Some(&cid)).await {
                    Ok(id) if id != cid => id,
                    _ => return Err(first_err),
                };
                self.send_json_with_cid_and_token::<serde_json::Value>(
                    Method::GET,
                    &url,
                    &new_cid,
                    Some(&clean),
                )
                .await
                .map_err(|(_, e)| e)?
            }
            Err((_, err)) => return Err(err),
        };
        let user = map_me_value(&val)?;
        self.set_oauth_token(Some(clean)).await;
        self.set_user_id(Some(user.id)).await;
        self.set_analytics_id(user.analytics_id.clone()).await;
        Ok(user)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
