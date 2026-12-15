//! Universal local browser cookie importer for SoundCloud `oauth_token` sessions.
//!
//! Supports:
//! - Chromium-family browsers on Windows (Chrome, Edge, Helium, Brave, Vivaldi, Opera,
//!   Opera GX, Chromium, Arc, Yandex, Thorium, and auto-discovered Chromium forks via
//!   `User Data\Local State`) using native Windows DPAPI + CNG AES-256-GCM (`bcrypt.dll`),
//!   with a pure-Rust SQLite v3 + WAL record parser (zero external crypto or SQLite crates).
//! - Firefox-family browsers (Firefox, Zen, LibreWolf, Floorp, Waterfox).
//!
//! Security boundary: never bypasses Chrome/Edge App-Bound Encryption (`v20`) or browser
//! file locks; instead reports clear, actionable guidance to the user.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use serde::Deserialize;

use crate::config::extract_smart_token;
use crate::platform::secrets;

const MAX_COOKIE_DB_BYTES: usize = 64 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 64 * 1024;
const MAX_OVERFLOW_PAGES: usize = 32;
const MAX_PROFILES_PER_BROWSER: usize = 16;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Result of scanning local browser profiles for an active SoundCloud `oauth_token` cookie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserImportOutcome {
    Found {
        token: String,
        browser: String,
    },
    Locked {
        browsers: Vec<String>,
    },
    AppBoundEncrypted {
        browsers: Vec<String>,
    },
    NotFound,
}

#[derive(Debug)]
enum ReadCookieDbError {
    Locked,
    Other,
}

#[derive(Debug, Clone)]
struct ChromiumUserDataDir {
    browser_name: String,
    user_data_dir: PathBuf,
    allow_root_profile: bool,
}

#[derive(Debug, Clone)]
struct ChromiumCookieCandidate {
    modified: SystemTime,
    browser_name: String,
    user_data_dir: PathBuf,
    db_path: PathBuf,
}

#[derive(Debug, Clone)]
struct CookieRow {
    creation_utc: i64,
    value: String,
    encrypted_value: Vec<u8>,
}

#[derive(Debug, Deserialize)]
struct LocalStateDto {
    os_crypt: Option<OsCryptDto>,
}

#[derive(Debug, Deserialize)]
struct OsCryptDto {
    encrypted_key: Option<String>,
}

struct ZeroizingBytes(Vec<u8>);

impl Drop for ZeroizingBytes {
    fn drop(&mut self) {
        for b in &mut self.0 {
            // Volatile write prevents dead-store elimination of key material.
            unsafe {
                std::ptr::write_volatile(b, 0);
            }
        }
    }
}

/// Scans installed Chromium-family browsers (Chrome, Edge, Helium, Brave, Vivaldi,
/// Opera, Chromium, Arc, Yandex, Thorium, and auto-discovered Chromium forks) for an
/// active SoundCloud `oauth_token` cookie.
pub fn import_chromium_cookie() -> BrowserImportOutcome {
    let candidates = collect_chromium_cookie_candidates(&discover_chromium_user_data_dirs());
    if candidates.is_empty() {
        return BrowserImportOutcome::NotFound;
    }

    let mut key_cache: HashMap<PathBuf, Option<ZeroizingBytes>> = HashMap::new();
    let mut locked_browsers = Vec::new();
    let mut app_bound_browsers = Vec::new();

    for cand in candidates {
        let db_bytes = match read_file_snapshot(&cand.db_path) {
            Ok(b) => b,
            Err(ReadCookieDbError::Locked) => {
                push_unique(&mut locked_browsers, &cand.browser_name);
                continue;
            }
            Err(ReadCookieDbError::Other) => continue,
        };

        let wal_path = append_filename_suffix(&cand.db_path, "-wal");
        let wal_bytes = if wal_path.is_file() {
            read_file_snapshot(&wal_path).ok()
        } else {
            None
        };

        let rows = extract_soundcloud_oauth_rows(&db_bytes, wal_bytes.as_deref());
        if rows.is_empty() {
            continue;
        }

        let mut saw_v20 = false;
        for row in rows {
            if let Some(tok) = extract_valid_sc_token(&row.value) {
                return BrowserImportOutcome::Found {
                    token: tok,
                    browser: cand.browser_name,
                };
            }

            if row.encrypted_value.is_empty() {
                continue;
            }

            if row.encrypted_value.starts_with(b"v20") {
                saw_v20 = true;
                continue;
            }

            if row.encrypted_value.starts_with(b"v10") || row.encrypted_value.starts_with(b"v11") {
                let key_opt = key_cache
                    .entry(cand.user_data_dir.clone())
                    .or_insert_with(|| load_chromium_aes_key(&cand.user_data_dir));
                if let Some(key) = key_opt.as_ref() {
                    if let Some(plain) = decrypt_v10_cookie(&row.encrypted_value, &key.0) {
                        if let Some(tok) = extract_token_from_decrypted_cookie(&plain) {
                            return BrowserImportOutcome::Found {
                                token: tok,
                                browser: cand.browser_name,
                            };
                        }
                    }
                }
                continue;
            }

            // Legacy pre-Chrome-80 DPAPI-only cookie blob.
            if row.encrypted_value.len() > 16 {
                if let Ok(plain) = secrets::unprotect_bytes(&row.encrypted_value) {
                    if let Some(tok) = extract_token_from_decrypted_cookie(&plain) {
                        return BrowserImportOutcome::Found {
                            token: tok,
                            browser: cand.browser_name,
                        };
                    }
                }
            }
        }

        if saw_v20 {
            push_unique(&mut app_bound_browsers, &cand.browser_name);
        }
    }

    if !locked_browsers.is_empty() {
        return BrowserImportOutcome::Locked {
            browsers: locked_browsers,
        };
    }
    if !app_bound_browsers.is_empty() {
        return BrowserImportOutcome::AppBoundEncrypted {
            browsers: app_bound_browsers,
        };
    }

    BrowserImportOutcome::NotFound
}

/// Scans local Firefox / Zen / LibreWolf / Floorp / Waterfox profile directories
/// (read-only temp copy) for an active SoundCloud `oauth_token` (`2-...`) cookie.
pub fn import_firefox_cookie() -> BrowserImportOutcome {
    let mut roots: Vec<(&'static str, PathBuf)> = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let base = PathBuf::from(appdata);
        roots.push(("Firefox", base.join("Mozilla").join("Firefox").join("Profiles")));
        roots.push(("Zen", base.join("zen").join("Profiles")));
        roots.push(("LibreWolf", base.join("librewolf").join("Profiles")));
        roots.push(("Floorp", base.join("Floorp").join("Profiles")));
        roots.push(("Waterfox", base.join("Waterfox").join("Profiles")));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let base = PathBuf::from(home);
        roots.push(("Firefox", base.join(".mozilla").join("firefox")));
        roots.push(("Zen", base.join(".zen")));
        roots.push(("LibreWolf", base.join(".librewolf")));
    }

    let mut db_files = Vec::new();
    for (browser, root) in roots {
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let db = entry.path().join("cookies.sqlite");
                if db.is_file() {
                    let modified = latest_db_mtime(&db);
                    db_files.push((modified, browser, db));
                }
            }
        }
    }

    db_files.sort_by_key(|a| std::cmp::Reverse(a.0));

    for (_, browser, db_path) in db_files {
        for candidate_path in [db_path.with_file_name("cookies.sqlite-wal"), db_path] {
            if !candidate_path.is_file() {
                continue;
            }
            if let Ok(raw) = read_file_snapshot(&candidate_path) {
                if let Some(tok) = scan_bytes_for_oauth_token(&raw) {
                    return BrowserImportOutcome::Found {
                        token: tok,
                        browser: browser.to_string(),
                    };
                }
            }
        }
    }

    BrowserImportOutcome::NotFound
}

/// Scans binary SQLite cookie records for a valid SoundCloud `oauth_token` string near `oauth_token`.
pub fn scan_bytes_for_oauth_token(raw: &[u8]) -> Option<String> {
    let mut search_from = 0usize;
    let needle = b"oauth_token";
    let mut best: Option<String> = None;

    while let Some(rel) = raw[search_from..]
        .windows(needle.len())
        .position(|w| w == needle)
    {
        let pos = search_from + rel;
        let win_end = (pos + 220).min(raw.len());
        let win = &raw[pos..win_end];
        let text = String::from_utf8_lossy(win);
        if let Some(tok) = extract_valid_sc_token(&text) {
            best = Some(tok);
        }
        search_from = pos + needle.len();
    }

    best
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|existing| existing == item) {
        list.push(item.to_string());
    }
}

fn extract_valid_sc_token(text: &str) -> Option<String> {
    extract_smart_token(text).filter(|tok| tok.starts_with("2-"))
}

/// Extracts a SoundCloud `2-...` token from decrypted Chromium cookie bytes,
/// handling both pre-v130 plaintext cookies and Chromium 130+ (DB version >= 24)
/// cookies where a 32-byte SHA-256(host_key) digest precedes the cookie value.
pub(crate) fn extract_token_from_decrypted_cookie(plain: &[u8]) -> Option<String> {
    if let Ok(s) = std::str::from_utf8(plain) {
        if let Some(tok) = extract_valid_sc_token(s) {
            return Some(tok);
        }
    }
    if plain.len() > 32 {
        if let Ok(s) = std::str::from_utf8(&plain[32..]) {
            if let Some(tok) = extract_valid_sc_token(s) {
                return Some(tok);
            }
        }
    }
    let lossy = String::from_utf8_lossy(plain);
    extract_valid_sc_token(&lossy)
}

fn decrypt_v10_cookie(enc: &[u8], key: &[u8]) -> Option<Vec<u8>> {
    // Format: "v10" or "v11" (3B) + nonce (12B) + ciphertext (NB) + GCM tag (16B).
    if enc.len() < 3 + 12 + 16 {
        return None;
    }
    let nonce = &enc[3..15];
    let ciphertext = &enc[15..enc.len() - 16];
    let tag = &enc[enc.len() - 16..];
    secrets::decrypt_aes_256_gcm(key, nonce, ciphertext, tag).ok()
}

fn load_chromium_aes_key(user_data_dir: &Path) -> Option<ZeroizingBytes> {
    let local_state_path = user_data_dir.join("Local State");
    let raw = fs::read_to_string(&local_state_path).ok()?;
    let parsed: LocalStateDto = serde_json::from_str(&raw).ok()?;
    let b64 = parsed.os_crypt?.encrypted_key?;
    let decoded = secrets::decode_base64(b64.trim()).ok()?;
    let dpapi_blob = decoded.strip_prefix(b"DPAPI")?;
    let key = secrets::unprotect_bytes(dpapi_blob).ok()?;
    if key.len() != 32 {
        return None;
    }
    Some(ZeroizingBytes(key))
}

fn append_filename_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn latest_db_mtime(db_path: &Path) -> SystemTime {
    let base_mtime = db_path
        .metadata()
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let wal_path = append_filename_suffix(db_path, "-wal");
    let wal_mtime = wal_path
        .metadata()
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    base_mtime.max(wal_mtime)
}

fn is_sharing_or_lock_error(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::PermissionDenied {
        return true;
    }
    // Windows ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33), ERROR_ACCESS_DENIED (5).
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

fn read_file_snapshot(path: &Path) -> Result<Vec<u8>, ReadCookieDbError> {
    if let Ok(meta) = path.metadata() {
        if meta.len() as usize > MAX_COOKIE_DB_BYTES {
            return Err(ReadCookieDbError::Other);
        }
    }

    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!(
        "rustcloud_cookie_snap_{}_{}.tmp",
        std::process::id(),
        seq
    ));

    match fs::copy(path, &tmp) {
        Ok(_) => {
            let res = fs::read(&tmp);
            let _ = fs::remove_file(&tmp);
            res.map_err(|_| ReadCookieDbError::Other)
        }
        Err(copy_err) => {
            let _ = fs::remove_file(&tmp);
            match fs::read(path) {
                Ok(bytes) => Ok(bytes),
                Err(read_err) => {
                    if is_sharing_or_lock_error(&copy_err) || is_sharing_or_lock_error(&read_err) {
                        Err(ReadCookieDbError::Locked)
                    } else {
                        Err(ReadCookieDbError::Other)
                    }
                }
            }
        }
    }
}

fn canonical_dedup_key(path: &Path) -> String {
    let norm = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = norm.to_string_lossy();
    #[cfg(target_os = "windows")]
    {
        s.to_ascii_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        s.into_owned()
    }
}

fn discover_chromium_user_data_dirs() -> Vec<ChromiumUserDataDir> {
    let mut results = Vec::new();
    let mut seen = HashSet::<String>::new();

    let mut add_if_exists = |browser_name: String, dir: PathBuf, allow_root_profile: bool| {
        if !dir.is_dir() || !dir.join("Local State").is_file() {
            return;
        }
        let key = canonical_dedup_key(&dir);
        if seen.insert(key) {
            results.push(ChromiumUserDataDir {
                browser_name,
                user_data_dir: dir,
                allow_root_profile,
            });
        }
    };

    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        let known_local: &[(&str, &[&str])] = &[
            ("Chrome", &["Google", "Chrome", "User Data"]),
            ("Chrome Beta", &["Google", "Chrome Beta", "User Data"]),
            ("Chrome Dev", &["Google", "Chrome Dev", "User Data"]),
            ("Chrome Canary", &["Google", "Chrome SxS", "User Data"]),
            ("Edge", &["Microsoft", "Edge", "User Data"]),
            ("Edge Beta", &["Microsoft", "Edge Beta", "User Data"]),
            ("Edge Dev", &["Microsoft", "Edge Dev", "User Data"]),
            ("Edge Canary", &["Microsoft", "Edge SxS", "User Data"]),
            ("Helium", &["imput", "Helium", "User Data"]),
            ("Helium", &["net.imput.helium", "User Data"]),
            ("Brave", &["BraveSoftware", "Brave-Browser", "User Data"]),
            ("Brave Beta", &["BraveSoftware", "Brave-Browser-Beta", "User Data"]),
            ("Brave Nightly", &["BraveSoftware", "Brave-Browser-Nightly", "User Data"]),
            ("Vivaldi", &["Vivaldi", "User Data"]),
            ("Chromium", &["Chromium", "User Data"]),
            ("Thorium", &["Thorium", "User Data"]),
            ("Yandex", &["Yandex", "YandexBrowser", "User Data"]),
            ("Supermium", &["Supermium", "User Data"]),
            ("Cromite", &["Cromite", "User Data"]),
            ("Ungoogled Chromium", &["Ungoogled Chromium", "User Data"]),
            (
                "Arc",
                &[
                    "Packages",
                    "TheBrowserCompany.Arc_ttt1ap7akyb4t",
                    "LocalCache",
                    "Local",
                    "Arc",
                    "User Data",
                ],
            ),
        ];

        for (name, parts) in known_local {
            let mut p = base.clone();
            for part in *parts {
                p.push(part);
            }
            add_if_exists((*name).to_string(), p, false);
        }

        // Universal auto-discovery for any other Chromium fork (<App>\User Data or <Vendor>\<App>\User Data).
        // Requiring a `User Data` folder avoids false positives on Electron apps (Discord, VS Code, etc.).
        scan_generic_chromium_user_data(&base, &mut add_if_exists);
    }

    if let Some(roaming) = std::env::var_os("APPDATA") {
        let base = PathBuf::from(roaming);
        add_if_exists(
            "Opera".to_string(),
            base.join("Opera Software").join("Opera Stable"),
            true,
        );
        add_if_exists(
            "Opera GX".to_string(),
            base.join("Opera Software").join("Opera GX Stable"),
            true,
        );
        add_if_exists(
            "Opera Air".to_string(),
            base.join("Opera Software").join("Opera Air Stable"),
            true,
        );
        scan_generic_chromium_user_data(&base, &mut add_if_exists);
    }

    #[cfg(not(target_os = "windows"))]
    if let Some(home) = std::env::var_os("HOME") {
        let config = PathBuf::from(home).join(".config");
        for (name, rel) in [
            ("Chrome", "google-chrome"),
            ("Edge", "microsoft-edge"),
            ("Brave", "BraveSoftware/Brave-Browser"),
            ("Vivaldi", "vivaldi"),
            ("Chromium", "chromium"),
            ("Helium", "net.imput.helium"),
            ("Helium", "helium"),
            ("Opera", "opera"),
        ] {
            add_if_exists(name.to_string(), config.join(rel), true);
        }
    }

    results
}

fn scan_generic_chromium_user_data<F>(base: &Path, add_if_exists: &mut F)
where
    F: FnMut(String, PathBuf, bool),
{
    let Ok(level1) = fs::read_dir(base) else {
        return;
    };

    for entry1 in level1.flatten() {
        let p1 = entry1.path();
        if !p1.is_dir() {
            continue;
        }
        let name1 = entry1.file_name().to_string_lossy().to_string();
        if is_skipped_scan_dir(&name1) {
            continue;
        }

        let ud1 = p1.join("User Data");
        if ud1.join("Local State").is_file() {
            add_if_exists(clean_browser_display_name(&name1), ud1, false);
            continue;
        }

        let Ok(level2) = fs::read_dir(&p1) else {
            continue;
        };
        for entry2 in level2.flatten() {
            let p2 = entry2.path();
            if !p2.is_dir() {
                continue;
            }
            let ud2 = p2.join("User Data");
            if ud2.join("Local State").is_file() {
                let name2 = entry2.file_name().to_string_lossy().to_string();
                add_if_exists(clean_browser_display_name(&name2), ud2, false);
            }
        }
    }
}

fn is_skipped_scan_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "temp"
            | "tmp"
            | "packages"
            | "programs"
            | "crashdumps"
            | "d3dscache"
            | "cache"
            | "nvidia"
            | "amd"
            | "intel"
            | "steam"
            | "pip"
            | "npm"
            | "npm-cache"
            | "yarn"
            | "pnpm"
            | "nuget"
            | "rustcloud"
    )
}

fn clean_browser_display_name(folder: &str) -> String {
    let trimmed = folder.trim();
    if let Some(rest) = trimmed.strip_prefix("net.imput.") {
        if rest.eq_ignore_ascii_case("helium") {
            return "Helium".to_string();
        }
    }
    if trimmed.is_empty() {
        "Chromium".to_string()
    } else {
        trimmed.to_string()
    }
}

fn collect_chromium_cookie_candidates(
    roots: &[ChromiumUserDataDir],
) -> Vec<ChromiumCookieCandidate> {
    let mut candidates = Vec::new();
    let mut seen_db = HashSet::<String>::new();

    for root in roots {
        let mut profile_dirs = Vec::new();
        if root.allow_root_profile {
            profile_dirs.push(root.user_data_dir.clone());
        }

        let default_dir = root.user_data_dir.join("Default");
        if default_dir.is_dir() {
            profile_dirs.push(default_dir);
        }

        if let Ok(entries) = fs::read_dir(&root.user_data_dir) {
            for entry in entries.flatten() {
                if profile_dirs.len() >= MAX_PROFILES_PER_BROWSER {
                    break;
                }
                let p = entry.path();
                if !p.is_dir() {
                    continue;
                }
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.starts_with("Profile ") || fname == "Guest Profile" {
                    profile_dirs.push(p);
                }
            }
        }

        for prof_dir in profile_dirs {
            for db_path in [prof_dir.join("Network").join("Cookies"), prof_dir.join("Cookies")] {
                if !db_path.is_file() {
                    continue;
                }
                let key = canonical_dedup_key(&db_path);
                if seen_db.insert(key) {
                    candidates.push(ChromiumCookieCandidate {
                        modified: latest_db_mtime(&db_path),
                        browser_name: root.browser_name.clone(),
                        user_data_dir: root.user_data_dir.clone(),
                        db_path,
                    });
                }
            }
        }
    }

    // Check whichever Chromium browser/profile was used most recently first.
    candidates.sort_by_key(|c| std::cmp::Reverse(c.modified));
    candidates
}

// ── Minimal, pure-Rust SQLite v3 + WAL table-leaf record reader ────────────────

#[derive(Debug)]
enum SqliteValue<'a> {
    Null,
    Int(i64),
    Float,
    Text(&'a [u8]),
    Blob(&'a [u8]),
}

/// Parses Chromium's `Cookies` SQLite database (plus optional `Cookies-wal`) and returns
/// all SoundCloud `oauth_token` rows ordered newest-first.
fn extract_soundcloud_oauth_rows(
    db: &[u8],
    wal: Option<&[u8]>,
) -> Vec<CookieRow> {
    if db.len() < 100 || &db[..16] != b"SQLite format 3\0" {
        return Vec::new();
    }

    let raw_page_size = u16::from_be_bytes([db[16], db[17]]);
    let page_size = if raw_page_size == 1 {
        65536usize
    } else {
        raw_page_size as usize
    };
    if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
        return Vec::new();
    }
    let reserved = db[20] as usize;
    if reserved >= page_size || page_size - reserved < 64 {
        return Vec::new();
    }
    let usable_size = page_size - reserved;

    // Build WAL page override map (latest valid frame wins per 1-indexed page number).
    let mut wal_overrides: HashMap<u32, usize> = HashMap::new();
    let mut max_page = (db.len() / page_size) as u32;
    if let Some(wal_bytes) = wal {
        parse_wal_frames(wal_bytes, page_size, &mut wal_overrides, &mut max_page);
    }

    let get_page = |page_no: u32| -> Option<&[u8]> {
        if page_no == 0 {
            return None;
        }
        if let Some(&wal_off) = wal_overrides.get(&page_no) {
            let wal_bytes = wal?;
            return wal_bytes.get(wal_off..wal_off + page_size);
        }
        let start = (page_no as usize - 1).checked_mul(page_size)?;
        db.get(start..start + page_size)
    };

    let mut rows = Vec::new();
    for page_no in 1..=max_page {
        let Some(page) = get_page(page_no) else {
            continue;
        };
        let hdr_off = if page_no == 1 { 100 } else { 0 };
        if hdr_off + 8 > page.len() || page[hdr_off] != 0x0D {
            continue;
        }
        let cell_count = u16::from_be_bytes([page[hdr_off + 3], page[hdr_off + 4]]) as usize;
        let ptr_array_start = hdr_off + 8;
        if ptr_array_start + cell_count * 2 > page.len() {
            continue;
        }

        for i in 0..cell_count {
            let p_off = ptr_array_start + i * 2;
            let cell_off = u16::from_be_bytes([page[p_off], page[p_off + 1]]) as usize;
            if cell_off >= usable_size {
                continue;
            }
            if let Some(payload) = read_table_leaf_cell_payload(page, cell_off, usable_size, &get_page)
            {
                if let Some(row) = parse_cookie_record(&payload) {
                    rows.push(row);
                }
            }
        }
    }

    rows.sort_by(|a, b| b.creation_utc.cmp(&a.creation_utc));
    rows
}

fn parse_wal_frames(
    wal: &[u8],
    page_size: usize,
    overrides: &mut HashMap<u32, usize>,
    max_page: &mut u32,
) {
    if wal.len() < 32 {
        return;
    }
    let magic = u32::from_be_bytes([wal[0], wal[1], wal[2], wal[3]]);
    if magic != 0x377f_0682 && magic != 0x377f_0683 {
        return;
    }
    let wal_page_size = u32::from_be_bytes([wal[8], wal[9], wal[10], wal[11]]) as usize;
    if wal_page_size != page_size {
        return;
    }
    let salt1 = &wal[16..20];
    let salt2 = &wal[20..24];
    let frame_size = 24 + page_size;
    let mut off = 32usize;

    while off + frame_size <= wal.len() {
        let frame_salt1 = &wal[off + 8..off + 12];
        let frame_salt2 = &wal[off + 12..off + 16];
        if frame_salt1 != salt1 || frame_salt2 != salt2 {
            break;
        }
        let page_no = u32::from_be_bytes([wal[off], wal[off + 1], wal[off + 2], wal[off + 3]]);
        if page_no > 0 {
            overrides.insert(page_no, off + 24);
            if page_no > *max_page {
                *max_page = page_no;
            }
        }
        off += frame_size;
    }
}

fn read_table_leaf_cell_payload<'a, F>(
    page: &'a [u8],
    cell_off: usize,
    usable_size: usize,
    get_page: &F,
) -> Option<Vec<u8>>
where
    F: Fn(u32) -> Option<&'a [u8]>,
{
    let mut pos = cell_off;
    let payload_len = read_varint(page, &mut pos)? as usize;
    if payload_len == 0 || payload_len > MAX_RECORD_BYTES {
        return None;
    }
    let _rowid = read_varint(page, &mut pos)?;

    let max_local = usable_size.saturating_sub(35);
    if payload_len <= max_local {
        let end = pos.checked_add(payload_len)?;
        return Some(page.get(pos..end)?.to_vec());
    }

    let min_local = ((usable_size - 12) * 32 / 255).saturating_sub(23);
    let k = min_local + ((payload_len - min_local) % (usable_size - 4));
    let inline_len = if k <= max_local { k } else { min_local };
    let inline_end = pos.checked_add(inline_len)?;
    let ptr_end = inline_end.checked_add(4)?;
    if ptr_end > usable_size {
        return None;
    }

    let mut out = Vec::with_capacity(payload_len);
    out.extend_from_slice(page.get(pos..inline_end)?);

    let mut next_ovf = u32::from_be_bytes([
        page[inline_end],
        page[inline_end + 1],
        page[inline_end + 2],
        page[inline_end + 3],
    ]);
    let mut hops = 0usize;
    while out.len() < payload_len && next_ovf != 0 && hops < MAX_OVERFLOW_PAGES {
        hops += 1;
        let ovf_page = get_page(next_ovf)?;
        if ovf_page.len() < usable_size || usable_size < 4 {
            return None;
        }
        next_ovf = u32::from_be_bytes([ovf_page[0], ovf_page[1], ovf_page[2], ovf_page[3]]);
        let take = (payload_len - out.len()).min(usable_size - 4);
        out.extend_from_slice(ovf_page.get(4..4 + take)?);
    }

    if out.len() == payload_len {
        Some(out)
    } else {
        None
    }
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    for i in 0..9 {
        let b = *buf.get(*pos)?;
        *pos += 1;
        if i == 8 {
            val = (val << 8) | (b as u64);
            return Some(val);
        }
        val = (val << 7) | ((b & 0x7f) as u64);
        if (b & 0x80) == 0 {
            return Some(val);
        }
    }
    Some(val)
}

fn parse_cookie_record(payload: &[u8]) -> Option<CookieRow> {
    let mut pos = 0usize;
    let header_len = read_varint(payload, &mut pos)? as usize;
    if header_len < pos || header_len > payload.len() {
        return None;
    }

    let mut serial_types = Vec::with_capacity(20);
    while pos < header_len {
        let st = read_varint(payload, &mut pos)?;
        serial_types.push(st);
        if serial_types.len() > 48 {
            return None;
        }
    }
    // Chromium `cookies` table has at least 10 columns; skip `meta` or tiny tables fast.
    if serial_types.len() < 6 {
        return None;
    }

    let mut data_pos = header_len;
    let mut cols = Vec::with_capacity(serial_types.len());
    for st in serial_types {
        let val = match st {
            0 => SqliteValue::Null,
            1 => {
                let b = *payload.get(data_pos)?;
                data_pos += 1;
                SqliteValue::Int((b as i8) as i64)
            }
            2 => {
                let s = payload.get(data_pos..data_pos + 2)?;
                data_pos += 2;
                SqliteValue::Int(i16::from_be_bytes([s[0], s[1]]) as i64)
            }
            3 => {
                let s = payload.get(data_pos..data_pos + 3)?;
                data_pos += 3;
                let sign = if s[0] & 0x80 != 0 { 0xff } else { 0x00 };
                SqliteValue::Int(i32::from_be_bytes([sign, s[0], s[1], s[2]]) as i64)
            }
            4 => {
                let s = payload.get(data_pos..data_pos + 4)?;
                data_pos += 4;
                SqliteValue::Int(i32::from_be_bytes([s[0], s[1], s[2], s[3]]) as i64)
            }
            5 => {
                let s = payload.get(data_pos..data_pos + 6)?;
                data_pos += 6;
                let sign = if s[0] & 0x80 != 0 { 0xff } else { 0x00 };
                SqliteValue::Int(i64::from_be_bytes([
                    sign, sign, s[0], s[1], s[2], s[3], s[4], s[5],
                ]))
            }
            6 => {
                let s = payload.get(data_pos..data_pos + 8)?;
                data_pos += 8;
                SqliteValue::Int(i64::from_be_bytes([
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                ]))
            }
            7 => {
                payload.get(data_pos..data_pos + 8)?;
                data_pos += 8;
                SqliteValue::Float
            }
            8 => SqliteValue::Int(0),
            9 => SqliteValue::Int(1),
            10 | 11 => return None,
            n if n >= 12 && n % 2 == 0 => {
                let len = ((n - 12) / 2) as usize;
                let s = payload.get(data_pos..data_pos + len)?;
                data_pos += len;
                SqliteValue::Blob(s)
            }
            n => {
                let len = ((n - 13) / 2) as usize;
                let s = payload.get(data_pos..data_pos + len)?;
                data_pos += len;
                SqliteValue::Text(s)
            }
        };
        cols.push(val);
    }

    // Match SoundCloud host_key in early columns (index 1..=3 across Chromium schema versions).
    let has_sc_host = cols.iter().take(5).any(|v| match v {
        SqliteValue::Text(t) => is_soundcloud_host(t),
        _ => false,
    });
    if !has_sc_host {
        return None;
    }

    // Find the `name` column == "oauth_token", followed by `value` and `encrypted_value`.
    let name_idx = cols.iter().take(7).position(|v| match v {
        SqliteValue::Text(t) => *t == b"oauth_token",
        _ => false,
    })?;

    let value = match cols.get(name_idx + 1) {
        Some(SqliteValue::Text(t)) => String::from_utf8_lossy(t).into_owned(),
        _ => String::new(),
    };
    let encrypted_value = match cols.get(name_idx + 2) {
        Some(SqliteValue::Blob(b)) | Some(SqliteValue::Text(b)) => b.to_vec(),
        _ => Vec::new(),
    };
    let creation_utc = match cols.first() {
        Some(SqliteValue::Int(ts)) => *ts,
        _ => 0,
    };

    Some(CookieRow {
        creation_utc,
        value,
        encrypted_value,
    })
}

fn is_soundcloud_host(raw: &[u8]) -> bool {
    let Ok(s) = std::str::from_utf8(raw) else {
        return false;
    };
    let host = s.trim().to_ascii_lowercase();
    host == "soundcloud.com" || host.ends_with(".soundcloud.com")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        if v <= 0x7f {
            out.push(v as u8);
            return;
        }
        let mut buf = [0u8; 9];
        let mut idx = 0usize;
        while v > 0 {
            buf[idx] = (v & 0x7f) as u8;
            v >>= 7;
            idx += 1;
        }
        for i in (0..idx).rev() {
            let mut b = buf[i];
            if i != 0 {
                b |= 0x80;
            }
            out.push(b);
        }
    }

    fn build_sqlite_cookie_record(
        creation_utc: i64,
        host_key: &str,
        name: &str,
        value: &str,
        encrypted_value: &[u8],
    ) -> Vec<u8> {
        let mut hdr = Vec::new();
        let mut body = Vec::new();

        // col 0: creation_utc (i64, serial type 6)
        encode_varint(6, &mut hdr);
        body.extend_from_slice(&creation_utc.to_be_bytes());
        // col 1: host_key (TEXT)
        encode_varint((host_key.len() * 2 + 13) as u64, &mut hdr);
        body.extend_from_slice(host_key.as_bytes());
        // col 2: top_frame_site_key (TEXT empty)
        encode_varint(13, &mut hdr);
        // col 3: name (TEXT)
        encode_varint((name.len() * 2 + 13) as u64, &mut hdr);
        body.extend_from_slice(name.as_bytes());
        // col 4: value (TEXT)
        encode_varint((value.len() * 2 + 13) as u64, &mut hdr);
        body.extend_from_slice(value.as_bytes());
        // col 5: encrypted_value (BLOB)
        encode_varint((encrypted_value.len() * 2 + 12) as u64, &mut hdr);
        body.extend_from_slice(encrypted_value);
        // col 6: path (TEXT "/")
        encode_varint(15, &mut hdr);
        body.push(b'/');

        let mut header_len_bytes = Vec::new();
        encode_varint((hdr.len() + 1) as u64, &mut header_len_bytes);
        if header_len_bytes.len() > 1 {
            header_len_bytes.clear();
            encode_varint((hdr.len() + 2) as u64, &mut header_len_bytes);
        }

        let mut record = Vec::new();
        record.extend_from_slice(&header_len_bytes);
        record.extend_from_slice(&hdr);
        record.extend_from_slice(&body);
        record
    }

    fn build_single_page_sqlite(records: &[Vec<u8>]) -> Vec<u8> {
        let page_size = 4096usize;
        let mut db = vec![0u8; page_size];
        db[..16].copy_from_slice(b"SQLite format 3\0");
        db[16..18].copy_from_slice(&(page_size as u16).to_be_bytes());
        db[18] = 1;
        db[19] = 1;

        // Page 1 table-leaf header starts at offset 100.
        db[100] = 0x0D;
        db[103..105].copy_from_slice(&(records.len() as u16).to_be_bytes());

        let mut write_cursor = page_size;
        for (i, rec) in records.iter().enumerate() {
            let mut cell = Vec::new();
            encode_varint(rec.len() as u64, &mut cell);
            encode_varint((i + 1) as u64, &mut cell);
            cell.extend_from_slice(rec);

            write_cursor -= cell.len();
            db[write_cursor..write_cursor + cell.len()].copy_from_slice(&cell);

            let ptr_off = 108 + i * 2;
            db[ptr_off..ptr_off + 2].copy_from_slice(&(write_cursor as u16).to_be_bytes());
        }
        db
    }

    #[test]
    fn extracts_soundcloud_oauth_rows_sorted_newest_first() {
        let rec_other = build_sqlite_cookie_record(100, ".google.com", "oauth_token", "2-1-2-WrongDomain", b"");
        let rec_old = build_sqlite_cookie_record(
            133_000_000_000,
            ".soundcloud.com",
            "oauth_token",
            "",
            b"v10oldpayloadbytes",
        );
        let rec_new = build_sqlite_cookie_record(
            134_000_000_000,
            "soundcloud.com",
            "oauth_token",
            "",
            b"v10newpayloadbytes",
        );
        let db = build_single_page_sqlite(&[rec_other, rec_old, rec_new]);

        let rows = extract_soundcloud_oauth_rows(&db, None);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].creation_utc, 134_000_000_000);
        assert_eq!(rows[0].encrypted_value, b"v10newpayloadbytes");
        assert_eq!(rows[1].creation_utc, 133_000_000_000);
        assert_eq!(rows[1].encrypted_value, b"v10oldpayloadbytes");
    }

    #[test]
    fn wal_override_replaces_stale_page_in_sqlite_reader() {
        let old_rec = build_sqlite_cookie_record(10, ".soundcloud.com", "oauth_token", "2-111-222-OldToken1234", b"");
        let new_rec = build_sqlite_cookie_record(20, ".soundcloud.com", "oauth_token", "2-111-222-WalFreshToken9", b"");
        let db = build_single_page_sqlite(&[old_rec]);
        let updated_page = build_single_page_sqlite(&[new_rec]);

        let mut wal = vec![0u8; 32 + 24 + 4096];
        wal[0..4].copy_from_slice(&0x377f_0682u32.to_be_bytes());
        wal[8..12].copy_from_slice(&4096u32.to_be_bytes());
        wal[16..20].copy_from_slice(&[1, 2, 3, 4]);
        wal[20..24].copy_from_slice(&[5, 6, 7, 8]);
        // Frame 1: page_no = 1, matching salts.
        wal[32..36].copy_from_slice(&1u32.to_be_bytes());
        wal[40..44].copy_from_slice(&[1, 2, 3, 4]);
        wal[44..48].copy_from_slice(&[5, 6, 7, 8]);
        wal[56..56 + 4096].copy_from_slice(&updated_page);

        let rows = extract_soundcloud_oauth_rows(&db, Some(&wal));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].value, "2-111-222-WalFreshToken9");
    }

    #[test]
    fn extracts_token_with_and_without_chrome_130_sha256_prefix() {
        let plain = b"2-298612-102030-PreChrome130Tok";
        assert_eq!(
            extract_token_from_decrypted_cookie(plain).as_deref(),
            Some("2-298612-102030-PreChrome130Tok")
        );

        // Simulate Chrome 130+ 32-byte SHA-256(host_key) whose last byte is ASCII alphanumeric ('A'),
        // which would otherwise trip boundary checks if not stripped at offset 32.
        let mut prefixed = vec![0x9fu8; 31];
        prefixed.push(b'A');
        prefixed.extend_from_slice(b"2-298612-102030-Chrome130TokenX");
        assert_eq!(
            extract_token_from_decrypted_cookie(&prefixed).as_deref(),
            Some("2-298612-102030-Chrome130TokenX")
        );
    }

    #[test]
    fn scans_firefox_sqlite_payload_for_soundcloud_oauth_token() {
        let mut fake_sqlite = b"random header noise ".to_vec();
        fake_sqlite.extend_from_slice(b"oauth_token\x02\x002-298612-102030-ValidToken9999\x00soundcloud.com");
        assert_eq!(
            scan_bytes_for_oauth_token(&fake_sqlite).as_deref(),
            Some("2-298612-102030-ValidToken9999")
        );
    }
}
