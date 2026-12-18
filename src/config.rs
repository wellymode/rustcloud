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
pub enum ThemeMode {
    Mono,
    #[default]
    #[serde(other)]
    CoverArt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub oauth_token: Option<String>,
    pub oauth_session_id: Option<String>,
    pub oauth_api_host: Option<String>,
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
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            oauth_token: None,
            oauth_session_id: None,
            oauth_api_host: None,
            client_id: None,
            volume: DEFAULT_VOLUME,
            prefer_hq: true,
            audio_cache_limit_mb: DEFAULT_CACHE_LIMIT_MB,
            output_device: None,
            playback_speed: 1.0,
            close_to_tray: true,
            lyrics_panel_open: true,
            theme_mode: ThemeMode::CoverArt,
            window_opacity: 1.0,
            backdrop_blur: true,
            eq_enabled: false,
            eq_no_clip: true,
            eq_gains: [0.0; 10],
        }
    }
}

/// Validates and canonicalizes an OAuth gateway host against our strict allowlist.
pub fn normalize_oauth_api_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/').to_ascii_lowercase();
    match trimmed.as_str() {
        "https://motlysuana.org" => Some("https://motlysuana.org".to_string()),
        "https://api.scdinternal.site" => Some("https://api.scdinternal.site".to_string()),
        "https://api.scnative.space" => Some("https://api.scnative.space".to_string()),
        _ => None,
    }
}

/// Extracts a SoundCloud `oauth_token` out of raw tokens, `OAuth`/`Bearer` headers,
/// `document.cookie`, JSON payloads, or DevTools cURL snippets.
pub fn extract_smart_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let bytes = trimmed.as_bytes();
    for (idx, _) in trimmed.match_indices("2-") {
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
            && parts[0] == "2"
            && parts[1].chars().all(|c| c.is_ascii_digit())
            && parts[2].chars().all(|c| c.is_ascii_digit())
            && parts[3].len() >= 6
        {
            return Some(cand);
        }
    }

    for key in ["oauth_token=", "oauth_token\":", "access_token\":"] {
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

    normalize_oauth_token(trimmed)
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
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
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
        cfg.oauth_session_id = unprotect_optional_secret(
            cfg.oauth_session_id.take(),
            |s| {
                let s = s.trim();
                if s.is_empty() || s == "undefined" || s == "null" {
                    None
                } else {
                    Some(s.to_string())
                }
            },
            &mut needs_dpapi_migration,
        );
        cfg.oauth_api_host = cfg
            .oauth_api_host
            .as_deref()
            .and_then(normalize_oauth_api_host);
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
        protect_optional_secret(&mut persisted.oauth_session_id)?;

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
        let raw = r#"{"theme_mode":"custom","custom_accent":[1,2,3],"background_image":"C:/old.png","panel_opacity":0.5,"audio_cache_limit_mb":12,"window_opacity":0.1,"eq_enabled":true,"eq_no_clip":false,"eq_gains":[99.0,-50.0,3.5,0,0,0,0,0,0,12.0]}"#;
        fs::write(&path, raw).unwrap();
        let loaded = AppConfig::load_from(&path);
        let _ = fs::remove_dir_all(&dir);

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
    }
}
