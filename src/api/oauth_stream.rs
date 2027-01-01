//! Signed-in playback through the OAuth gateway, and the play signal that comes with it.
//!
//! `GET /tracks/{urn}/stream` makes the gateway ask SoundCloud for the stream with the listener's
//! own token. That is the only play signal a gateway offers: there is no route for writing listening
//! history. The gateway answers with a redirect to the CDN, so audio never passes through it.
//!
//! One real play must cause exactly one such request: a play resolved here needs no extra report,
//! a cached or publicly resolved play is reported once by [`SoundCloudClient::report_play`], and
//! seeks reuse the URL that was already resolved.

use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_TYPE, LOCATION};
use url::Url;

use crate::api::stream::{
    is_preview_url, stream_hls_from_offset, stream_progressive_from_offset, OffsetStreamOutcome,
    StreamSink, NOT_AUDIO_ERR,
};
use crate::api::SoundCloudClient;
use crate::models::StreamQuality;

const RESOLVE_TIMEOUT: Duration = Duration::from_secs(6);
/// Signed CDN URLs outlive this comfortably; an expired one falls back to a fresh resolve.
const RESOLVED_TTL: Duration = Duration::from_secs(8 * 60);

/// Last stream URL resolved by the gateway, kept so seeks do not count as new plays.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedStream {
    track_id: u64,
    prefer_hq: bool,
    media: GatewayMedia,
    at: Instant,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GatewayMedia {
    pub url: String,
    pub quality: StreamQuality,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GatewayStream {
    Media(GatewayMedia),
    /// The gateway answered, but has no full-length stream for this listener.
    Refused,
    /// No answer from the gateway, so SoundCloud never saw the play either.
    Unreachable,
}

fn infer_quality(media_url: &str, prefer_hq: bool) -> StreamQuality {
    // Query strings hold signatures, which can contain any of these markers by chance.
    let path = media_url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if path.contains("aac_256") || (path.contains("256") && path.contains("aac")) {
        StreamQuality::Hq256
    } else if path.contains("aac_160") || (path.contains("160") && path.contains("aac")) {
        StreamQuality::Hq160
    } else if path.contains("mp3") {
        StreamQuality::SqMp3
    } else if path.contains("opus") {
        StreamQuality::SqOpus
    } else if prefer_hq && !path.contains("aac_96") {
        StreamQuality::Hq256
    } else {
        StreamQuality::Standard
    }
}

fn accept_media(url: String, prefer_hq: bool) -> GatewayStream {
    if url.is_empty() || is_preview_url(&url) {
        return GatewayStream::Refused;
    }
    let quality = infer_quality(&url, prefer_hq);
    GatewayStream::Media(GatewayMedia { url, quality })
}

impl SoundCloudClient {
    /// Resolves the full-length stream URL through the gateway. With `reuse`, a URL resolved for
    /// this track moments ago is returned without contacting the gateway again.
    pub(crate) async fn resolve_gateway_stream(
        &self,
        track_id: u64,
        prefer_hq: bool,
        reuse: bool,
    ) -> GatewayStream {
        if reuse {
            let memo = self.stream_memo.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = memo.as_ref().filter(|m| {
                m.track_id == track_id && m.prefer_hq == prefer_hq && m.at.elapsed() < RESOLVED_TTL
            }) {
                return GatewayStream::Media(hit.media.clone());
            }
        }
        let resolved = self.request_gateway_stream(track_id, prefer_hq).await;
        if let GatewayStream::Media(ref media) = resolved {
            *self.stream_memo.lock().unwrap_or_else(|e| e.into_inner()) = Some(ResolvedStream {
                track_id,
                prefer_hq,
                media: media.clone(),
                at: Instant::now(),
            });
        }
        resolved
    }

    async fn request_gateway_stream(&self, track_id: u64, prefer_hq: bool) -> GatewayStream {
        let Some(sid) = self.current_oauth_session_id().await else {
            return GatewayStream::Unreachable;
        };
        let quality = if prefer_hq { "hq" } else { "sq" };
        let mut answer = GatewayStream::Unreachable;

        for host in self.active_oauth_hosts().await {
            let endpoint =
                format!("{host}/tracks/soundcloud%3Atracks%3A{track_id}/stream?quality={quality}");
            let Ok(resp) = self
                .gateway_http()
                .get(&endpoint)
                .header("x-session-id", &sid)
                .timeout(RESOLVE_TIMEOUT)
                .send()
                .await
            else {
                continue;
            };

            let status = resp.status();
            if status.is_redirection() {
                let location = resp
                    .headers()
                    .get(LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .unwrap_or("");
                let url = Url::parse(&endpoint)
                    .and_then(|base| base.join(location))
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                return accept_media(url, prefer_hq);
            }
            if status.is_success() {
                let is_json = resp
                    .headers()
                    .get(CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|ct| ct.contains("json"));
                if !is_json {
                    return GatewayStream::Refused;
                }
                let url = resp
                    .json::<serde_json::Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("url").and_then(|u| u.as_str()).map(str::to_string))
                    .unwrap_or_default();
                return accept_media(url, prefer_hq);
            }
            answer = GatewayStream::Refused;
            if !status.is_server_error() {
                break;
            }
        }
        answer
    }

    /// Tells SoundCloud about a play whose audio did not come through the gateway
    /// (disk cache, a public stream, or no gateway at all). No audio is downloaded.
    pub async fn report_play(&self, track_id: u64) {
        if track_id == 0 {
            return;
        }
        if self.is_direct() {
            let _ = self.direct_report_play(track_id).await;
        } else {
            let _ = self.request_gateway_stream(track_id, false).await;
        }
    }

    pub(crate) fn forget_resolved_stream(&self) {
        *self.stream_memo.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Streams already resolved gateway media from the CDN into `sink`.
pub(crate) async fn stream_gateway_media(
    sc: &SoundCloudClient,
    media: &GatewayMedia,
    start_offset_secs: f64,
    duration_hint_secs: f64,
    sink: &dyn StreamSink,
) -> Result<OffsetStreamOutcome, String> {
    let is_hls = media
        .url
        .split('?')
        .next()
        .is_some_and(|p| p.to_ascii_lowercase().contains(".m3u8"));

    let mut progressive = None;
    if !is_hls {
        match stream_progressive_from_offset(
            &sc.media_http,
            &media.url,
            start_offset_secs,
            duration_hint_secs,
            sink,
        )
        .await
        {
            Ok((_, complete)) => progressive = Some(complete),
            // A playlist served without the usual extension.
            Err(e) if e == NOT_AUDIO_ERR => {}
            Err(e) => return Err(e),
        }
    }
    if let Some(is_complete_from_zero) = progressive {
        return Ok(OffsetStreamOutcome {
            quality: media.quality,
            is_complete_from_zero,
            resolved_duration_secs: None,
        });
    }

    let (_, is_complete_from_zero, resolved_duration_secs) =
        stream_hls_from_offset(sc, &media.url, start_offset_secs, duration_hint_secs, sink).await?;
    Ok(OffsetStreamOutcome {
        quality: media.quality,
        is_complete_from_zero,
        resolved_duration_secs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Serves `response` to every request on a loopback port and counts the requests.
    fn fake_gateway(response: &'static str) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                assert!(head.contains("x-session-id: sid_1234567890"));
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (host, hits)
    }

    fn new_client() -> SoundCloudClient {
        let no_session = std::env::temp_dir().join("rustcloud_no_such_session.dat");
        SoundCloudClient::new(Some("cid".to_string()), no_session).unwrap()
    }

    async fn signed_in_client(host: String) -> SoundCloudClient {
        let client = new_client();
        *client.oauth_session_id.write().await = Some("sid_1234567890".to_string());
        *client.oauth_api_host.write().await = Some(host);
        client
    }

    #[tokio::test]
    async fn seeks_reuse_the_resolved_url_and_new_plays_ask_again() {
        let (host, hits) = fake_gateway(
            "HTTP/1.1 302 Found\r\nLocation: https://cdn.example.test/aac_160k/a.m3u8?sig=mp3\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let client = signed_in_client(host).await;

        let first = client.resolve_gateway_stream(7, true, false).await;
        let GatewayStream::Media(ref media) = first else {
            panic!("expected media, got {first:?}");
        };
        assert_eq!(media.quality, StreamQuality::Hq160);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        assert_eq!(client.resolve_gateway_stream(7, true, true).await, first);
        assert_eq!(hits.load(Ordering::SeqCst), 1, "a seek is not a new play");

        client.resolve_gateway_stream(7, true, false).await;
        assert_eq!(hits.load(Ordering::SeqCst), 2, "a replay is a new play");

        client.report_play(7).await;
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn previews_and_missing_streams_are_refused() {
        let (preview_host, _) = fake_gateway(
            "HTTP/1.1 302 Found\r\nLocation: https://cf-preview-media.sndcdn.com/preview/0/30/a.mp3\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let client = signed_in_client(preview_host).await;
        assert_eq!(
            client.resolve_gateway_stream(1, true, false).await,
            GatewayStream::Refused
        );

        let (missing_host, _) = fake_gateway(
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let client = signed_in_client(missing_host).await;
        assert_eq!(
            client.resolve_gateway_stream(1, true, false).await,
            GatewayStream::Refused
        );
    }

    #[tokio::test]
    async fn signed_out_client_never_contacts_a_gateway() {
        let client = new_client();
        assert_eq!(
            client.resolve_gateway_stream(1, true, false).await,
            GatewayStream::Unreachable
        );
    }

    #[test]
    fn quality_ignores_markers_inside_the_signature() {
        assert_eq!(
            infer_quality("https://cdn.test/x/aac_96k/p.m3u8?Policy=aac_256", true),
            StreamQuality::Standard
        );
        assert_eq!(
            infer_quality("https://cdn.test/x.128.mp3?sig=opus", false),
            StreamQuality::SqMp3
        );
    }
}
