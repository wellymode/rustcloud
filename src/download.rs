//! Native track downloader, streaming MP3/WAV transcoder, and zero-bloat metadata/cover-art tagger.
//!
//! Supports streaming disk-to-disk tagging and on-demand transcoding with minimal RAM overhead for:
//! - MP3 (`.mp3`) & ADTS AAC (`.aac`) via ID3v2.3 (`TIT2`, `TPE1`, `TPE2`, `TALB`, `TCON`, `TYER`, `COMM`, `WOAS`, `APIC`),
//!   automatically transcoding SoundCloud AAC/Opus streams via static `mp3lame-encoder` when `.mp3` is requested
//! - M4A / MP4 / HLS fMP4 (`.m4a`) via ISO BMFF `moov -> udta -> meta -> hdlr + ilst` (`©nam`, `©ART`, `aART`, `©alb`, `©gen`, `©day`, `©cmt`, `covr`)
//!   plus HLS `mvhd` / `tkhd` / `mvex -> mehd` duration repair
//! - WAV (`.wav`) via streaming 16-bit PCM with RIFF `LIST/INFO` + embedded `id3 ` cover-art chunk
//! - Ogg Opus (`.opus`) via RFC 7845 `OpusTags` + Vorbis `METADATA_BLOCK_PICTURE`

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use image::ImageFormat;
use ogg::reading::PacketReader;
use ogg::writing::{PacketWriteEndInfo, PacketWriter};
use rodio::{Decoder, Source};

use crate::api::stream::{is_streamable_audio_prefix, StreamSink};
use crate::api::SoundCloudClient;
use crate::audio::cache::AudioCache;
use crate::audio::decode::{OpusSource, PanicSafeSource};
use crate::config::{AppConfig, DownloadFormatPreference};
use crate::models::{StreamQuality, Track};

const IO_BUF_CAPACITY: usize = 64 * 1024;
const MAX_FILENAME_STEM_CHARS: usize = 160;
const MAX_COVER_BYTES: usize = 6 * 1024 * 1024;
const MAX_MOOV_IN_MEMORY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MOOF_PATCH_BYTES: u64 = 2 * 1024 * 1024;

static DOWNLOAD_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    Mp3,
    M4a,
    Opus,
    Ogg,
    Aac,
    Flac,
    Wav,
}

impl AudioFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Opus => "opus",
            Self::Ogg => "ogg",
            Self::Aac => "aac",
            Self::Flac => "flac",
            Self::Wav => "wav",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoverImage {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default)]
pub struct TrackDownloadMeta {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub permalink_url: Option<String>,
    pub artwork_url: Option<String>,
    pub duration_ms: u64,
    pub cover: Option<CoverImage>,
}

/// Resolves the target download directory from config or OS defaults (`Music/RustCloud`).
pub fn resolve_download_dir(cfg: &AppConfig) -> PathBuf {
    if let Some(custom) = cfg
        .download_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return PathBuf::from(custom);
    }
    default_download_dir()
}

pub fn default_download_dir() -> PathBuf {
    if let Some(user_dirs) = directories::UserDirs::new() {
        if let Some(audio) = user_dirs.audio_dir() {
            return audio.join("RustCloud");
        }
        if let Some(downloads) = user_dirs.download_dir() {
            return downloads.join("RustCloud");
        }
        return user_dirs.home_dir().join("Music").join("RustCloud");
    }
    PathBuf::from("Downloads")
}

/// Opens a directory in the OS file manager (`explorer.exe`, `open`, or `xdg-open`).
pub fn open_folder_in_file_manager(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("Failed to create folder: {e}"))?;

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open Finder: {e}"))?;
        Ok(())
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open file manager: {e}"))?;
        Ok(())
    }
}

/// Extracts a 4-digit release year from ISO-8601 or SoundCloud timestamp strings.
pub fn extract_year(date_str: Option<&str>) -> Option<String> {
    let raw = date_str?.trim();
    if raw.len() < 4 {
        return None;
    }
    let prefix = &raw[..4];
    if prefix.bytes().all(|b| b.is_ascii_digit()) {
        let yr: u32 = prefix.parse().ok()?;
        if (1900..=2100).contains(&yr) {
            return Some(prefix.to_string());
        }
    }
    None
}

/// Builds a filesystem-safe track filename stem (`Artist - Title`, avoiding duplicate artist prefix).
pub fn sanitize_track_stem(artist: &str, title: &str) -> String {
    let clean_artist = artist.trim();
    let clean_title = title.trim();

    let combined = if clean_artist.is_empty() {
        clean_title.to_string()
    } else if clean_title.is_empty() {
        clean_artist.to_string()
    } else {
        let lower_title = clean_title.to_lowercase();
        let lower_artist = clean_artist.to_lowercase();
        let already_prefixed = lower_title.starts_with(&format!("{lower_artist} - "))
            || lower_title.starts_with(&format!("{lower_artist} – "))
            || lower_title.starts_with(&format!("{lower_artist} — "));
        if already_prefixed {
            clean_title.to_string()
        } else {
            format!("{clean_artist} - {clean_title}")
        }
    };

    let mut sanitized = String::with_capacity(combined.len());
    let mut prev_space = false;
    for ch in combined.chars() {
        let mapped = match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            c => c,
        };
        if mapped.is_whitespace() {
            if !prev_space && !sanitized.is_empty() {
                sanitized.push(' ');
                prev_space = true;
            }
        } else {
            sanitized.push(mapped);
            prev_space = false;
        }
    }

    // Trim trailing spaces and dots (invalid on Windows) and enforce length cap.
    let mut stem: String = sanitized
        .trim_matches(|c: char| c.is_whitespace() || c == '.')
        .chars()
        .take(MAX_FILENAME_STEM_CHARS)
        .collect();
    stem = stem
        .trim_matches(|c: char| c.is_whitespace() || c == '.')
        .to_string();

    if stem.is_empty() {
        return "SoundCloud Track".to_string();
    }

    if is_windows_reserved_name(&stem) {
        stem.push_str("_track");
    }
    stem
}

fn is_windows_reserved_name(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem);
    matches!(
        base.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Detects the audio container/codec format from the leading bytes of a file.
pub fn detect_audio_format_from_bytes(head: &[u8]) -> Option<AudioFormat> {
    if head.len() < 4 {
        return None;
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return Some(AudioFormat::M4a);
    }
    if head.starts_with(b"OggS") {
        let probe = &head[..head.len().min(96)];
        if probe.windows(8).any(|w| w == b"OpusHead") {
            return Some(AudioFormat::Opus);
        }
        return Some(AudioFormat::Ogg);
    }
    if head.starts_with(b"fLaC") {
        return Some(AudioFormat::Flac);
    }
    if head.starts_with(b"RIFF") {
        return Some(AudioFormat::Wav);
    }
    if head.starts_with(b"ID3") {
        // Skip ID3v2 header if contained inside `head` to distinguish MP3 vs ADTS AAC.
        if let Some(payload_off) = id3v2_tag_total_len(head) {
            if let Some(after) = head.get(payload_off..) {
                if after.len() >= 2 && after[0] == 0xff && (after[1] & 0xf6) == 0xf0 {
                    return Some(AudioFormat::Aac);
                }
            }
        }
        return Some(AudioFormat::Mp3);
    }
    if head[0] == 0xff && (head[1] & 0xe0) == 0xe0 {
        let layer = (head[1] >> 1) & 0x03;
        if layer == 0 && (head[1] & 0xf6) == 0xf0 {
            return Some(AudioFormat::Aac);
        }
        return Some(AudioFormat::Mp3);
    }
    None
}

pub fn detect_audio_format_from_file(path: &Path) -> Result<AudioFormat, String> {
    let mut file = File::open(path).map_err(|e| format!("Failed to open audio file: {e}"))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("Failed to stat audio file: {e}"))?
        .len();
    let mut buf = [0u8; 4096];
    let n = file
        .read(&mut buf)
        .map_err(|e| format!("Failed to read audio header: {e}"))?;
    let head = &buf[..n];

    if head.starts_with(b"ID3") {
        // Walk past any stacked ID3v2 headers to accurately distinguish MP3 vs ADTS AAC.
        let mut pos = 0u64;
        while pos + 10 <= file_len {
            if file.seek(SeekFrom::Start(pos)).is_err() {
                break;
            }
            let mut hdr = [0u8; 10];
            if file.read_exact(&mut hdr).is_err() {
                break;
            }
            let Some(skip) = id3v2_tag_total_len(&hdr) else {
                break;
            };
            let next = pos.saturating_add(skip as u64);
            if next >= file_len {
                break;
            }
            pos = next;
        }
        if pos > 0 && file.seek(SeekFrom::Start(pos)).is_ok() {
            let mut frame_hdr = [0u8; 4];
            if file.read(&mut frame_hdr).unwrap_or(0) >= 2
                && frame_hdr[0] == 0xff
                && (frame_hdr[1] & 0xf6) == 0xf0
            {
                return Ok(AudioFormat::Aac);
            }
        }
        return Ok(AudioFormat::Mp3);
    }

    detect_audio_format_from_bytes(head)
        .ok_or_else(|| "Unsupported or unrecognized audio stream format".to_string())
}

/// Promotes SoundCloud artwork URLs to `-t500x500` for crisp embedded album art.
pub fn high_res_artwork_url(raw: &str) -> String {
    let trimmed = raw.trim();
    for pat in [
        "-t200x200.",
        "-large.",
        "-t300x300.",
        "-badge.",
        "-small.",
        "-tiny.",
    ] {
        if let Some(pos) = trimmed.find(pat) {
            let mut out = String::with_capacity(trimmed.len() + 8);
            out.push_str(&trimmed[..pos]);
            out.push_str("-t500x500.");
            out.push_str(&trimmed[pos + pat.len()..]);
            return out;
        }
    }
    trimmed.to_string()
}

/// Normalizes cover art bytes into JPEG or PNG with exact dimensions (re-encoding WebP if needed).
pub fn normalize_cover_image(raw: Vec<u8>) -> Option<CoverImage> {
    if raw.len() < 16 || raw.len() > MAX_COVER_BYTES {
        return None;
    }

    // Fast path: already JPEG or PNG — keep untouched (zero quality loss) and read header dims.
    if raw.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let (width, height) = image::ImageReader::with_format(Cursor::new(&raw), ImageFormat::Jpeg)
            .into_dimensions()
            .unwrap_or((500, 500));
        return Some(CoverImage {
            bytes: raw,
            mime: "image/jpeg",
            width,
            height,
        });
    }
    if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let (width, height) = image::ImageReader::with_format(Cursor::new(&raw), ImageFormat::Png)
            .into_dimensions()
            .unwrap_or((500, 500));
        return Some(CoverImage {
            bytes: raw,
            mime: "image/png",
            width,
            height,
        });
    }

    // Fallback (e.g. WebP): decode and encode to standard JPEG so ID3v2 / MP4 / Opus players all display it.
    let decoded = image::load_from_memory(&raw).ok()?;
    let width = decoded.width();
    let height = decoded.height();
    let mut encoded = Vec::with_capacity(64 * 1024);
    decoded
        .to_rgb8()
        .write_to(&mut Cursor::new(&mut encoded), ImageFormat::Jpeg)
        .ok()?;
    Some(CoverImage {
        bytes: encoded,
        mime: "image/jpeg",
        width,
        height,
    })
}

async fn fetch_cover_image(http: &reqwest::Client, raw_url: &str) -> Option<CoverImage> {
    let hi_url = high_res_artwork_url(raw_url);
    let mut candidates = Vec::with_capacity(2);
    candidates.push(hi_url.clone());
    let trimmed = raw_url.trim();
    if trimmed != hi_url && !trimmed.is_empty() {
        candidates.push(trimmed.to_string());
    }

    for url in candidates {
        let Ok(resp) = http.get(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        if resp
            .content_length()
            .is_some_and(|len| len > MAX_COVER_BYTES as u64)
        {
            continue;
        }
        let Ok(bytes) = resp.bytes().await else {
            continue;
        };
        if bytes.len() > MAX_COVER_BYTES {
            continue;
        }
        let raw = bytes.to_vec();
        if let Ok(Some(cover)) =
            tokio::task::spawn_blocking(move || normalize_cover_image(raw)).await
        {
            return Some(cover);
        }
    }
    None
}

/// Streaming sink writing raw audio directly to a temporary `.part` file on disk.
struct FileStreamSink {
    path: PathBuf,
    writer: Mutex<Option<BufWriter<File>>>,
    written: AtomicU64,
    sniff: Mutex<Vec<u8>>,
}

impl FileStreamSink {
    fn create(path: PathBuf) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create download folder: {e}"))?;
        }
        let file =
            File::create(&path).map_err(|e| format!("Failed to create temporary file: {e}"))?;
        Ok(Self {
            path,
            writer: Mutex::new(Some(BufWriter::with_capacity(IO_BUF_CAPACITY, file))),
            written: AtomicU64::new(0),
            sniff: Mutex::new(Vec::with_capacity(64)),
        })
    }

    fn finish(&self) -> Result<(), String> {
        {
            let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut w) = guard.take() {
                w.flush()
                    .map_err(|e| format!("Failed to flush downloaded file: {e}"))?;
            }
        }
        let size = self.written.load(Ordering::Acquire);
        let sniff = self.sniff.lock().unwrap_or_else(|e| e.into_inner());
        if size < 4096 || !is_streamable_audio_prefix(&sniff) {
            return Err("Downloaded payload is not valid audio".to_string());
        }
        Ok(())
    }
}

impl StreamSink for FileStreamSink {
    fn on_start(&self, _total_bytes: u64) {}

    fn on_reset(&self) {
        let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(file) = File::create(&self.path) {
            *guard = Some(BufWriter::with_capacity(IO_BUF_CAPACITY, file));
        }
        self.written.store(0, Ordering::Release);
        self.sniff.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn on_chunk(&self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        {
            let mut sniff = self.sniff.lock().unwrap_or_else(|e| e.into_inner());
            if sniff.len() < 64 {
                let take = (64 - sniff.len()).min(bytes.len());
                sniff.extend_from_slice(&bytes[..take]);
            }
        }
        {
            let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            let writer = guard
                .as_mut()
                .ok_or_else(|| "Download writer already closed".to_string())?;
            writer
                .write_all(bytes)
                .map_err(|e| format!("Failed to write audio chunk: {e}"))?;
        }
        self.written
            .fetch_add(bytes.len() as u64, Ordering::AcqRel);
        Ok(())
    }
}

/// Checks whether a cached audio file's container can satisfy `pref` (either natively or as
/// a high-quality local decode source for MP3/WAV transcoding).
pub fn format_matches_preference(
    actual: AudioFormat,
    pref: DownloadFormatPreference,
) -> bool {
    match pref {
        DownloadFormatPreference::Auto | DownloadFormatPreference::Wav => true,
        // Native MP3 can be tagged directly; any other decoded container (e.g. cached HQ AAC)
        // can be transcoded locally into high-bitrate MP3 without re-downloading.
        DownloadFormatPreference::Mp3 => true,
        DownloadFormatPreference::M4a => matches!(actual, AudioFormat::M4a | AudioFormat::Aac),
        DownloadFormatPreference::Opus => matches!(actual, AudioFormat::Opus | AudioFormat::Ogg),
    }
}

/// Determines the output container format produced for `source_format` given the user's `pref`.
pub fn resolve_output_format(
    source_format: AudioFormat,
    pref: DownloadFormatPreference,
) -> AudioFormat {
    match pref {
        DownloadFormatPreference::Mp3 => AudioFormat::Mp3,
        DownloadFormatPreference::Wav => AudioFormat::Wav,
        DownloadFormatPreference::Auto
        | DownloadFormatPreference::M4a
        | DownloadFormatPreference::Opus => source_format,
    }
}

/// Aligns the user-selected path's file extension with the actual downloaded audio container
/// so files never end up with a mismatched extension (e.g. MP4 bytes saved as `.mp3`).
pub fn resolve_final_output_path(chosen_path: &Path, actual: AudioFormat) -> PathBuf {
    let target_ext = actual.extension();
    let cur_ext = chosen_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    match cur_ext.as_deref() {
        Some(ext) if ext == target_ext => chosen_path.to_path_buf(),
        // Replace known audio extension if it disagrees with the actual container.
        Some("mp3" | "m4a" | "mp4" | "aac" | "opus" | "ogg" | "flac" | "wav") => {
            chosen_path.with_extension(target_ext)
        }
        // User entered a name without an audio extension (or with dots inside the song title,
        // e.g. `Mr. Brightside`) -> append `.{ext}` instead of truncating after the dot!
        _ => {
            let mut os = chosen_path.as_os_str().to_os_string();
            os.push(".");
            os.push(target_ext);
            PathBuf::from(os)
        }
    }
}

/// Downloads `track` (reusing a valid non-preview audio cache hit when format matches),
/// fetches enriched SoundCloud metadata + 500x500 cover art, embeds tags into the audio
/// container via streaming disk-to-disk I/O, and saves atomically to `target_path`.
pub async fn download_track_with_metadata(
    client: SoundCloudClient,
    cache: AudioCache,
    track: Track,
    prefer_hq: bool,
    format_pref: DownloadFormatPreference,
    target_path: PathBuf,
) -> Result<PathBuf, String> {
    let download_dir = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(default_download_dir);
    let normalized_target = if target_path
        .parent()
        .is_none_or(|p| p.as_os_str().is_empty())
    {
        download_dir.join(&target_path)
    } else {
        target_path
    };

    fs::create_dir_all(&download_dir)
        .map_err(|e| format!("Failed to create download directory: {e}"))?;

    // 1. Enrich metadata from SoundCloud API (non-fatal fallback to `Track` fields).
    let mut meta = TrackDownloadMeta {
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: None,
        genre: None,
        year: extract_year(track.created_at.as_deref()),
        permalink_url: track.share_url(),
        artwork_url: track.artwork_url.clone(),
        duration_ms: track.duration_ms,
        cover: None,
    };

    if let Ok(extra) = client.fetch_track_download_metadata(track.id).await {
        if let Some(t) = extra.title.filter(|s| !s.is_empty()) {
            meta.title = t;
        }
        if let Some(a) = extra.artist.filter(|s| !s.is_empty()) {
            meta.artist = a;
        }
        if extra.album.is_some() {
            meta.album = extra.album;
        }
        if extra.genre.is_some() {
            meta.genre = extra.genre;
        }
        if let Some(y) = extract_year(extra.release_date.as_deref()) {
            meta.year = Some(y);
        }
        if let Some(url) = extra.permalink_url.filter(|s| !s.is_empty()) {
            meta.permalink_url = Some(url);
        }
        if let Some(art) = extra.artwork_url.filter(|s| !s.is_empty()) {
            meta.artwork_url = Some(art);
        }
    }

    // 2. Fetch 500x500 cover art concurrently with audio download (or cache lookup).
    let cover_http = client.http_client();
    let cover_url = meta.artwork_url.clone();
    let cover_task = tokio::spawn(async move {
        match cover_url {
            Some(url) => fetch_cover_image(&cover_http, &url).await,
            None => None,
        }
    });

    // 3. Resolve audio source: reuse non-preview local cache hit when compatible with `format_pref`.
    let track_dur_ms = track.duration_ms;
    let cached_source = {
        let c = cache.clone();
        let tid = track.id;
        tokio::task::spawn_blocking(move || {
            let path = c.resolve_valid_cached(tid)?;
            if c.read_quality(tid) == StreamQuality::Preview {
                return None;
            }
            let fmt = detect_audio_format_from_file(&path).ok()?;
            // Guard against legacy 30s preview MP3 files cached before preview protection.
            if track_dur_ms >= 50_000
                && fmt == AudioFormat::Mp3
                && fs::metadata(&path).is_ok_and(|m| m.len() < 520_000)
            {
                return None;
            }
            if !format_matches_preference(fmt, format_pref) {
                return None;
            }
            Some(path)
        })
        .await
        .ok()
        .flatten()
    };

    let seq = DOWNLOAD_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut temp_part_to_clean: Option<PathBuf> = None;

    let raw_audio_path = if let Some(cached_path) = cached_source {
        cached_path
    } else {
        let part_path = download_dir.join(format!(
            ".rustcloud_dl_{}_{}_{}.part",
            track.id,
            std::process::id(),
            seq
        ));
        temp_part_to_clean = Some(part_path.clone());
        let sink = FileStreamSink::create(part_path.clone())?;
        let duration_hint_secs = track.duration_ms as f64 / 1000.0;
        let stream_res = client
            .download_track_stream(track.id, prefer_hq, format_pref, duration_hint_secs, &sink)
            .await;

        let outcome = match stream_res {
            Ok(o) => o,
            Err(err) => {
                let _ = fs::remove_file(&part_path);
                cover_task.abort();
                return Err(err);
            }
        };

        if outcome.quality == StreamQuality::Preview {
            let _ = fs::remove_file(&part_path);
            cover_task.abort();
            return Err("Full track is unavailable (Go+ / 30s preview only)".to_string());
        }

        if let Some(secs) = outcome.resolved_duration_secs {
            let ms = (secs * 1000.0).round() as u64;
            if ms > meta.duration_ms {
                meta.duration_ms = ms;
            }
        }

        if let Err(err) = sink.finish() {
            let _ = fs::remove_file(&part_path);
            cover_task.abort();
            return Err(err);
        }

        part_path
    };

    meta.cover = cover_task.await.ok().flatten();

    // 4. Detect source format, transcode if requested (MP3/WAV) & embed metadata + cover art
    //    into a temporary output file, then commit atomically to the final path.
    let dir_clone = download_dir.clone();
    let tid = track.id;
    let res = tokio::task::spawn_blocking(move || {
        let source_format = detect_audio_format_from_file(&raw_audio_path)?;
        let out_format = resolve_output_format(source_format, format_pref);
        let tmp_out = dir_clone.join(format!(
            ".rustcloud_out_{}_{}_{}.tmp",
            tid,
            std::process::id(),
            seq
        ));

        let write_result =
            write_output_audio(&raw_audio_path, &tmp_out, source_format, out_format, &meta);
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_out);
            return Err(err);
        }

        let final_path = resolve_final_output_path(&normalized_target, out_format);
        if let Err(err) = fs::rename(&tmp_out, &final_path) {
            let _ = fs::remove_file(&final_path);
            if let Err(retry_err) = fs::rename(&tmp_out, &final_path) {
                let _ = fs::remove_file(&tmp_out);
                return Err(format!(
                    "Failed to finalize downloaded track: {err}; {retry_err}"
                ));
            }
        }
        Ok(final_path)
    })
    .await
    .map_err(|e| format!("Download worker panicked: {e}"))?;

    if let Some(part) = temp_part_to_clean {
        let _ = fs::remove_file(part);
    }

    res
}

/// Writes `input_path` (`source_format`) to `output_path` (`target_format`) with embedded
/// metadata & cover art, transcoding via streaming PCM when `target_format` requires MP3 or WAV.
pub fn write_output_audio(
    input_path: &Path,
    output_path: &Path,
    source_format: AudioFormat,
    target_format: AudioFormat,
    meta: &TrackDownloadMeta,
) -> Result<(), String> {
    if target_format == AudioFormat::Mp3 && source_format != AudioFormat::Mp3 {
        return transcode_to_mp3_with_id3(input_path, output_path, source_format, meta);
    }
    if target_format == AudioFormat::Wav {
        return transcode_to_wav_with_tags(input_path, output_path, source_format, meta);
    }
    write_tagged_audio(input_path, output_path, source_format, meta)
}

/// Writes `input_path` to `output_path` with embedded metadata & cover art for `format`.
pub fn write_tagged_audio(
    input_path: &Path,
    output_path: &Path,
    format: AudioFormat,
    meta: &TrackDownloadMeta,
) -> Result<(), String> {
    match format {
        AudioFormat::Mp3 | AudioFormat::Aac => tag_id3v23_file(input_path, output_path, meta),
        AudioFormat::M4a => tag_mp4_file(input_path, output_path, meta),
        AudioFormat::Opus => tag_ogg_opus_file(input_path, output_path, meta),
        AudioFormat::Ogg | AudioFormat::Flac | AudioFormat::Wav => {
            fs::copy(input_path, output_path)
                .map(|_| ())
                .map_err(|e| format!("Failed to copy audio file: {e}"))
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 0. Streaming PCM Transcoders (MP3 via static LAME, WAV via pure Rust)
// ─────────────────────────────────────────────────────────────────────────────

const TRANSCODE_CHUNK_FRAMES: usize = 4096;

#[inline]
fn f32_sample_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn open_pcm_stream(
    input_path: &Path,
    source_format: AudioFormat,
) -> Result<(Box<dyn Source + Send>, u16, u32), String> {
    let file = File::open(input_path).map_err(|e| format!("Failed to open source audio: {e}"))?;
    let byte_len = file
        .metadata()
        .map_err(|e| format!("Failed to stat source audio: {e}"))?
        .len();
    let reader = BufReader::with_capacity(IO_BUF_CAPACITY, file);

    if source_format == AudioFormat::Opus {
        let src = OpusSource::from_reader(reader)?;
        let safe = PanicSafeSource::try_new(src)?;
        let ch = safe.channels().get();
        let sr = safe.sample_rate().get();
        Ok((Box::new(safe), ch, sr))
    } else {
        let mut builder = Decoder::builder().with_data(reader).with_seekable(true);
        if byte_len > 0 {
            builder = builder.with_byte_len(byte_len);
        }
        let src = builder
            .build()
            .map_err(|e| format!("Failed to decode audio for transcoding: {e}"))?;
        let safe = PanicSafeSource::try_new(src)?;
        let ch = safe.channels().get();
        let sr = safe.sample_rate().get();
        Ok((Box::new(safe), ch, sr))
    }
}

/// Decodes `input_path` (`M4a`, `Opus`, `Aac`, `Ogg`, `Flac`, `Wav`) in small streaming chunks,
/// encodes to CBR 256 kbps MP3 via static `libmp3lame`, and prepends our full UTF-16 ID3v2.3 tag
/// with 500×500 cover art. Peak RAM overhead is ~64 KB.
pub fn transcode_to_mp3_with_id3(
    input_path: &Path,
    output_path: &Path,
    source_format: AudioFormat,
    meta: &TrackDownloadMeta,
) -> Result<(), String> {
    use mp3lame_encoder::{Bitrate, Builder, FlushGap, InterleavedPcm, MonoPcm, Quality, VbrMode};

    let (mut pcm, in_channels, sample_rate) = open_pcm_stream(input_path, source_format)?;
    let out_channels: u8 = if in_channels <= 1 { 1 } else { 2 };

    let mut builder =
        Builder::new().ok_or_else(|| "Failed to allocate MP3 encoder".to_string())?;
    builder
        .set_num_channels(out_channels)
        .map_err(|e| format!("MP3 channels error: {e}"))?;
    builder
        .set_sample_rate(sample_rate)
        .map_err(|e| format!("MP3 sample rate error: {e}"))?;
    builder
        .set_brate(Bitrate::Kbps256)
        .map_err(|e| format!("MP3 bitrate error: {e}"))?;
    builder
        .set_quality(Quality::NearBest)
        .map_err(|e| format!("MP3 quality error: {e}"))?;
    builder
        .set_vbr_mode(VbrMode::Off)
        .map_err(|e| format!("MP3 VBR mode error: {e}"))?;
    builder
        .set_to_write_vbr_tag(false)
        .map_err(|e| format!("MP3 tag config error: {e}"))?;
    let mut encoder = builder
        .build()
        .map_err(|e| format!("Failed to initialize MP3 encoder: {e}"))?;

    let dst =
        File::create(output_path).map_err(|e| format!("Failed to create output MP3: {e}"))?;
    let mut writer = BufWriter::with_capacity(IO_BUF_CAPACITY, dst);

    // Prepend full UTF-16 ID3v2.3 metadata & 500x500 cover art before audio frames.
    let id3 = build_id3v23_tag(meta);
    writer
        .write_all(&id3)
        .map_err(|e| format!("Failed to write ID3v2 tag: {e}"))?;

    let in_ch = usize::from(in_channels.max(1));
    let out_ch = usize::from(out_channels);
    let mut pcm_chunk = Vec::<i16>::with_capacity(TRANSCODE_CHUNK_FRAMES * out_ch);
    let mp3_cap = mp3lame_encoder::max_required_buffer_size(TRANSCODE_CHUNK_FRAMES).max(16 * 1024);
    let mut mp3_buf: Vec<MaybeUninit<u8>> = vec![MaybeUninit::uninit(); mp3_cap];
    let mut total_frames = 0u64;

    loop {
        pcm_chunk.clear();
        for _ in 0..TRANSCODE_CHUNK_FRAMES {
            let Some(s0) = pcm.next() else {
                break;
            };
            if out_ch == 1 {
                pcm_chunk.push(f32_sample_to_i16(s0));
            } else {
                let s1 = pcm.next().unwrap_or(s0);
                pcm_chunk.push(f32_sample_to_i16(s0));
                pcm_chunk.push(f32_sample_to_i16(s1));
                for _ in 2..in_ch {
                    let _ = pcm.next();
                }
            }
        }
        if pcm_chunk.is_empty() {
            break;
        }
        total_frames += (pcm_chunk.len() / out_ch) as u64;

        let encoded = if out_ch == 1 {
            encoder.encode(MonoPcm(&pcm_chunk), &mut mp3_buf)
        } else {
            encoder.encode(InterleavedPcm(&pcm_chunk), &mut mp3_buf)
        }
        .map_err(|e| format!("MP3 encode error: {e}"))?;

        if encoded > 0 {
            // SAFETY: `mp3lame_encoder::Encoder::encode` initializes the first `encoded` bytes.
            let slice = unsafe { std::slice::from_raw_parts(mp3_buf.as_ptr().cast::<u8>(), encoded) };
            writer
                .write_all(slice)
                .map_err(|e| format!("Failed to write MP3 frames: {e}"))?;
        }
    }

    if total_frames == 0 {
        return Err("Source audio decoded zero samples".to_string());
    }

    let flushed = encoder
        .flush::<FlushGap>(&mut mp3_buf)
        .map_err(|e| format!("MP3 flush error: {e}"))?;
    if flushed > 0 {
        // SAFETY: `mp3lame_encoder::Encoder::flush` initializes the first `flushed` bytes.
        let slice = unsafe { std::slice::from_raw_parts(mp3_buf.as_ptr().cast::<u8>(), flushed) };
        writer
            .write_all(slice)
            .map_err(|e| format!("Failed to write trailing MP3 frames: {e}"))?;
    }

    writer
        .flush()
        .map_err(|e| format!("Failed to flush output MP3: {e}"))?;
    Ok(())
}

fn push_riff_info_subchunk(out: &mut Vec<u8>, fourcc: &[u8; 4], text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let bytes = trimmed.as_bytes();
    let len = bytes.len() + 1; // NUL-terminated
    let Ok(len32) = u32::try_from(len) else {
        return;
    };
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&len32.to_le_bytes());
    out.extend_from_slice(bytes);
    out.push(0);
    if len % 2 == 1 {
        out.push(0); // RIFF word alignment
    }
}

/// Decodes `input_path` to streaming 16-bit PCM WAV and appends RIFF `LIST/INFO` metadata
/// plus an embedded `id3 ` chunk (full UTF-16 tags + 500×500 cover art).
pub fn transcode_to_wav_with_tags(
    input_path: &Path,
    output_path: &Path,
    source_format: AudioFormat,
    meta: &TrackDownloadMeta,
) -> Result<(), String> {
    let (mut pcm, in_channels, sample_rate) = open_pcm_stream(input_path, source_format)?;
    let out_channels: u16 = if in_channels <= 1 { 1 } else { 2 };
    let in_ch = usize::from(in_channels.max(1));
    let out_ch = usize::from(out_channels);

    let dst =
        File::create(output_path).map_err(|e| format!("Failed to create output WAV: {e}"))?;
    let mut writer = BufWriter::with_capacity(IO_BUF_CAPACITY, dst);

    let block_align = out_channels * 2;
    let byte_rate = sample_rate.saturating_mul(u32::from(block_align));
    let mut header = [0u8; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    header[22..24].copy_from_slice(&out_channels.to_le_bytes());
    header[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    header[32..34].copy_from_slice(&block_align.to_le_bytes());
    header[34..36].copy_from_slice(&16u16.to_le_bytes()); // 16-bit
    header[36..40].copy_from_slice(b"data");
    writer
        .write_all(&header)
        .map_err(|e| format!("Failed to write WAV header: {e}"))?;

    let mut byte_chunk = Vec::<u8>::with_capacity(TRANSCODE_CHUNK_FRAMES * out_ch * 2);
    let mut data_bytes = 0u64;

    loop {
        byte_chunk.clear();
        for _ in 0..TRANSCODE_CHUNK_FRAMES {
            let Some(s0) = pcm.next() else {
                break;
            };
            if out_ch == 1 {
                byte_chunk.extend_from_slice(&f32_sample_to_i16(s0).to_le_bytes());
            } else {
                let s1 = pcm.next().unwrap_or(s0);
                byte_chunk.extend_from_slice(&f32_sample_to_i16(s0).to_le_bytes());
                byte_chunk.extend_from_slice(&f32_sample_to_i16(s1).to_le_bytes());
                for _ in 2..in_ch {
                    let _ = pcm.next();
                }
            }
        }
        if byte_chunk.is_empty() {
            break;
        }
        data_bytes = data_bytes.saturating_add(byte_chunk.len() as u64);
        writer
            .write_all(&byte_chunk)
            .map_err(|e| format!("Failed to write WAV PCM data: {e}"))?;
    }

    if data_bytes == 0 {
        return Err("Source audio decoded zero samples".to_string());
    }
    if data_bytes % 2 == 1 {
        writer
            .write_all(&[0u8])
            .map_err(|e| format!("Failed to pad WAV data chunk: {e}"))?;
    }

    // Append standard RIFF LIST/INFO metadata.
    let mut info = Vec::with_capacity(256);
    info.extend_from_slice(b"INFO");
    push_riff_info_subchunk(&mut info, b"INAM", &meta.title);
    push_riff_info_subchunk(&mut info, b"IART", &meta.artist);
    if let Some(ref album) = meta.album {
        push_riff_info_subchunk(&mut info, b"IPRD", album);
    }
    if let Some(ref genre) = meta.genre {
        push_riff_info_subchunk(&mut info, b"IGNR", genre);
    }
    if let Some(ref year) = meta.year {
        push_riff_info_subchunk(&mut info, b"ICRD", year);
    }
    if let Some(ref url) = meta.permalink_url {
        push_riff_info_subchunk(&mut info, b"ICMT", url);
    }
    if info.len() > 4 {
        writer
            .write_all(b"LIST")
            .and_then(|_| writer.write_all(&(info.len() as u32).to_le_bytes()))
            .and_then(|_| writer.write_all(&info))
            .map_err(|e| format!("Failed to write WAV INFO chunk: {e}"))?;
    }

    // Append standard `id3 ` RIFF chunk for cover art & full UTF-16 metadata.
    let id3 = build_id3v23_tag(meta);
    if let Ok(id3_len) = u32::try_from(id3.len()) {
        writer
            .write_all(b"id3 ")
            .and_then(|_| writer.write_all(&id3_len.to_le_bytes()))
            .and_then(|_| writer.write_all(&id3))
            .and_then(|_| {
                if id3.len() % 2 == 1 {
                    writer.write_all(&[0u8])
                } else {
                    Ok(())
                }
            })
            .map_err(|e| format!("Failed to write WAV id3 chunk: {e}"))?;
    }

    writer
        .flush()
        .map_err(|e| format!("Failed to flush output WAV: {e}"))?;
    let mut file = writer
        .into_inner()
        .map_err(|e| format!("Failed to unwrap WAV writer: {e}"))?;
    let total_file_len = file
        .metadata()
        .map_err(|e| format!("Failed to stat output WAV: {e}"))?
        .len();
    let riff_size = total_file_len.saturating_sub(8).min(u64::from(u32::MAX)) as u32;
    let data_size = data_bytes.min(u64::from(u32::MAX)) as u32;

    file.seek(SeekFrom::Start(4))
        .and_then(|_| file.write_all(&riff_size.to_le_bytes()))
        .and_then(|_| file.seek(SeekFrom::Start(40)))
        .and_then(|_| file.write_all(&data_size.to_le_bytes()))
        .and_then(|_| file.flush())
        .map_err(|e| format!("Failed to finalize WAV header sizes: {e}"))?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. ID3v2.3 Tagger (MP3 / ADTS AAC) — streaming disk-to-disk
// ─────────────────────────────────────────────────────────────────────────────

fn encode_synchsafe_u32(val: u32) -> [u8; 4] {
    [
        ((val >> 21) & 0x7f) as u8,
        ((val >> 14) & 0x7f) as u8,
        ((val >> 7) & 0x7f) as u8,
        (val & 0x7f) as u8,
    ]
}

fn id3v2_tag_total_len(header: &[u8]) -> Option<usize> {
    if header.len() < 10 || &header[0..3] != b"ID3" {
        return None;
    }
    if header[6..10].iter().any(|&b| b & 0x80 != 0) {
        return None;
    }
    let body_size = ((header[6] as usize) << 21)
        | ((header[7] as usize) << 14)
        | ((header[8] as usize) << 7)
        | (header[9] as usize);
    let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
    Some(10 + body_size + footer)
}

fn push_id3_frame(out: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) {
    let Ok(len) = u32::try_from(payload.len()) else {
        return;
    };
    out.extend_from_slice(id);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&[0x00, 0x00]); // ID3v2.3 frame flags
    out.extend_from_slice(payload);
}

fn push_id3_text_frame(out: &mut Vec<u8>, id: &[u8; 4], text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut payload = Vec::with_capacity(3 + trimmed.len() * 2 + 2);
    payload.push(0x01); // UTF-16 with BOM (universal Windows/Android/iTunes support)
    payload.extend_from_slice(&[0xFF, 0xFE]); // UTF-16LE BOM
    for unit in trimmed.encode_utf16() {
        payload.extend_from_slice(&unit.to_le_bytes());
    }
    payload.extend_from_slice(&[0x00, 0x00]);
    push_id3_frame(out, id, &payload);
}

fn push_id3_comm_frame(out: &mut Vec<u8>, text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut payload = Vec::with_capacity(12 + trimmed.len() * 2);
    payload.push(0x01); // UTF-16 with BOM
    payload.extend_from_slice(b"eng");
    payload.extend_from_slice(&[0xFF, 0xFE, 0x00, 0x00]); // empty description
    payload.extend_from_slice(&[0xFF, 0xFE]); // text BOM
    for unit in trimmed.encode_utf16() {
        payload.extend_from_slice(&unit.to_le_bytes());
    }
    payload.extend_from_slice(&[0x00, 0x00]);
    push_id3_frame(out, b"COMM", &payload);
}

fn push_id3_url_frame(out: &mut Vec<u8>, id: &[u8; 4], url: &str) {
    let trimmed = url.trim();
    if trimmed.is_empty() || !trimmed.is_ascii() {
        return;
    }
    push_id3_frame(out, id, trimmed.as_bytes());
}

fn push_id3_apic_frame(out: &mut Vec<u8>, cover: &CoverImage) {
    let mut payload = Vec::with_capacity(cover.bytes.len() + cover.mime.len() + 8);
    payload.push(0x00); // ISO-8859-1 encoding
    payload.extend_from_slice(cover.mime.as_bytes());
    payload.push(0x00); // MIME NUL
    payload.push(0x03); // Picture type: Front Cover
    payload.push(0x00); // Empty description NUL
    payload.extend_from_slice(&cover.bytes);
    push_id3_frame(out, b"APIC", &payload);
}

pub fn build_id3v23_tag(meta: &TrackDownloadMeta) -> Vec<u8> {
    let mut frames = Vec::with_capacity(
        512 + meta.cover.as_ref().map_or(0, |c| c.bytes.len() + 32),
    );
    push_id3_text_frame(&mut frames, b"TIT2", &meta.title);
    push_id3_text_frame(&mut frames, b"TPE1", &meta.artist);
    push_id3_text_frame(&mut frames, b"TPE2", &meta.artist);
    if let Some(ref album) = meta.album {
        push_id3_text_frame(&mut frames, b"TALB", album);
    }
    if let Some(ref genre) = meta.genre {
        push_id3_text_frame(&mut frames, b"TCON", genre);
    }
    if let Some(ref year) = meta.year {
        push_id3_text_frame(&mut frames, b"TYER", year);
    }
    if let Some(ref url) = meta.permalink_url {
        push_id3_comm_frame(&mut frames, url);
        push_id3_url_frame(&mut frames, b"WOAS", url);
    }
    if let Some(ref cover) = meta.cover {
        push_id3_apic_frame(&mut frames, cover);
    }

    let mut tag = Vec::with_capacity(10 + frames.len());
    tag.extend_from_slice(b"ID3");
    tag.extend_from_slice(&[0x03, 0x00, 0x00]); // ID3v2.3.0, flags = 0
    tag.extend_from_slice(&encode_synchsafe_u32(frames.len() as u32));
    tag.extend_from_slice(&frames);
    tag
}

fn tag_id3v23_file(
    input_path: &Path,
    output_path: &Path,
    meta: &TrackDownloadMeta,
) -> Result<(), String> {
    let mut src =
        File::open(input_path).map_err(|e| format!("Failed to open source audio: {e}"))?;
    let file_len = src
        .metadata()
        .map_err(|e| format!("Failed to stat source audio: {e}"))?
        .len();

    // Skip any pre-existing stacked ID3v2 headers.
    let mut audio_start = 0u64;
    loop {
        if audio_start + 10 > file_len {
            break;
        }
        src.seek(SeekFrom::Start(audio_start))
            .map_err(|e| format!("Seek failed: {e}"))?;
        let mut hdr = [0u8; 10];
        if src.read_exact(&mut hdr).is_err() {
            break;
        }
        let Some(tag_len) = id3v2_tag_total_len(&hdr) else {
            break;
        };
        let next = audio_start.saturating_add(tag_len as u64);
        if next >= file_len {
            break;
        }
        audio_start = next;
    }

    src.seek(SeekFrom::Start(audio_start))
        .map_err(|e| format!("Seek to audio payload failed: {e}"))?;

    let dst =
        File::create(output_path).map_err(|e| format!("Failed to create output file: {e}"))?;
    let mut writer = BufWriter::with_capacity(IO_BUF_CAPACITY, dst);
    let tag = build_id3v23_tag(meta);
    writer
        .write_all(&tag)
        .map_err(|e| format!("Failed to write ID3v2 tag: {e}"))?;

    let mut reader = BufReader::with_capacity(IO_BUF_CAPACITY, src);
    io::copy(&mut reader, &mut writer)
        .map_err(|e| format!("Failed to copy MP3 payload: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("Failed to flush output MP3: {e}"))?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// 2. MP4 / M4A / HLS fMP4 Tagger (`moov -> udta -> meta -> hdlr + ilst`)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
struct Mp4BoxHeader {
    offset: u64,
    size: u64,
    header_len: u64,
    box_type: [u8; 4],
}

fn read_mp4_box_header(file: &mut File, offset: u64, end: u64) -> Result<Option<Mp4BoxHeader>, String> {
    if offset + 8 > end {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("MP4 seek error: {e}"))?;
    let mut hdr = [0u8; 8];
    file.read_exact(&mut hdr)
        .map_err(|e| format!("MP4 header read error: {e}"))?;
    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let box_type = [hdr[4], hdr[5], hdr[6], hdr[7]];
    let (size, header_len) = if size32 == 1 {
        if offset + 16 > end {
            return Err("Truncated 64-bit MP4 box header".to_string());
        }
        let mut ext = [0u8; 8];
        file.read_exact(&mut ext)
            .map_err(|e| format!("MP4 extended size read error: {e}"))?;
        (u64::from_be_bytes(ext), 16u64)
    } else if size32 == 0 {
        (end - offset, 8u64)
    } else {
        (u64::from(size32), 8u64)
    };
    if size < header_len || offset.saturating_add(size) > end {
        return Err("Corrupt MP4 box size".to_string());
    }
    Ok(Some(Mp4BoxHeader {
        offset,
        size,
        header_len,
        box_type,
    }))
}

fn make_mp4_box(box_type: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = 8u32
        .checked_add(u32::try_from(payload.len()).unwrap_or(u32::MAX))
        .unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(box_type);
    out.extend_from_slice(payload);
    out
}

fn make_ilst_data_atom(atom_type: &[u8; 4], data_type: u32, value: &[u8]) -> Vec<u8> {
    let mut data_payload = Vec::with_capacity(8 + value.len());
    data_payload.extend_from_slice(&data_type.to_be_bytes());
    data_payload.extend_from_slice(&0u32.to_be_bytes()); // locale = 0
    data_payload.extend_from_slice(value);
    let data_box = make_mp4_box(b"data", &data_payload);
    make_mp4_box(atom_type, &data_box)
}

fn make_ilst_utf8_atom(atom_type: &[u8; 4], text: &str) -> Option<Vec<u8>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(make_ilst_data_atom(atom_type, 1, trimmed.as_bytes()))
}

pub fn build_mp4_udta_box(meta: &TrackDownloadMeta) -> Vec<u8> {
    let mut ilst_payload = Vec::with_capacity(
        512 + meta.cover.as_ref().map_or(0, |c| c.bytes.len() + 32),
    );
    if let Some(a) = make_ilst_utf8_atom(&[0xA9, b'n', b'a', b'm'], &meta.title) {
        ilst_payload.extend_from_slice(&a);
    }
    if let Some(a) = make_ilst_utf8_atom(&[0xA9, b'A', b'R', b'T'], &meta.artist) {
        ilst_payload.extend_from_slice(&a);
    }
    if let Some(a) = make_ilst_utf8_atom(b"aART", &meta.artist) {
        ilst_payload.extend_from_slice(&a);
    }
    if let Some(ref album) = meta.album {
        if let Some(a) = make_ilst_utf8_atom(&[0xA9, b'a', b'l', b'b'], album) {
            ilst_payload.extend_from_slice(&a);
        }
    }
    if let Some(ref genre) = meta.genre {
        if let Some(a) = make_ilst_utf8_atom(&[0xA9, b'g', b'e', b'n'], genre) {
            ilst_payload.extend_from_slice(&a);
        }
    }
    if let Some(ref year) = meta.year {
        if let Some(a) = make_ilst_utf8_atom(&[0xA9, b'd', b'a', b'y'], year) {
            ilst_payload.extend_from_slice(&a);
        }
    }
    if let Some(ref url) = meta.permalink_url {
        if let Some(a) = make_ilst_utf8_atom(&[0xA9, b'c', b'm', b't'], url) {
            ilst_payload.extend_from_slice(&a);
        }
    }
    if let Some(ref cover) = meta.cover {
        let data_type = if cover.mime == "image/png" { 14 } else { 13 };
        let covr = make_ilst_data_atom(b"covr", data_type, &cover.bytes);
        ilst_payload.extend_from_slice(&covr);
    }

    let ilst_box = make_mp4_box(b"ilst", &ilst_payload);

    // Spec-compliant iTunes metadata handler (`mdir` / `appl`).
    let mut hdlr_payload = Vec::with_capacity(25);
    hdlr_payload.extend_from_slice(&[0u8; 4]); // version + flags
    hdlr_payload.extend_from_slice(&[0u8; 4]); // pre_defined
    hdlr_payload.extend_from_slice(b"mdir");
    hdlr_payload.extend_from_slice(b"appl");
    hdlr_payload.extend_from_slice(&[0u8; 8]); // reserved
    hdlr_payload.push(0x00); // empty name
    let hdlr_box = make_mp4_box(b"hdlr", &hdlr_payload);

    let mut meta_payload = Vec::with_capacity(4 + hdlr_box.len() + ilst_box.len());
    meta_payload.extend_from_slice(&[0u8; 4]); // FullBox version + flags
    meta_payload.extend_from_slice(&hdlr_box);
    meta_payload.extend_from_slice(&ilst_box);
    let meta_box = make_mp4_box(b"meta", &meta_payload);

    make_mp4_box(b"udta", &meta_box)
}

fn parse_slice_box_header(buf: &[u8], pos: usize) -> Option<(usize, usize, [u8; 4])> {
    if pos + 8 > buf.len() {
        return None;
    }
    let size32 = u32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]);
    let box_type = [buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]];
    let (size, hdr_len) = if size32 == 1 {
        if pos + 16 > buf.len() {
            return None;
        }
        let s64 = u64::from_be_bytes(buf[pos + 8..pos + 16].try_into().ok()?);
        (usize::try_from(s64).ok()?, 16)
    } else if size32 == 0 {
        (buf.len() - pos, 8)
    } else {
        (size32 as usize, 8)
    };
    if size < hdr_len || pos.checked_add(size)? > buf.len() {
        return None;
    }
    Some((size, hdr_len, box_type))
}

/// Adjusts `stco` / `co64` chunk offsets inside a `moov` payload when `moov` resized before `mdat`.
fn patch_moov_chunk_offsets(buf: &mut [u8], old_moov_end: u64, delta: i64) {
    if delta == 0 {
        return;
    }
    let mut pos = 0usize;
    while let Some((size, hdr_len, btype)) = parse_slice_box_header(buf, pos) {
        let body = &mut buf[pos + hdr_len..pos + size];
        match &btype {
            b"trak" | b"mdia" | b"minf" | b"stbl" => {
                patch_moov_chunk_offsets(body, old_moov_end, delta);
            }
            b"stco" if body.len() >= 8 => {
                let count = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
                let max_entries = (body.len() - 8) / 4;
                for i in 0..count.min(max_entries) {
                    let off = 8 + i * 4;
                    let val = u32::from_be_bytes([
                        body[off],
                        body[off + 1],
                        body[off + 2],
                        body[off + 3],
                    ]);
                    if u64::from(val) >= old_moov_end {
                        if let Ok(shifted) = u32::try_from(i64::from(val) + delta) {
                            body[off..off + 4].copy_from_slice(&shifted.to_be_bytes());
                        }
                    }
                }
            }
            b"co64" if body.len() >= 8 => {
                let count = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
                let max_entries = (body.len() - 8) / 8;
                for i in 0..count.min(max_entries) {
                    let off = 8 + i * 8;
                    let val = u64::from_be_bytes(body[off..off + 8].try_into().unwrap());
                    if val >= old_moov_end {
                        let shifted = (val as i128 + i128::from(delta)).max(0) as u64;
                        body[off..off + 8].copy_from_slice(&shifted.to_be_bytes());
                    }
                }
            }
            _ => {}
        }
        pos += size;
    }
}

/// Adjusts `tfhd.base_data_offset` inside a `moof` box if `base-data-offset-present` (bit 0) is set.
fn patch_moof_base_offsets(moof_bytes: &mut [u8], old_moov_end: u64, delta: i64) {
    if delta == 0 {
        return;
    }
    let Some((size, hdr_len, btype)) = parse_slice_box_header(moof_bytes, 0) else {
        return;
    };
    if &btype != b"moof" {
        return;
    }
    let body = &mut moof_bytes[hdr_len..size];
    let mut pos = 0usize;
    while let Some((c_size, c_hdr, c_type)) = parse_slice_box_header(body, pos) {
        if &c_type == b"traf" {
            let traf = &mut body[pos + c_hdr..pos + c_size];
            let mut tpos = 0usize;
            while let Some((t_size, t_hdr, t_type)) = parse_slice_box_header(traf, tpos) {
                if &t_type == b"tfhd" {
                    let tfhd = &mut traf[tpos + t_hdr..tpos + t_size];
                    if tfhd.len() >= 16 {
                        let flags = ((tfhd[1] as u32) << 16)
                            | ((tfhd[2] as u32) << 8)
                            | (tfhd[3] as u32);
                        if flags & 0x0000_01 != 0 {
                            let val = u64::from_be_bytes(tfhd[8..16].try_into().unwrap());
                            if val >= old_moov_end {
                                let shifted = (val as i128 + i128::from(delta)).max(0) as u64;
                                tfhd[8..16].copy_from_slice(&shifted.to_be_bytes());
                            }
                        }
                    }
                }
                tpos += t_size;
            }
        }
        pos += c_size;
    }
}

fn copy_exact_range(
    src: &mut File,
    dst: &mut BufWriter<File>,
    offset: u64,
    len: u64,
) -> Result<(), String> {
    src.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("Seek failed while copying MP4: {e}"))?;
    let mut limited = src.take(len);
    let copied = io::copy(&mut limited, dst)
        .map_err(|e| format!("Copy failed while writing MP4: {e}"))?;
    if copied != len {
        return Err(format!("Short copy while writing MP4 ({copied}/{len})"));
    }
    Ok(())
}

/// Repairs zero duration fields inside SoundCloud HLS fMP4 `moov` boxes (`mvhd`, `trak -> tkhd`,
/// and `mvex -> mehd`) so Windows Explorer and media players display the true track length
/// instead of `00:00`.
fn repair_fmp4_moov_durations(moov_payload: &mut Vec<u8>, duration_ms: u64) {
    if duration_ms == 0 {
        return;
    }

    // 1. Read `mvhd.timescale` and patch `mvhd.duration` if currently 0.
    let mut movie_duration = 0u64;
    let mut pos = 0usize;
    while let Some((size, hdr_len, btype)) = parse_slice_box_header(moov_payload, pos) {
        if &btype == b"mvhd" {
            let body = &mut moov_payload[pos + hdr_len..pos + size];
            if !body.is_empty() {
                let ver = body[0];
                if ver == 0 && body.len() >= 20 {
                    let movie_timescale =
                        u32::from_be_bytes([body[12], body[13], body[14], body[15]]);
                    let cur_dur = u32::from_be_bytes([body[16], body[17], body[18], body[19]]);
                    if movie_timescale > 0 {
                        let computed = ((u128::from(duration_ms) * u128::from(movie_timescale))
                            / 1000)
                            .min(u128::from(u32::MAX)) as u32;
                        movie_duration = u64::from(if cur_dur > 0 { cur_dur } else { computed });
                        if cur_dur == 0 && computed > 0 {
                            body[16..20].copy_from_slice(&computed.to_be_bytes());
                        }
                    }
                } else if ver == 1 && body.len() >= 32 {
                    let movie_timescale =
                        u32::from_be_bytes([body[20], body[21], body[22], body[23]]);
                    let cur_dur = u64::from_be_bytes(body[24..32].try_into().unwrap());
                    if movie_timescale > 0 {
                        let computed =
                            ((u128::from(duration_ms) * u128::from(movie_timescale)) / 1000) as u64;
                        movie_duration = if cur_dur > 0 { cur_dur } else { computed };
                        if cur_dur == 0 && computed > 0 {
                            body[24..32].copy_from_slice(&computed.to_be_bytes());
                        }
                    }
                }
            }
            break;
        }
        pos += size;
    }

    if movie_duration == 0 {
        return;
    }

    // 2. Patch zero `tkhd.duration` inside any `trak`, and patch or insert `mehd` inside `mvex`.
    let mut rebuilt = Vec::with_capacity(moov_payload.len() + 24);
    let mut changed_layout = false;
    let mut pos = 0usize;
    while let Some((size, hdr_len, btype)) = parse_slice_box_header(moov_payload, pos) {
        if &btype == b"trak" {
            let mut trak_body = moov_payload[pos + hdr_len..pos + size].to_vec();
            let mut tpos = 0usize;
            while let Some((tsize, thdr, ttype)) = parse_slice_box_header(&trak_body, tpos) {
                if &ttype == b"tkhd" {
                    let tkhd = &mut trak_body[tpos + thdr..tpos + tsize];
                    if !tkhd.is_empty() {
                        let ver = tkhd[0];
                        if ver == 0 && tkhd.len() >= 24 {
                            let cur = u32::from_be_bytes([tkhd[20], tkhd[21], tkhd[22], tkhd[23]]);
                            if cur == 0 {
                                let d32 = movie_duration.min(u64::from(u32::MAX)) as u32;
                                tkhd[20..24].copy_from_slice(&d32.to_be_bytes());
                            }
                        } else if ver == 1 && tkhd.len() >= 36 {
                            let cur = u64::from_be_bytes(tkhd[28..36].try_into().unwrap());
                            if cur == 0 {
                                tkhd[28..36].copy_from_slice(&movie_duration.to_be_bytes());
                            }
                        }
                    }
                }
                tpos += tsize;
            }
            rebuilt.extend_from_slice(&make_mp4_box(b"trak", &trak_body));
        } else if &btype == b"mvex" {
            let mvex_body = &moov_payload[pos + hdr_len..pos + size];
            let mut new_mvex = Vec::with_capacity(mvex_body.len() + 16);
            let mut saw_mehd = false;
            let mut mpos = 0usize;
            while let Some((msize, mhdr, mtype)) = parse_slice_box_header(mvex_body, mpos) {
                if &mtype == b"mehd" {
                    saw_mehd = true;
                    let mut mehd_body = mvex_body[mpos + mhdr..mpos + msize].to_vec();
                    if !mehd_body.is_empty() {
                        if mehd_body[0] == 0 && mehd_body.len() >= 8 {
                            let cur = u32::from_be_bytes([
                                mehd_body[4],
                                mehd_body[5],
                                mehd_body[6],
                                mehd_body[7],
                            ]);
                            if cur == 0 {
                                let d32 = movie_duration.min(u64::from(u32::MAX)) as u32;
                                mehd_body[4..8].copy_from_slice(&d32.to_be_bytes());
                            }
                        } else if mehd_body[0] == 1 && mehd_body.len() >= 12 {
                            let cur = u64::from_be_bytes(mehd_body[4..12].try_into().unwrap());
                            if cur == 0 {
                                mehd_body[4..12].copy_from_slice(&movie_duration.to_be_bytes());
                            }
                        }
                    }
                    new_mvex.extend_from_slice(&make_mp4_box(b"mehd", &mehd_body));
                } else {
                    new_mvex.extend_from_slice(&mvex_body[mpos..mpos + msize]);
                }
                mpos += msize;
            }
            if !saw_mehd {
                let d32 = movie_duration.min(u64::from(u32::MAX)) as u32;
                let mut mehd_payload = [0u8; 8];
                mehd_payload[4..8].copy_from_slice(&d32.to_be_bytes());
                let mehd_box = make_mp4_box(b"mehd", &mehd_payload);
                let mut with_mehd = Vec::with_capacity(mehd_box.len() + new_mvex.len());
                with_mehd.extend_from_slice(&mehd_box);
                with_mehd.extend_from_slice(&new_mvex);
                new_mvex = with_mehd;
                changed_layout = true;
            }
            rebuilt.extend_from_slice(&make_mp4_box(b"mvex", &new_mvex));
        } else {
            rebuilt.extend_from_slice(&moov_payload[pos..pos + size]);
        }
        pos += size;
    }

    if changed_layout || rebuilt.len() == moov_payload.len() {
        *moov_payload = rebuilt;
    }
}

fn tag_mp4_file(
    input_path: &Path,
    output_path: &Path,
    meta: &TrackDownloadMeta,
) -> Result<(), String> {
    let mut src =
        File::open(input_path).map_err(|e| format!("Failed to open source M4A: {e}"))?;
    let file_len = src
        .metadata()
        .map_err(|e| format!("Failed to stat source M4A: {e}"))?
        .len();

    let mut top_boxes = Vec::new();
    let mut offset = 0u64;
    while let Some(b) = read_mp4_box_header(&mut src, offset, file_len)? {
        offset = b.offset + b.size;
        top_boxes.push(b);
        if offset >= file_len {
            break;
        }
    }

    let Some(moov_idx) = top_boxes.iter().position(|b| &b.box_type == b"moov") else {
        // Fallback: copy untouched if no `moov` atom exists.
        fs::copy(input_path, output_path)
            .map_err(|e| format!("Failed to copy M4A without moov: {e}"))?;
        return Ok(());
    };

    let moov_box = top_boxes[moov_idx];
    if moov_box.size > MAX_MOOV_IN_MEMORY_BYTES {
        fs::copy(input_path, output_path)
            .map_err(|e| format!("Failed to copy oversized moov M4A: {e}"))?;
        return Ok(());
    }

    // Read only `moov` body into RAM (typically 2-50 KB).
    let moov_payload_len = (moov_box.size - moov_box.header_len) as usize;
    let mut moov_payload = vec![0u8; moov_payload_len];
    src.seek(SeekFrom::Start(moov_box.offset + moov_box.header_len))
        .map_err(|e| format!("Seek to moov failed: {e}"))?;
    src.read_exact(&mut moov_payload)
        .map_err(|e| format!("Read moov failed: {e}"))?;

    // Rebuild `moov` children replacing any existing `udta`, and repair HLS fMP4 0-duration headers.
    let udta_box = build_mp4_udta_box(meta);
    let mut new_moov_payload = Vec::with_capacity(moov_payload.len() + udta_box.len() + 16);
    let mut pos = 0usize;
    while let Some((c_size, _c_hdr, c_type)) = parse_slice_box_header(&moov_payload, pos) {
        if &c_type != b"udta" {
            new_moov_payload.extend_from_slice(&moov_payload[pos..pos + c_size]);
        }
        pos += c_size;
    }
    repair_fmp4_moov_durations(&mut new_moov_payload, meta.duration_ms);
    new_moov_payload.extend_from_slice(&udta_box);

    let new_moov_total_len = 8u64 + new_moov_payload.len() as u64;
    let old_moov_end = moov_box.offset + moov_box.size;
    let delta = new_moov_total_len as i64 - moov_box.size as i64;
    patch_moov_chunk_offsets(&mut new_moov_payload, old_moov_end, delta);
    let new_moov_box = make_mp4_box(b"moov", &new_moov_payload);

    let dst =
        File::create(output_path).map_err(|e| format!("Failed to create output M4A: {e}"))?;
    let mut writer = BufWriter::with_capacity(IO_BUF_CAPACITY, dst);

    for (idx, b) in top_boxes.iter().enumerate() {
        if idx == moov_idx {
            writer
                .write_all(&new_moov_box)
                .map_err(|e| format!("Failed to write tagged moov: {e}"))?;
        } else if idx > moov_idx
            && &b.box_type == b"moof"
            && delta != 0
            && b.size <= MAX_MOOF_PATCH_BYTES
        {
            let mut moof_buf = vec![0u8; b.size as usize];
            src.seek(SeekFrom::Start(b.offset))
                .map_err(|e| format!("Seek to moof failed: {e}"))?;
            src.read_exact(&mut moof_buf)
                .map_err(|e| format!("Read moof failed: {e}"))?;
            patch_moof_base_offsets(&mut moof_buf, old_moov_end, delta);
            writer
                .write_all(&moof_buf)
                .map_err(|e| format!("Write moof failed: {e}"))?;
        } else {
            copy_exact_range(&mut src, &mut writer, b.offset, b.size)?;
        }
    }

    // Preserve any trailing bytes after the last parsed box (rare, defensive).
    if let Some(last) = top_boxes.last() {
        let end_parsed = last.offset + last.size;
        if end_parsed < file_len {
            copy_exact_range(&mut src, &mut writer, end_parsed, file_len - end_parsed)?;
        }
    }

    writer
        .flush()
        .map_err(|e| format!("Failed to flush output M4A: {e}"))?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// 3. Ogg Opus Tagger (`OpusTags` + Vorbis `METADATA_BLOCK_PICTURE`) — streaming
// ─────────────────────────────────────────────────────────────────────────────

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn build_flac_picture_block(cover: &CoverImage) -> Vec<u8> {
    let mut block = Vec::with_capacity(32 + cover.mime.len() + cover.bytes.len());
    block.extend_from_slice(&3u32.to_be_bytes()); // Picture type 3: Front cover
    block.extend_from_slice(&(cover.mime.len() as u32).to_be_bytes());
    block.extend_from_slice(cover.mime.as_bytes());
    block.extend_from_slice(&0u32.to_be_bytes()); // description length = 0
    block.extend_from_slice(&cover.width.to_be_bytes());
    block.extend_from_slice(&cover.height.to_be_bytes());
    block.extend_from_slice(&24u32.to_be_bytes()); // 24-bit color depth
    block.extend_from_slice(&0u32.to_be_bytes()); // non-indexed
    block.extend_from_slice(&(cover.bytes.len() as u32).to_be_bytes());
    block.extend_from_slice(&cover.bytes);
    block
}

fn extract_existing_opus_vendor(pkt: &[u8]) -> Option<String> {
    if pkt.len() < 12 || &pkt[..8] != b"OpusTags" {
        return None;
    }
    let vlen = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]) as usize;
    let vendor_bytes = pkt.get(12..12 + vlen)?;
    std::str::from_utf8(vendor_bytes).ok().map(str::to_string)
}

pub fn build_opus_tags_packet(vendor: &str, meta: &TrackDownloadMeta) -> Vec<u8> {
    let mut comments: Vec<String> = Vec::with_capacity(8);
    if !meta.title.trim().is_empty() {
        comments.push(format!("TITLE={}", meta.title.trim()));
    }
    if !meta.artist.trim().is_empty() {
        comments.push(format!("ARTIST={}", meta.artist.trim()));
        comments.push(format!("ALBUMARTIST={}", meta.artist.trim()));
    }
    if let Some(ref album) = meta.album {
        if !album.trim().is_empty() {
            comments.push(format!("ALBUM={}", album.trim()));
        }
    }
    if let Some(ref genre) = meta.genre {
        if !genre.trim().is_empty() {
            comments.push(format!("GENRE={}", genre.trim()));
        }
    }
    if let Some(ref year) = meta.year {
        if !year.trim().is_empty() {
            comments.push(format!("DATE={}", year.trim()));
        }
    }
    if let Some(ref url) = meta.permalink_url {
        if !url.trim().is_empty() {
            comments.push(format!("COMMENT={}", url.trim()));
        }
    }
    if let Some(ref cover) = meta.cover {
        let pic_block = build_flac_picture_block(cover);
        comments.push(format!("METADATA_BLOCK_PICTURE={}", encode_base64(&pic_block)));
    }

    let vendor_bytes = vendor.as_bytes();
    let total_comments_bytes: usize = comments.iter().map(|c| 4 + c.len()).sum();
    let mut pkt = Vec::with_capacity(16 + vendor_bytes.len() + total_comments_bytes);
    pkt.extend_from_slice(b"OpusTags");
    pkt.extend_from_slice(&(vendor_bytes.len() as u32).to_le_bytes());
    pkt.extend_from_slice(vendor_bytes);
    pkt.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for c in comments {
        pkt.extend_from_slice(&(c.len() as u32).to_le_bytes());
        pkt.extend_from_slice(c.as_bytes());
    }
    pkt
}

fn tag_ogg_opus_file(
    input_path: &Path,
    output_path: &Path,
    meta: &TrackDownloadMeta,
) -> Result<(), String> {
    let src = File::open(input_path).map_err(|e| format!("Failed to open source Opus: {e}"))?;
    let mut reader = PacketReader::new(BufReader::with_capacity(IO_BUF_CAPACITY, src));

    let head_pkt = reader
        .read_packet()
        .map_err(|e| format!("Failed to read OpusHead: {e}"))?
        .ok_or_else(|| "Empty Ogg Opus stream".to_string())?;
    if head_pkt.data.len() < 19 || &head_pkt.data[..8] != b"OpusHead" {
        return Err("Invalid OpusHead packet".to_string());
    }

    let serial = head_pkt.stream_serial();
    let existing_tags = reader
        .read_packet()
        .map_err(|e| format!("Failed to read OpusTags: {e}"))?;
    let vendor = existing_tags
        .as_ref()
        .and_then(|p| extract_existing_opus_vendor(&p.data))
        .unwrap_or_else(|| "RustCloud".to_string());

    let dst =
        File::create(output_path).map_err(|e| format!("Failed to create output Opus: {e}"))?;
    let mut writer = PacketWriter::new(BufWriter::with_capacity(IO_BUF_CAPACITY, dst));

    writer
        .write_packet(head_pkt.data, serial, PacketWriteEndInfo::EndPage, 0)
        .map_err(|e| format!("Failed to write OpusHead: {e}"))?;

    let tags_pkt = build_opus_tags_packet(&vendor, meta);
    writer
        .write_packet(tags_pkt, serial, PacketWriteEndInfo::EndPage, 0)
        .map_err(|e| format!("Failed to write OpusTags: {e}"))?;

    while let Some(pkt) = reader
        .read_packet()
        .map_err(|e| format!("Failed to read Opus audio packet: {e}"))?
    {
        let end_info = if pkt.last_in_stream() {
            PacketWriteEndInfo::EndStream
        } else if pkt.last_in_page() {
            PacketWriteEndInfo::EndPage
        } else {
            PacketWriteEndInfo::NormalPacket
        };
        let gp = pkt.absgp_page();
        let pkt_serial = pkt.stream_serial();
        writer
            .write_packet(pkt.data, pkt_serial, end_info, gp)
            .map_err(|e| format!("Failed to write Opus audio packet: {e}"))?;
    }

    let mut inner = writer.into_inner();
    inner
        .flush()
        .map_err(|e| format!("Failed to flush output Opus: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::decode::OpusSource;

    fn sample_meta(with_cover: bool) -> TrackDownloadMeta {
        TrackDownloadMeta {
            title: "Midnight Echo (Кириллица)".to_string(),
            artist: "Klangwerk".to_string(),
            album: Some("Studio Sessions".to_string()),
            genre: Some("Electronic".to_string()),
            year: Some("2025".to_string()),
            permalink_url: Some("https://soundcloud.com/klangwerk/midnight-echo".to_string()),
            artwork_url: None,
            duration_ms: 216_144,
            cover: with_cover.then(|| CoverImage {
                bytes: vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'],
                mime: "image/jpeg",
                width: 500,
                height: 500,
            }),
        }
    }

    #[test]
    fn sanitize_track_stem_cleans_forbidden_chars_and_avoids_artist_duplication() {
        assert_eq!(
            sanitize_track_stem("Artist", "Song: Live / Mix?"),
            "Artist - Song Live Mix"
        );
        assert_eq!(
            sanitize_track_stem("Klangwerk", "Klangwerk - Midnight Echo"),
            "Klangwerk - Midnight Echo"
        );
        assert_eq!(sanitize_track_stem("", "CON"), "CON_track");
        assert_eq!(sanitize_track_stem("A", "Track...   "), "A - Track");
    }

    #[test]
    fn resolve_final_output_path_preserves_dots_in_title_and_fixes_mismatched_ext() {
        assert_eq!(
            resolve_final_output_path(Path::new("C:/Music/Mr. Brightside"), AudioFormat::Mp3),
            PathBuf::from("C:/Music/Mr. Brightside.mp3")
        );
        assert_eq!(
            resolve_final_output_path(Path::new("C:/Music/song.mp3"), AudioFormat::M4a),
            PathBuf::from("C:/Music/song.m4a")
        );
        assert_eq!(
            resolve_final_output_path(Path::new("C:/Music/song.opus"), AudioFormat::Opus),
            PathBuf::from("C:/Music/song.opus")
        );
        assert!(format_matches_preference(AudioFormat::Mp3, DownloadFormatPreference::Mp3));
        assert!(format_matches_preference(AudioFormat::M4a, DownloadFormatPreference::Mp3));
        assert!(!format_matches_preference(AudioFormat::Mp3, DownloadFormatPreference::M4a));
        assert!(format_matches_preference(AudioFormat::Opus, DownloadFormatPreference::Auto));
        assert_eq!(
            resolve_output_format(AudioFormat::M4a, DownloadFormatPreference::Mp3),
            AudioFormat::Mp3
        );
        assert_eq!(
            resolve_output_format(AudioFormat::M4a, DownloadFormatPreference::Wav),
            AudioFormat::Wav
        );
        assert_eq!(
            resolve_output_format(AudioFormat::M4a, DownloadFormatPreference::Auto),
            AudioFormat::M4a
        );
    }

    #[test]
    fn detect_audio_format_distinguishes_mp3_aac_m4a_and_opus() {
        assert_eq!(
            detect_audio_format_from_bytes(&[0xFF, 0xFB, 0x90, 0xC0]),
            Some(AudioFormat::Mp3)
        );
        assert_eq!(
            detect_audio_format_from_bytes(&[0xFF, 0xF1, 0x50, 0x80]),
            Some(AudioFormat::Aac)
        );
        assert_eq!(
            detect_audio_format_from_bytes(b"\x00\x00\x00\x18ftypisom"),
            Some(AudioFormat::M4a)
        );
        let mut opus_hdr = Vec::from(&b"OggS"[..]);
        opus_hdr.extend_from_slice(&[0u8; 24]);
        opus_hdr.extend_from_slice(b"OpusHead");
        assert_eq!(
            detect_audio_format_from_bytes(&opus_hdr),
            Some(AudioFormat::Opus)
        );
    }

    #[test]
    fn high_res_artwork_url_promotes_compact_thumbnail_to_500px() {
        assert_eq!(
            high_res_artwork_url("https://i1.sndcdn.com/artworks-abc-t200x200.jpg"),
            "https://i1.sndcdn.com/artworks-abc-t500x500.jpg"
        );
        assert_eq!(
            high_res_artwork_url("https://i1.sndcdn.com/artworks-abc-large.jpg"),
            "https://i1.sndcdn.com/artworks-abc-t500x500.jpg"
        );
    }

    #[test]
    fn id3v23_tags_mp3_and_replaces_existing_header_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "rustcloud_dl_mp3_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let src = dir.join("in.mp3");
        let dst = dir.join("out.mp3");

        // Build input MP3 with an old ID3v2 header + 10 MPEG-1 Layer 3 frames.
        let mut input = Vec::new();
        input.extend_from_slice(b"ID3\x03\x00\x00");
        input.extend_from_slice(&encode_synchsafe_u32(12));
        input.extend_from_slice(&[0u8; 12]);
        let audio_start = input.len();
        for _ in 0..10 {
            input.extend_from_slice(&[0xFF, 0xFB, 0x90, 0xC0]);
            input.resize(input.len() + 413, 0x55);
        }
        let expected_audio = input[audio_start..].to_vec();
        fs::write(&src, &input).unwrap();

        let meta = sample_meta(true);
        tag_id3v23_file(&src, &dst, &meta).unwrap();

        let out = fs::read(&dst).unwrap();
        assert_eq!(&out[0..5], b"ID3\x03\x00");
        let total_tag = id3v2_tag_total_len(&out).expect("valid synchsafe ID3 header");
        assert_eq!(&out[total_tag..], expected_audio.as_slice());

        // Verify key frames and cover art MIME exist inside the ID3 payload.
        let tag_slice = &out[10..total_tag];
        assert!(tag_slice.windows(4).any(|w| w == b"TIT2"));
        assert!(tag_slice.windows(4).any(|w| w == b"TPE1"));
        assert!(tag_slice.windows(4).any(|w| w == b"TALB"));
        assert!(tag_slice.windows(4).any(|w| w == b"TCON"));
        assert!(tag_slice.windows(4).any(|w| w == b"TYER"));
        assert!(tag_slice.windows(4).any(|w| w == b"APIC"));
        assert!(tag_slice.windows(10).any(|w| w == b"image/jpeg"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mp4_tagger_embeds_ilst_atoms_and_shifts_stco_offsets() {
        let dir = std::env::temp_dir().join(format!(
            "rustcloud_dl_m4a_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let src = dir.join("in.m4a");
        let dst = dir.join("out.m4a");

        let ftyp = make_mp4_box(b"ftyp", b"M4A \x00\x00\x00\x00M4A isom");

        // Build minimal `moov -> trak -> mdia -> minf -> stbl -> stco` pointing into `mdat`.
        let mut stco_body = vec![0u8; 12];
        stco_body[4..8].copy_from_slice(&1u32.to_be_bytes());
        // Placeholder offset, updated once `moov` size is known.
        let dummy_stco = make_mp4_box(b"stco", &stco_body);
        let dummy_moov = make_mp4_box(
            b"moov",
            &make_mp4_box(
                b"trak",
                &make_mp4_box(
                    b"mdia",
                    &make_mp4_box(b"minf", &make_mp4_box(b"stbl", &dummy_stco)),
                ),
            ),
        );
        let mdat_payload_offset = (ftyp.len() + dummy_moov.len() + 8) as u32;
        stco_body[8..12].copy_from_slice(&mdat_payload_offset.to_be_bytes());
        let stco = make_mp4_box(b"stco", &stco_body);
        let moov = make_mp4_box(
            b"moov",
            &make_mp4_box(
                b"trak",
                &make_mp4_box(
                    b"mdia",
                    &make_mp4_box(b"minf", &make_mp4_box(b"stbl", &stco)),
                ),
            ),
        );
        let mdat = make_mp4_box(b"mdat", b"AUDIODATA1234567");

        let mut input = Vec::new();
        input.extend_from_slice(&ftyp);
        input.extend_from_slice(&moov);
        input.extend_from_slice(&mdat);
        fs::write(&src, &input).unwrap();

        let meta = sample_meta(true);
        tag_mp4_file(&src, &dst, &meta).unwrap();

        let out = fs::read(&dst).unwrap();
        assert!(out.windows(4).any(|w| w == b"udta"));
        assert!(out.windows(4).any(|w| w == b"ilst"));
        assert!(out.windows(4).any(|w| w == b"covr"));
        assert!(out.windows(4).any(|w| w == [0xA9, b'n', b'a', b'm']));
        assert!(out.windows(4).any(|w| w == [0xA9, b'A', b'R', b'T']));

        // Verify `stco` offset was shifted to still point directly at `AUDIODATA1234567`.
        let stco_pos = out.windows(4).position(|w| w == b"stco").unwrap();
        let new_offset = u32::from_be_bytes(
            out[stco_pos + 12..stco_pos + 16].try_into().unwrap(),
        ) as usize;
        assert_eq!(&out[new_offset..new_offset + 16], b"AUDIODATA1234567");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ogg_opus_tagger_writes_tags_and_cover_while_staying_decodable() {
        let dir = std::env::temp_dir().join(format!(
            "rustcloud_dl_opus_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let src = dir.join("in.opus");
        let dst = dir.join("out.opus");

        // Build a minimal valid Ogg Opus stream (`OpusHead` + `OpusTags` + 1 Opus TOC frame).
        let mut opus_head = Vec::with_capacity(19);
        opus_head.extend_from_slice(b"OpusHead");
        opus_head.push(1); // version
        opus_head.push(2); // channels
        opus_head.extend_from_slice(&312u16.to_le_bytes()); // pre-skip
        opus_head.extend_from_slice(&48_000u32.to_le_bytes());
        opus_head.extend_from_slice(&0u16.to_le_bytes());
        opus_head.push(0); // channel mapping family

        let mut old_tags = Vec::new();
        old_tags.extend_from_slice(b"OpusTags");
        old_tags.extend_from_slice(&4u32.to_le_bytes());
        old_tags.extend_from_slice(b"test");
        old_tags.extend_from_slice(&0u32.to_le_bytes());

        {
            let mut pw = PacketWriter::new(File::create(&src).unwrap());
            pw.write_packet(opus_head, 1234, PacketWriteEndInfo::EndPage, 0)
                .unwrap();
            pw.write_packet(old_tags, 1234, PacketWriteEndInfo::EndPage, 0)
                .unwrap();
            // Minimal valid 20ms CELT/SILK silence packet (TOC 0xFC + 2 bytes)
            pw.write_packet(vec![0xFC, 0xFF, 0xFE], 1234, PacketWriteEndInfo::EndStream, 960)
                .unwrap();
        }

        let meta = sample_meta(true);
        tag_ogg_opus_file(&src, &dst, &meta).unwrap();

        // Verify packet 1 contains TITLE, ARTIST, and METADATA_BLOCK_PICTURE.
        let mut pr = PacketReader::new(File::open(&dst).unwrap());
        let p0 = pr.read_packet().unwrap().unwrap();
        assert_eq!(&p0.data[..8], b"OpusHead");
        let p1 = pr.read_packet().unwrap().unwrap();
        assert_eq!(&p1.data[..8], b"OpusTags");
        let p1_text = String::from_utf8_lossy(&p1.data);
        assert!(p1_text.contains("TITLE=Midnight Echo (Кириллица)"));
        assert!(p1_text.contains("ARTIST=Klangwerk"));
        assert!(p1_text.contains("ALBUM=Studio Sessions"));
        assert!(p1_text.contains("METADATA_BLOCK_PICTURE="));

        // Verify our own OpusSource decoder opens the tagged file cleanly!
        let _source = OpusSource::from_reader(File::open(&dst).unwrap())
            .expect("tagged opus file must remain decodable");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn transcodes_audio_to_mp3_and_wav_with_id3_tags_and_playable_audio() {
        use mp3lame_encoder::{Bitrate, Builder, FlushGap, InterleavedPcm, Quality, VbrMode};

        let dir = std::env::temp_dir().join(format!(
            "rustcloud_dl_transcode_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let src_mp3 = dir.join("tone.mp3");
        let out_mp3 = dir.join("out.mp3");
        let out_wav = dir.join("out.wav");

        // Synthesize a valid 0.25s 440 Hz stereo MP3 source file.
        let sr = 44_100u32;
        let frames = (sr / 4) as usize;
        let mut pcm = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s =
                ((i as f32 * 440.0 * std::f32::consts::TAU / sr as f32).sin() * 14_000.0) as i16;
            pcm.push(s);
            pcm.push(s);
        }
        let mut b = Builder::new().unwrap();
        b.set_num_channels(2).unwrap();
        b.set_sample_rate(sr).unwrap();
        b.set_brate(Bitrate::Kbps192).unwrap();
        b.set_quality(Quality::NearBest).unwrap();
        b.set_vbr_mode(VbrMode::Off).unwrap();
        b.set_to_write_vbr_tag(false).unwrap();
        let mut enc = b.build().unwrap();
        let mut raw_mp3 = Vec::new();
        let mut out_buf =
            vec![MaybeUninit::uninit(); mp3lame_encoder::max_required_buffer_size(frames)];
        let n1 = enc.encode(InterleavedPcm(&pcm), &mut out_buf).unwrap();
        raw_mp3.extend_from_slice(unsafe {
            std::slice::from_raw_parts(out_buf.as_ptr().cast::<u8>(), n1)
        });
        let n2 = enc.flush::<FlushGap>(&mut out_buf).unwrap();
        raw_mp3.extend_from_slice(unsafe {
            std::slice::from_raw_parts(out_buf.as_ptr().cast::<u8>(), n2)
        });
        fs::write(&src_mp3, &raw_mp3).unwrap();

        let meta = sample_meta(true);

        // 1. Transcode into CBR 256k MP3 with full ID3v2.3 + cover art.
        transcode_to_mp3_with_id3(&src_mp3, &out_mp3, AudioFormat::Mp3, &meta).unwrap();
        assert_eq!(detect_audio_format_from_file(&out_mp3).unwrap(), AudioFormat::Mp3);
        let mp3_bytes = fs::read(&out_mp3).unwrap();
        assert_eq!(&mp3_bytes[0..5], b"ID3\x03\x00");
        assert!(mp3_bytes.windows(4).any(|w| w == b"TIT2"));
        assert!(mp3_bytes.windows(4).any(|w| w == b"APIC"));

        let decoded = Decoder::try_from(File::open(&out_mp3).unwrap())
            .expect("transcoded MP3 must decode cleanly");
        assert_eq!(decoded.sample_rate().get(), sr);
        let peak = decoded
            .take(12_000)
            .fold(0.0f32, |acc, s| acc.max(s.abs()));
        assert!(peak > 0.1, "transcoded MP3 audio must not be silent (peak={peak})");

        // 2. Transcode into WAV with RIFF LIST/INFO + embedded id3 cover-art chunk.
        write_output_audio(&src_mp3, &out_wav, AudioFormat::Mp3, AudioFormat::Wav, &meta).unwrap();
        let wav_out = fs::read(&out_wav).unwrap();
        assert_eq!(&wav_out[0..4], b"RIFF");
        assert_eq!(&wav_out[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(wav_out[24..28].try_into().unwrap()), sr);
        let data_len = u32::from_le_bytes(wav_out[40..44].try_into().unwrap()) as usize;
        assert!(data_len > 16_000, "WAV data payload must be non-empty");
        let wav_peak = wav_out[44..44 + data_len.min(16_000)]
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(wav_peak > 3_000, "WAV PCM samples must not be silent (peak={wav_peak})");
        assert!(wav_out.windows(4).any(|w| w == b"INFO"));
        assert!(wav_out.windows(4).any(|w| w == b"id3 "));
        assert!(wav_out.windows(4).any(|w| w == b"APIC"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mp4_tagger_repairs_zero_hls_fmp4_duration_in_mvhd_and_mvex() {
        let mut mvhd_body = vec![0u8; 100];
        mvhd_body[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale = 1000
        mvhd_body[16..20].copy_from_slice(&0u32.to_be_bytes()); // HLS duration = 0
        let mvhd = make_mp4_box(b"mvhd", &mvhd_body);
        let trex = make_mp4_box(b"trex", &[0u8; 24]);
        let mvex = make_mp4_box(b"mvex", &trex);
        let mut moov_payload = Vec::new();
        moov_payload.extend_from_slice(&mvhd);
        moov_payload.extend_from_slice(&mvex);

        repair_fmp4_moov_durations(&mut moov_payload, 216_144);

        // mvhd duration at offset 8 + 16 = 24 must now be 216_144
        assert_eq!(
            u32::from_be_bytes(moov_payload[24..28].try_into().unwrap()),
            216_144
        );
        // mvex must now contain an inserted `mehd` box with fragment_duration = 216_144
        let mehd_pos = moov_payload.windows(4).position(|w| w == b"mehd").unwrap();
        assert_eq!(
            u32::from_be_bytes(moov_payload[mehd_pos + 8..mehd_pos + 12].try_into().unwrap()),
            216_144
        );
    }
}
