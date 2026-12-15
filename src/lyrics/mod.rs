//! Async LRCLIB lyrics client + SoundCloud metadata normalizer + LRC timestamp parser.

use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;

use crate::models::{LyricLine, LyricsData};

const LRCLIB_BASE: &str = "https://lrclib.net/api";
const LRCLIB_USER_AGENT: &str = concat!(
    "RustCloud/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/wellymode/rustcloud)"
);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibRecord {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

/// Normalized `(artist, title)` pair extracted from raw SoundCloud track metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedQuery {
    pub artist: String,
    pub title: String,
}

/// Strips noisy SoundCloud tags like `(Official Video)`, `[prod. ...]`, `feat. ...`
/// and splits `"Artist - Title"` uploads into clean `(artist, title)`.
pub fn normalize_soundcloud_meta(raw_artist: &str, raw_title: &str) -> NormalizedQuery {
    let cleaned_title_raw = strip_noise_brackets(raw_title);

    // SoundCloud uploads often put "Artist - Track Title" inside the title field.
    let (artist, title) = if let Some((lhs, rhs)) = split_artist_title(&cleaned_title_raw) {
        (lhs, rhs)
    } else {
        (raw_artist.trim().to_string(), cleaned_title_raw)
    };

    let artist = clean_fragment(&artist);
    let title = clean_fragment(&strip_featuring(&title));

    NormalizedQuery { artist, title }
}

fn split_artist_title(s: &str) -> Option<(String, String)> {
    for sep in [" - ", " — ", " – ", " | "] {
        if let Some((left, right)) = s.split_once(sep) {
            let l = left.trim();
            let r = right.trim();
            if l.len() >= 2 && r.len() >= 2 {
                return Some((l.to_string(), r.to_string()));
            }
        }
    }
    None
}

fn strip_noise_brackets(s: &str) -> String {
    const NOISE_KEYWORDS: &[&str] = &[
        "official",
        "lyric",
        "audio",
        "video",
        "visualizer",
        "prod.",
        "prod ",
        "feat.",
        "feat ",
        "ft.",
        "ft ",
        "free download",
        "explicit",
        "clean",
        "remaster",
        "sped up",
        "slowed",
        "nightcore",
        "bass boosted",
        "clip officiel",
        "премьера",
        "клип",
        "hd",
        "hq",
        "4k",
    ];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open_idx) = rest.find(['(', '[', '{']) {
        out.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx + 1..];
        let Some(close_rel) = after_open.find([')', ']', '}']) else {
            out.push_str(&rest[open_idx..]);
            return out;
        };
        let whole = &rest[open_idx..open_idx + 1 + close_rel + 1];
        let inner = after_open[..close_rel].trim().to_lowercase();
        let is_noise = NOISE_KEYWORDS.iter().any(|kw| {
            if kw.len() <= 2 {
                inner == *kw
            } else {
                inner.contains(kw)
            }
        });
        if is_noise {
            out.push(' ');
        } else {
            out.push_str(whole);
        }
        rest = &after_open[close_rel + 1..];
    }
    out.push_str(rest);
    out
}

fn strip_featuring(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    for marker in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(idx) = lower.find(marker) {
            return s[..idx].to_string();
        }
    }
    s.to_string()
}

fn clean_fragment(s: &str) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .trim_matches(|c: char| matches!(c, '-' | '–' | '—' | '|' | '"' | '\''))
        .trim()
        .to_string()
}

fn parse_lrc_timestamp(token: &str) -> Option<f64> {
    let (mins_s, rest) = token.split_once(':')?;
    if !(1..=3).contains(&mins_s.len()) || !mins_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (secs_s, frac_s) = match rest.find(['.', ':']) {
        Some(pos) => (&rest[..pos], Some(&rest[pos + 1..])),
        None => (rest, None),
    };
    if secs_s.len() != 2 || !secs_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let frac = match frac_s {
        Some(f) => {
            if !(1..=3).contains(&f.len()) || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let val: f64 = f.parse().ok()?;
            match f.len() {
                1 => val / 10.0,
                2 => val / 100.0,
                _ => val / 1000.0,
            }
        }
        None => 0.0,
    };
    let mins: f64 = mins_s.parse().ok()?;
    let secs: f64 = secs_s.parse().ok()?;
    Some(mins * 60.0 + secs + frac)
}

/// Parses an LRC string into chronologically sorted [`LyricLine`] entries.
/// Supports `[mm:ss.xx]`, `[mm:ss.xxx]`, and multi-timestamp lines (`[00:10.00][01:02.50]Line`).
pub fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();

    for raw_line in raw.lines() {
        let mut timestamps = Vec::new();
        let mut last_end = 0usize;
        let mut scan = 0usize;

        while let Some(rel_open) = raw_line[scan..].find('[') {
            let open = scan + rel_open;
            let Some(rel_close) = raw_line[open + 1..].find(']') else {
                break;
            };
            let close = open + 1 + rel_close;
            if let Some(ts) = parse_lrc_timestamp(&raw_line[open + 1..close]) {
                timestamps.push(ts);
                last_end = close + 1;
            }
            scan = close + 1;
        }

        if timestamps.is_empty() {
            continue;
        }

        let text = raw_line[last_end..].trim().to_string();
        for time_secs in timestamps {
            lines.push(LyricLine {
                time_secs,
                text: text.clone(),
            });
        }
    }

    lines.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
    lines
}

fn record_to_lyrics(rec: LrcLibRecord) -> Option<LyricsData> {
    let synced = rec
        .synced_lyrics
        .as_deref()
        .map(parse_lrc)
        .unwrap_or_default();
    let plain = rec
        .plain_lyrics
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if synced.is_empty() && plain.is_none() && !rec.instrumental {
        return None;
    }

    Some(LyricsData {
        track_name: rec.track_name,
        artist_name: rec.artist_name,
        synced,
        plain,
        instrumental: rec.instrumental,
    })
}

fn score_candidate(rec: &LrcLibRecord, target_duration_secs: f64) -> i64 {
    let mut score = 0i64;
    if rec.synced_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        score += 1000;
    } else if rec.plain_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        score += 400;
    } else if rec.instrumental {
        score += 100;
    } else {
        return -10_000;
    }

    if target_duration_secs > 10.0 {
        if let Some(d) = rec.duration {
            let diff = (d - target_duration_secs).abs();
            if diff <= 3.0 {
                score += 500;
            } else if diff <= 8.0 {
                score += 250;
            } else if diff <= 20.0 {
                score += 50;
            } else {
                score -= (diff as i64).min(600);
            }
        }
    }

    score
}

/// Fetches lyrics from LRCLIB for a track using exact `/api/get` followed by ranked `/api/search` fallbacks.
pub async fn fetch_lyrics(
    http: &Client,
    raw_artist: &str,
    raw_title: &str,
    duration_ms: u64,
    manual_override: bool,
) -> Result<Option<LyricsData>, String> {
    let query = if manual_override {
        NormalizedQuery {
            artist: raw_artist.trim().to_string(),
            title: raw_title.trim().to_string(),
        }
    } else {
        normalize_soundcloud_meta(raw_artist, raw_title)
    };

    if query.title.is_empty() && query.artist.is_empty() {
        return Ok(None);
    }

    let duration_secs = duration_ms as f64 / 1000.0;

    // 1. Try exact match via /api/get when both artist and title are known.
    if !query.artist.is_empty() && !query.title.is_empty() {
        let mut url = format!(
            "{LRCLIB_BASE}/get?artist_name={}&track_name={}",
            urlencoding::encode(&query.artist),
            urlencoding::encode(&query.title),
        );
        if duration_secs > 10.0 {
            url.push_str(&format!("&duration={}", duration_secs.round() as u64));
        }

        if let Ok(resp) = http
            .get(&url)
            .header(reqwest::header::USER_AGENT, LRCLIB_USER_AGENT)
            .timeout(Duration::from_secs(8))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(rec) = resp.json::<LrcLibRecord>().await {
                    if let Some(lyrics) = record_to_lyrics(rec) {
                        return Ok(Some(lyrics));
                    }
                }
            }
        }
    }

    // 2. Fallback to /api/search with combined query.
    let combined_q = if !query.artist.is_empty() && !query.title.is_empty() {
        format!("{} {}", query.artist, query.title)
    } else if !query.title.is_empty() {
        query.title.clone()
    } else {
        query.artist.clone()
    };

    if let Some(found) = search_lrclib(http, &combined_q, duration_secs).await? {
        return Ok(Some(found));
    }

    // 3. Second fallback: title-only search (handles SoundCloud repost channels where uploader != artist).
    if !manual_override && !query.artist.is_empty() && query.title.len() >= 3 {
        if let Some(found) = search_lrclib(http, &query.title, duration_secs).await? {
            return Ok(Some(found));
        }
    }

    Ok(None)
}

async fn search_lrclib(
    http: &Client,
    q: &str,
    target_duration_secs: f64,
) -> Result<Option<LyricsData>, String> {
    let url = format!("{LRCLIB_BASE}/search?q={}", urlencoding::encode(q));
    let resp = http
        .get(&url)
        .header(reqwest::header::USER_AGENT, LRCLIB_USER_AGENT)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("LRCLIB network error: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("LRCLIB HTTP {}", resp.status()));
    }

    let records = resp
        .json::<Vec<LrcLibRecord>>()
        .await
        .map_err(|e| format!("LRCLIB JSON error: {e}"))?;

    let best = records
        .into_iter()
        .max_by_key(|r| score_candidate(r, target_duration_secs));

    Ok(best.and_then(record_to_lyrics))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_soundcloud_artist_in_title_and_strips_noise() {
        let q = normalize_soundcloud_meta(
            "RandomRepostChannel",
            "Night Lovell - Dark Light (Official Audio) [prod. Blank]",
        );
        assert_eq!(q.artist, "Night Lovell");
        assert_eq!(q.title, "Dark Light");

        let q2 = normalize_soundcloud_meta("Bones", "HDMI (Lyrics) feat. Someone");
        assert_eq!(q2.artist, "Bones");
        assert_eq!(q2.title, "HDMI");
    }

    #[test]
    fn parses_synced_and_multi_timestamp_lrc() {
        let sample = "\
[ti:Test Song]
[00:12.50]First line
[00:25.00][01:05.250]Chorus line
[00:18.1]Second line
";
        let lines = parse_lrc(sample);
        assert_eq!(lines.len(), 4);
        assert!((lines[0].time_secs - 12.50).abs() < 1e-4);
        assert_eq!(lines[0].text, "First line");
        assert!((lines[1].time_secs - 18.10).abs() < 1e-4);
        assert_eq!(lines[1].text, "Second line");
        assert!((lines[2].time_secs - 25.00).abs() < 1e-4);
        assert_eq!(lines[2].text, "Chorus line");
        assert!((lines[3].time_secs - 65.25).abs() < 1e-4);
        assert_eq!(lines[3].text, "Chorus line");
    }

    #[test]
    fn active_line_lookup_tracks_position_monotonically() {
        let data = LyricsData {
            track_name: "Song".into(),
            artist_name: "Artist".into(),
            synced: parse_lrc("[00:10.00]A\n[00:20.00]B\n[00:30.00]C"),
            plain: None,
            instrumental: false,
        };
        assert_eq!(data.active_line_index(2.0), None);
        assert_eq!(data.active_line_index(10.0), Some(0));
        assert_eq!(data.active_line_index(25.0), Some(1));
        assert_eq!(data.active_line_index(35.0), Some(2));
    }
}
