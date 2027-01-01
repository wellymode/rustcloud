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
    pub oauth_session_id: Option<String>,
    pub oauth_api_host: Option<String>,
    pub custom_oauth_api_host: Option<String>,
    /// Sign in straight to SoundCloud; off means through the gateway in `custom_oauth_api_host`.
    #[serde(default = "default_true")]
    pub direct_sign_in: bool,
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
            oauth_session_id: None,
            oauth_api_host: None,
            custom_oauth_api_host: None,
            direct_sign_in: true,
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

pub fn normalize_session_id(raw: &str) -> Option<String> {
    let cleaned = raw.trim().trim_matches('"').trim_matches('\'').trim();
    if cleaned.len() < 8 || cleaned.len() > 512 {
        return None;
    }
    if cleaned.eq_ignore_ascii_case("undefined") || cleaned.eq_ignore_ascii_case("null") {
        return None;
    }
    if !cleaned
        .bytes()
        .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b',' | b'"' | b'\''))
    {
        return None;
    }
    Some(cleaned.to_string())
}

/// Validates and canonicalizes an HTTPS OAuth gateway base URL (no trailing slash, no query/fragment).
pub fn normalize_oauth_api_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 256 {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    let is_localhost = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1"));
    if parsed.scheme() != "https" && !(parsed.scheme() == "http" && is_localhost) {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    let mut origin = format!("{}://{}", parsed.scheme(), host.to_ascii_lowercase());
    if let Some(port) = parsed.port() {
        origin.push_str(&format!(":{port}"));
    }
    let path = parsed.path().trim_end_matches('/');
    if !path.is_empty() && path != "/" {
        origin.push_str(path);
    }
    Some(origin)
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
        cfg.oauth_session_id = unprotect_optional_secret(
            cfg.oauth_session_id.take(),
            normalize_session_id,
            &mut needs_dpapi_migration,
        );
        cfg.oauth_api_host = cfg
            .oauth_api_host
            .as_deref()
            .and_then(normalize_oauth_api_host);
        cfg.custom_oauth_api_host = cfg
            .custom_oauth_api_host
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

        assert!(loaded.direct_sign_in);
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
    fn normalize_oauth_api_host_and_session_id_validate_strictly() {
        assert_eq!(
            normalize_oauth_api_host("https://MotlySuana.org/").as_deref(),
            Some("https://motlysuana.org")
        );
        assert_eq!(
            normalize_oauth_api_host("http://127.0.0.1:8080/").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(normalize_oauth_api_host("http://evil.example"), None);
        assert_eq!(normalize_oauth_api_host("https://user:pass@motlysuana.org"), None);
        assert_eq!(normalize_oauth_api_host("https://motlysuana.org/?x=1"), None);

        assert_eq!(normalize_session_id("undefined"), None);
        assert_eq!(normalize_session_id("short"), None);
        assert_eq!(
            normalize_session_id("  sess_1234567890abcdef  ").as_deref(),
            Some("sess_1234567890abcdef")
        );
    }
}
