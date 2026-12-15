//! On-demand GitHub Releases update checker (zero background polling).

use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde::Deserialize;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_RELEASES_API_URL: &str =
    "https://api.github.com/repos/wellymode/rustcloud/releases/latest";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate {
        latest: String,
    },
    UpdateAvailable {
        latest: String,
        download_url: String,
        release_url: String,
    },
    NoReleasesYet,
    Error(String),
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseDto {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAssetDto>,
}

#[derive(Debug, Deserialize)]
struct GitHubAssetDto {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    is_prerelease: bool,
}

fn parse_semver(raw: &str) -> Option<SemVer> {
    let cleaned = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or(raw.trim());
    let (core, pre) = match cleaned.split_once('-') {
        Some((c, p)) => (c, !p.is_empty()),
        None => (cleaned, false),
    };
    let core = core.split('+').next().unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some(SemVer {
        major,
        minor,
        patch,
        is_prerelease: pre,
    })
}

/// Returns `true` when `latest` represents a strictly newer version than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let (Some(cur), Some(lat)) = (parse_semver(current), parse_semver(latest)) else {
        return false;
    };
    let cur_tuple = (cur.major, cur.minor, cur.patch);
    let lat_tuple = (lat.major, lat.minor, lat.patch);
    if lat_tuple != cur_tuple {
        return lat_tuple > cur_tuple;
    }
    // Same major.minor.patch: stable release is newer than a pre-release.
    cur.is_prerelease && !lat.is_prerelease
}

fn select_windows_download_url(release: &GitHubReleaseDto) -> String {
    let setup_exe = release.assets.iter().find(|a| {
        let l = a.name.to_ascii_lowercase();
        l.ends_with(".exe") && (l.contains("setup") || l.contains("installer"))
    });
    if let Some(asset) = setup_exe {
        return asset.browser_download_url.clone();
    }
    let any_exe = release
        .assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"));
    if let Some(asset) = any_exe {
        return asset.browser_download_url.clone();
    }
    release.html_url.clone()
}

fn evaluate_release_json(body: &str, current_version: &str) -> Result<UpdateStatus, String> {
    let release: GitHubReleaseDto =
        serde_json::from_str(body).map_err(|e| format!("Invalid release payload: {e}"))?;
    let latest_clean = release.tag_name.trim().to_string();
    if is_newer_version(current_version, &latest_clean) {
        let download_url = select_windows_download_url(&release);
        Ok(UpdateStatus::UpdateAvailable {
            latest: latest_clean,
            download_url,
            release_url: release.html_url,
        })
    } else {
        Ok(UpdateStatus::UpToDate {
            latest: latest_clean,
        })
    }
}

/// Queries GitHub Releases API strictly on demand and returns the resolved `UpdateStatus`.
pub async fn check_github_updates(http: &Client) -> UpdateStatus {
    let resp = match http
        .get(GITHUB_RELEASES_API_URL)
        .header("User-Agent", format!("RustCloud/{APP_VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return UpdateStatus::Error(format!("Network error: {e}")),
    };

    if resp.status() == StatusCode::NOT_FOUND {
        return UpdateStatus::NoReleasesYet;
    }
    if resp.status() == StatusCode::FORBIDDEN {
        return UpdateStatus::Error("GitHub API rate limit reached — try again later".to_string());
    }
    if !resp.status().is_success() {
        return UpdateStatus::Error(format!("GitHub returned HTTP {}", resp.status().as_u16()));
    }

    match resp.text().await {
        Ok(body) => match evaluate_release_json(&body, APP_VERSION) {
            Ok(status) => status,
            Err(e) => UpdateStatus::Error(e),
        },
        Err(e) => UpdateStatus::Error(format!("Failed to read response: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_multi_digit_and_prerelease() {
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.9.0", "v0.10.0"));
        assert!(is_newer_version("1.0.0-beta.1", "v1.0.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("1.0.0", "v1.0.0-rc.1"));
    }

    #[test]
    fn release_json_prefers_setup_installer_asset_over_standalone_exe() {
        let json = r#"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/wellymode/rustcloud/releases/tag/v0.2.0",
            "assets": [
                {
                    "name": "rustcloud.exe",
                    "browser_download_url": "https://github.com/wellymode/rustcloud/releases/download/v0.2.0/rustcloud.exe"
                },
                {
                    "name": "RustCloud-Setup-0.2.0.exe",
                    "browser_download_url": "https://github.com/wellymode/rustcloud/releases/download/v0.2.0/RustCloud-Setup-0.2.0.exe"
                }
            ]
        }"#;

        let st = evaluate_release_json(json, "0.1.0").expect("valid json");
        assert_eq!(
            st,
            UpdateStatus::UpdateAvailable {
                latest: "v0.2.0".to_string(),
                download_url: "https://github.com/wellymode/rustcloud/releases/download/v0.2.0/RustCloud-Setup-0.2.0.exe".to_string(),
                release_url: "https://github.com/wellymode/rustcloud/releases/tag/v0.2.0".to_string(),
            }
        );

        let same = evaluate_release_json(json, "0.2.0").expect("valid json");
        assert_eq!(
            same,
            UpdateStatus::UpToDate {
                latest: "v0.2.0".to_string(),
            }
        );
    }
}
