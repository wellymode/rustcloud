use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

const DEFAULT_VOLUME: f32 = 0.75;
const DEFAULT_CACHE_LIMIT_MB: u64 = 250;
pub const CACHE_LIMIT_PRESETS_MB: &[u64] = &[50, 100, 250, 500, 1024, 0];
pub const MIN_WINDOW_OPACITY: f32 = 0.25;

fn default_true() -> bool {
    true
}

fn default_one() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Ru,
    #[default]
    #[serde(other)]
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    Mono,
    #[default]
    #[serde(other)]
    CoverArt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DownloadFormatPreference {
    Mp3,
    M4a,
    Wav,
    Opus,
    #[default]
    #[serde(other)]
    Auto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub oauth_token: Option<String>,
    pub oauth_refresh_token: Option<String>,
    pub client_id: Option<String>,
    pub volume: f32,
    pub prefer_hq: bool,
    pub audio_cache_limit_mb: u64,
    pub output_device: Option<String>,
    #[serde(default = "default_one")]
    pub playback_speed: f32,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default = "default_true")]
    pub lyrics_panel_open: bool,
    #[serde(default)]
    pub language: Language,
    #[serde(default)]
    pub theme_mode: ThemeMode,
    #[serde(default = "default_one")]
    pub window_opacity: f32,
    #[serde(default = "default_true")]
    pub backdrop_blur: bool,
    #[serde(default)]
    pub eq_enabled: bool,
    #[serde(default = "default_true")]
    pub eq_no_clip: bool,
    #[serde(default)]
    pub eq_gains: [f32; 10],
    #[serde(default)]
    pub download_dir: Option<String>,
    #[serde(default)]
    pub download_format: DownloadFormatPreference,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            oauth_token: None,
            oauth_refresh_token: None,
            client_id: None,
            volume: DEFAULT_VOLUME,
            prefer_hq: true,
            audio_cache_limit_mb: DEFAULT_CACHE_LIMIT_MB,
            output_device: None,
            playback_speed: 1.0,
            close_to_tray: true,
            lyrics_panel_open: true,
            language: Language::En,
            theme_mode: ThemeMode::CoverArt,
            window_opacity: 1.0,
            backdrop_blur: true,
            eq_enabled: false,
            eq_no_clip: true,
            eq_gains: [0.0; 10],
            download_dir: None,
            download_format: DownloadFormatPreference::Auto,
        }
    }
}

/// Extracted SoundCloud web session cookies (`oauth_token` + optional `oauth_refresh_token`
/// for automatic background session renewal).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtractedCookies {
    pub oauth_token: Option<String>,
    pub oauth_refresh_token: Option<String>,
}

fn extract_named_cookie_value(trimmed: &str, cookie_name: &str) -> Option<String> {
    let patterns = [
        format!("{cookie_name}="),
        format!("{cookie_name}\":"),
        format!("{cookie_name}\t"),
    ];
    for key in &patterns {
        if let Some(pos) = trimmed.find(key.as_str()) {
            let rest = trimmed[pos + key.len()..]
                .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ':' | '='));
            let val: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && !matches!(c, ';' | '"' | '\'' | ',' | '}'))
                .collect();
            if let Some(tok) = normalize_oauth_token(&val) {
                return Some(tok);
            }
        }
    }
    None
}

/// Extracts BOTH `oauth_token` and optional `oauth_refresh_token` from a single pasted blob:
/// Cookie-Editor JSON, Netscape `cookies.txt`, `Cookie:` header, DevTools `Copy as cURL`,
/// or a raw token string.
pub fn extract_smart_cookies(raw: &str) -> ExtractedCookies {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ExtractedCookies::default();
    }

    let mut out = ExtractedCookies::default();

    // 1. Cookie-Editor JSON array or JSON object.
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(arr) = json.as_array() {
                for item in arr {
                    let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let Some(val) = item.get("value").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    if name.eq_ignore_ascii_case("oauth_token") && out.oauth_token.is_none() {
                        out.oauth_token = normalize_oauth_token(val);
                    } else if name.eq_ignore_ascii_case("oauth_refresh_token")
                        && out.oauth_refresh_token.is_none()
                    {
                        out.oauth_refresh_token = normalize_oauth_token(val);
                    }
                }
            } else if let Some(obj) = json.as_object() {
                for key in ["oauth_token", "access_token", "token"] {
                    if out.oauth_token.is_none() {
                        if let Some(val) = obj.get(key).and_then(|v| v.as_str()) {
                            out.oauth_token = normalize_oauth_token(val);
                        }
                    }
                }
                for key in ["oauth_refresh_token", "refresh_token"] {
                    if out.oauth_refresh_token.is_none() {
                        if let Some(val) = obj.get(key).and_then(|v| v.as_str()) {
                            out.oauth_refresh_token = normalize_oauth_token(val);
                        }
                    }
                }
            }
            if out.oauth_token.is_some() || out.oauth_refresh_token.is_some() {
                return out;
            }
        }
    }

    // 2. Key-value cookie / Netscape / cURL extraction for `oauth_refresh_token`.
    out.oauth_refresh_token = extract_named_cookie_value(trimmed, "oauth_refresh_token")
        .or_else(|| extract_named_cookie_value(trimmed, "refresh_token"));

    // 3. Extract `oauth_token` using full smart extractor (handles Authorization header, Cookie, cURL, raw).
    out.oauth_token = extract_smart_token(trimmed);
    // If the user pasted ONLY a refresh_token key-value (e.g. `oauth_refresh_token=xyz`),
    // make sure `extract_smart_token` didn't treat the key-value string itself as `oauth_token`.
    if out.oauth_refresh_token.is_some()
        && out
            .oauth_token
            .as_deref()
            .is_some_and(|t| t.starts_with("oauth_refresh_token=") || t.starts_with("refresh_token="))
    {
        out.oauth_token = None;
    }
    out
}

/// Extracts a SoundCloud `oauth_token` out of raw tokens (any format: `2-...`, `1-...`,
/// JWT, Base64, opaque), `Authorization: OAuth`/`Bearer` headers, `Cookie:` headers,
/// Netscape `cookies.txt`, Cookie-Editor JSON, or DevTools `Copy as cURL` snippets.
pub fn extract_smart_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Cookie-Editor JSON array or object (e.g. `[{"name":"oauth_token","value":"..."}]`
    //    or `{"oauth_token":"..."}`).
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(arr) = json.as_array() {
                for item in arr {
                    if item
                        .get("name")
                        .and_then(|v| v.as_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("oauth_token"))
                    {
                        if let Some(val) = item.get("value").and_then(|v| v.as_str()) {
                            if let Some(tok) = normalize_oauth_token(val) {
                                return Some(tok);
                            }
                        }
                    }
                }
            } else if let Some(obj) = json.as_object() {
                for key in ["oauth_token", "access_token", "token"] {
                    if let Some(val) = obj.get(key).and_then(|v| v.as_str()) {
                        if let Some(tok) = normalize_oauth_token(val) {
                            return Some(tok);
                        }
                    }
                }
            }
        }
    }

    // 2. `Authorization: OAuth <token>` / `Authorization: Bearer <token>` (e.g. Copy as cURL).
    let lower = trimmed.to_ascii_lowercase();
    for needle in ["authorization: oauth ", "authorization: bearer "] {
        if let Some(pos) = lower.find(needle) {
            let rest = trimmed[pos + needle.len()..].trim_start();
            let val: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | ';' | ',' | '\\'))
                .collect();
            if let Some(tok) = normalize_oauth_token(&val) {
                return Some(tok);
            }
        }
    }

    // 3. Key-value cookie / JSON / Netscape `cookies.txt` forms (`oauth_token=...`, `oauth_token\t...`).
    for key in ["oauth_token=", "oauth_token\":", "access_token\":", "oauth_token\t"] {
        if let Some(pos) = trimmed.find(key) {
            let rest = trimmed[pos + key.len()..]
                .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ':' | '='));
            let val: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && !matches!(c, ';' | '"' | '\'' | ',' | '}'))
                .collect();
            if let Some(tok) = normalize_oauth_token(&val) {
                return Some(tok);
            }
        }
    }

    // 4. Direct raw token (accepts any valid SoundCloud token format: `2-...`, `1-...`, JWT, Base64, etc.).
    if let Some(tok) = normalize_oauth_token(trimmed) {
        return Some(tok);
    }

    // 5. Fallback scan inside arbitrary pasted blobs for classic `2-...` or `1-...` tokens.
    let bytes = trimmed.as_bytes();
    for prefix in ["2-", "1-"] {
        for (idx, _) in trimmed.match_indices(prefix) {
            if idx > 0 {
                let prev = bytes[idx - 1];
                if prev.is_ascii_alphanumeric() || prev == b'-' || prev == b'_' {
                    continue;
                }
            }
            let cand: String = trimmed[idx..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .collect();
            let parts: Vec<&str> = cand.split('-').collect();
            if parts.len() >= 4
                && (parts[0] == "2" || parts[0] == "1")
                && parts[1].chars().all(|c| c.is_ascii_digit())
                && parts[2].chars().all(|c| c.is_ascii_digit())
                && parts[3].len() >= 6
            {
                return Some(cand);
            }
        }
    }

    None
}

pub fn normalize_oauth_token(raw: &str) -> Option<String> {
    let mut cleaned = raw.trim().trim_matches('"').trim_matches('\'').trim();
    for prefix in ["OAuth", "oauth", "Bearer", "bearer"] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                cleaned = rest.trim();
                break;
            }
        }
    }
    let cleaned = cleaned.trim_matches('"').trim_matches('\'').trim();
    if cleaned.len() < 8 || cleaned.len() > 4096 {
        return None;
    }
    if cleaned.starts_with("http://") || cleaned.starts_with("https://") {
        return None;
    }
    // Accept any printable ASCII non-whitespace token character (covers `2-...`, `1-...`,
    // JWTs, Base64 `+/=`, colon-separated, and URL-encoded tokens), while rejecting
    // spaces, newlines, non-ASCII/Cyrillic text, and cookie/JSON delimiters.
    if !cleaned
        .bytes()
        .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b',' | b'"' | b'\''))
    {
        return None;
    }
    Some(cleaned.to_string())
}

/// Resolves config file path and audio cache directory (supports portable `config.json` beside `.exe`).
pub fn resolve_app_paths() -> (PathBuf, PathBuf) {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let portable_cfg = exe_dir.join("config.json");
            if portable_cfg.exists() {
                let cache_dir = exe_dir.join("cache").join("audio");
                return (portable_cfg, cache_dir);
            }
        }
    }

    if let Some(proj) = ProjectDirs::from("com", "RustCloud", "RustCloud") {
        let cfg = proj.config_dir().join("config.json");
        let cache = proj.cache_dir().join("audio");
        return (cfg, cache);
    }

    (
        PathBuf::from("config.json"),
        std::env::temp_dir().join("RustCloud").join("audio"),
    )
}

fn unprotect_optional_secret<F>(
    raw: Option<String>,
    normalize: F,
    needs_migration: &mut bool,
) -> Option<String>
where
    F: FnOnce(&str) -> Option<String>,
{
    let raw = raw?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if crate::platform::secrets::is_protected_secret(trimmed) {
        let Ok(plain) = crate::platform::secrets::unprotect_secret(trimmed) else {
            return None;
        };
        normalize(&plain)
    } else {
        let normalized = normalize(trimmed)?;
        if cfg!(target_os = "windows") {
            *needs_migration = true;
        }
        Some(normalized)
    }
}

fn protect_optional_secret(val: &mut Option<String>) -> Result<(), String> {
    if let Some(plain) = val.as_deref() {
        if !plain.is_empty() {
            *val = Some(crate::platform::secrets::protect_secret(plain)?);
        }
    }
    Ok(())
}

impl AppConfig {
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut cfg: Self =
            serde_json::from_str(raw.trim_start_matches('\u{feff}')).unwrap_or_default();
        let mut needs_dpapi_migration = false;
        cfg.oauth_token = unprotect_optional_secret(
            cfg.oauth_token.take(),
            normalize_oauth_token,
            &mut needs_dpapi_migration,
        );
        cfg.oauth_refresh_token = unprotect_optional_secret(
            cfg.oauth_refresh_token.take(),
            normalize_oauth_token,
            &mut needs_dpapi_migration,
        );
        cfg.volume = cfg.volume.clamp(0.0, 1.0);
        cfg.playback_speed = cfg.playback_speed.clamp(0.5, 2.0);
        cfg.window_opacity = if cfg.window_opacity.is_finite() {
            cfg.window_opacity.clamp(MIN_WINDOW_OPACITY, 1.0)
        } else {
            1.0
        };
        if cfg.audio_cache_limit_mb > 0 {
            cfg.audio_cache_limit_mb = cfg.audio_cache_limit_mb.clamp(50, 4096);
        }
        for g in &mut cfg.eq_gains {
            if !g.is_finite() {
                *g = 0.0;
            } else {
                *g = g.clamp(-crate::audio::eq::MAX_DB, crate::audio::eq::MAX_DB);
            }
        }
        if needs_dpapi_migration {
            let _ = cfg.save_to(path);
        }
        cfg
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create config directory: {e}"))?;
            }
        }
        let mut persisted = self.clone();
        protect_optional_secret(&mut persisted.oauth_token)?;
        protect_optional_secret(&mut persisted.oauth_refresh_token)?;

        let json = serde_json::to_vec_pretty(&persisted)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;

        let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
        fs::write(&tmp, json).map_err(|e| format!("Failed to write temp config: {e}"))?;
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(path);
            if let Err(retry_err) = fs::rename(&tmp, path) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("Failed to commit config: {err}; {retry_err}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_cover_art_and_eq_defaults_clean() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.language, Language::En);
        assert_eq!(cfg.theme_mode, ThemeMode::CoverArt);
        assert!((cfg.window_opacity - 1.0).abs() < 1e-4);
        assert!(cfg.backdrop_blur);
        assert!(!cfg.eq_enabled);
        assert!(cfg.eq_no_clip);
        assert_eq!(cfg.eq_gains, [0.0; 10]);
        assert!(cfg.prefer_hq);
        assert!(cfg.close_to_tray);
    }

    #[test]
    fn load_clamps_out_of_range_eq_gains_and_migrates_legacy_fields() {
        let dir = std::env::temp_dir().join(format!("rustcloud_cfg_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("config.json");
        let raw = r#"{"language":"ru","theme_mode":"custom","custom_accent":[1,2,3],"background_image":"C:/old.png","panel_opacity":0.5,"audio_cache_limit_mb":12,"window_opacity":0.1,"eq_enabled":true,"eq_no_clip":false,"eq_gains":[99.0,-50.0,3.5,0,0,0,0,0,0,12.0]}"#;
        fs::write(&path, raw).unwrap();
        let loaded = AppConfig::load_from(&path);
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(loaded.language, Language::Ru);
        assert_eq!(loaded.theme_mode, ThemeMode::CoverArt);
        assert_eq!(loaded.audio_cache_limit_mb, 50);
        assert!((loaded.window_opacity - MIN_WINDOW_OPACITY).abs() < 1e-4);
        assert!(loaded.eq_enabled);
        assert!(!loaded.eq_no_clip);
        assert_eq!(loaded.eq_gains[0], crate::audio::eq::MAX_DB);
        assert_eq!(loaded.eq_gains[1], -crate::audio::eq::MAX_DB);
        assert!((loaded.eq_gains[2] - 3.5).abs() < 1e-4);
    }

    #[test]
    fn extract_smart_token_parses_netscape_cookies_txt_and_cookie_editor_json() {
        let netscape = "# Netscape HTTP Cookie File\n.soundcloud.com\tTRUE\t/\tTRUE\t1893456000\toauth_token\t2-298612-102030-NetscapeCookie77\n";
        assert_eq!(
            extract_smart_token(netscape).as_deref(),
            Some("2-298612-102030-NetscapeCookie77")
        );

        let json_export = r#"[{"domain":".soundcloud.com","name":"oauth_token","value":"2-298612-102030-JsonExport88"}]"#;
        assert_eq!(
            extract_smart_token(json_export).as_deref(),
            Some("2-298612-102030-JsonExport88")
        );

        // Non-`2-` formats: JWT, Base64 with `+/=`, colon-separated, `1-...`, long tokens (>256), and cURL headers.
        let jwt = format!("eyJhbGciOiJSUzI1NiJ9.{}.sig+/_=", "a".repeat(300));
        assert_eq!(extract_smart_token(&jwt).as_deref(), Some(jwt.as_str()));

        let colon_tok = "sc:v2:abc123+xyz/987==";
        assert_eq!(
            extract_smart_token(colon_tok).as_deref(),
            Some(colon_tok)
        );

        let curl_non2 = "curl 'https://api-v2.soundcloud.com/me' -H 'authorization: OAuth 1-998877-554433-ModernToken==+'";
        assert_eq!(
            extract_smart_token(curl_non2).as_deref(),
            Some("1-998877-554433-ModernToken==+")
        );

        let json_non2 = r#"[{"domain":".soundcloud.com","name":"oauth_token","value":"opaque:token/with+base64=="}]"#;
        assert_eq!(
            extract_smart_token(json_non2).as_deref(),
            Some("opaque:token/with+base64==")
        );

        // Reject arbitrary non-token clipboard text (sentences, Cyrillic, URLs, short strings).
        assert_eq!(
            extract_smart_token("я ввел токен, он рабочий, но вылетает еррор якобы"),
            None
        );
        assert_eq!(extract_smart_token("https://soundcloud.com/discover"), None);
        assert_eq!(extract_smart_token("short"), None);
        assert_eq!(
            normalize_oauth_token("OAuth 2-298612-102030-ValidToken99").as_deref(),
            Some("2-298612-102030-ValidToken99")
        );
    }

    #[test]
    fn extract_smart_cookies_captures_both_oauth_and_refresh_tokens() {
        let json_arr = r#"[
            {"domain":".soundcloud.com","name":"oauth_token","value":"eyJhbGciOiJSUzI1NiJ9.payload.sig"},
            {"domain":".soundcloud.com","name":"oauth_refresh_token","value":"rt_secret_987654321"}
        ]"#;
        let parsed = extract_smart_cookies(json_arr);
        assert_eq!(
            parsed.oauth_token.as_deref(),
            Some("eyJhbGciOiJSUzI1NiJ9.payload.sig")
        );
        assert_eq!(
            parsed.oauth_refresh_token.as_deref(),
            Some("rt_secret_987654321")
        );

        let curl = "curl 'https://api-v2.soundcloud.com/me' -H 'authorization: OAuth 2-111-222-AccessTok' -H 'cookie: sc_anonymous_id=abc; oauth_token=2-111-222-AccessTok; oauth_refresh_token=refresh_tok_xyz123'";
        let parsed_curl = extract_smart_cookies(curl);
        assert_eq!(
            parsed_curl.oauth_token.as_deref(),
            Some("2-111-222-AccessTok")
        );
        assert_eq!(
            parsed_curl.oauth_refresh_token.as_deref(),
            Some("refresh_tok_xyz123")
        );

        let netscape = ".soundcloud.com\tTRUE\t/\tTRUE\t1893456000\toauth_token\t2-1-2-TokA\n.soundcloud.com\tTRUE\t/\tTRUE\t1893456000\toauth_refresh_token\tRefTokB999\n";
        let parsed_ns = extract_smart_cookies(netscape);
        assert_eq!(parsed_ns.oauth_token.as_deref(), Some("2-1-2-TokA"));
        assert_eq!(parsed_ns.oauth_refresh_token.as_deref(), Some("RefTokB999"));
    }
}
