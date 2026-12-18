use http::{HeaderName, HeaderValue};
use http_inspector_exchange::{ExchangeBuilder, ResponseFixture, SessionId};

use super::*;

const CHROME_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn response_exchange(
    session: SessionId,
    url: &str,
    ua: Option<&str>,
    referer: Option<&str>,
    content_type: &str,
    body: &[u8],
) -> Result<Exchange, Box<dyn std::error::Error>> {
    let mut builder = ExchangeBuilder::http(Method::GET, url)?.session(session);
    if let Some(ua) = ua {
        builder = builder.header(
            HeaderName::from_static("user-agent"),
            HeaderValue::from_str(ua)?,
        );
    }
    if let Some(referer) = referer {
        builder = builder.header(
            HeaderName::from_static("referer"),
            HeaderValue::from_str(referer)?,
        );
    }
    let response = ResponseFixture::new(StatusCode::OK)
        .header(
            HeaderName::from_static("content-type"),
            HeaderValue::from_str(content_type)?,
        )
        .body(body.to_vec(), BodyLifecycle::Complete);
    Ok(builder.respond(response)?)
}

#[test]
fn disables_download_when_only_playlist_or_other_stream_ts_is_captured()
-> Result<(), Box<dyn std::error::Error>> {
    let session = SessionId::next();
    let playlist_body = b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXT-X-ENDLIST\n";
    let playlist = response_exchange(
        session,
        "http://cdn.test/video-a/index.m3u8",
        Some(CHROME_UA),
        None,
        "application/vnd.apple.mpegurl",
        playlist_body,
    )?;
    let other_stream_ts = response_exchange(
        session,
        "http://cdn.test/video-b/seg0.ts",
        Some(CHROME_UA),
        Some("http://player.test/b"),
        "video/mp2t",
        b"other-ts",
    )?;
    let non_chrome_ts = response_exchange(
        session,
        "http://cdn.test/video-a/seg0.ts",
        Some("curl/8.7.1"),
        Some("http://player.test/a"),
        "video/mp2t",
        b"curl-ts",
    )?;

    let plan = inspect_hls_session(
        &playlist,
        &[playlist.clone(), other_stream_ts, non_chrome_ts],
        None,
    )?;
    let variant = plan.variants.first().ok_or("missing variant")?;
    assert!(!variant.can_download());
    assert_eq!(
        variant.blocked_reason(),
        Some(HlsBlockedReason::MissingChromeSegmentRequest)
    );
    Ok(())
}

#[test]
fn enables_download_and_marks_cached_segments_when_chrome_ts_exists()
-> Result<(), Box<dyn std::error::Error>> {
    let session = SessionId::next();
    let master_body = b"#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n\
            720p/index.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360\n\
            360p/index.m3u8\n";
    let media_720 = b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXT-X-ENDLIST\n";
    let media_360 = b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXT-X-ENDLIST\n";

    let master = response_exchange(
        session,
        "http://cdn.test/live/master.m3u8",
        Some(CHROME_UA),
        None,
        "application/vnd.apple.mpegurl",
        master_body,
    )?;
    let m720 = response_exchange(
        session,
        "http://cdn.test/live/720p/index.m3u8",
        Some(CHROME_UA),
        None,
        "application/vnd.apple.mpegurl",
        media_720,
    )?;
    let m360 = response_exchange(
        session,
        "http://cdn.test/live/360p/index.m3u8",
        Some(CHROME_UA),
        None,
        "application/vnd.apple.mpegurl",
        media_360,
    )?;
    let seg0_720 = response_exchange(
        session,
        "http://cdn.test/live/720p/seg0.ts",
        Some(CHROME_UA),
        Some("http://player.test/watch"),
        "video/mp2t",
        b"TS0",
    )?;

    let plan = inspect_hls_session(&master, &[master.clone(), m720, m360, seg0_720], None)?;
    assert!(plan.is_master);
    assert_eq!(plan.variants.len(), 2);
    assert_eq!(plan.default_variant, 0);

    let v720 = plan.variants.first().ok_or("missing 720p")?;
    assert!(v720.can_download());
    let p720 = v720.media().ok_or("missing 720p plan")?;
    assert_eq!(p720.cached_count, 1);
    assert_eq!(p720.missing_count, 1);
    let seg1 = p720.segments.get(1).ok_or("missing seg1")?;
    let SegmentSource::Fetch { headers } = &seg1.source else {
        return Err("seg1 should require fetch".into());
    };
    assert_eq!(headers.get("referer"), Some("http://player.test/watch"));

    // 360p must NOT use 720p's .ts request as its reference!
    let v360 = plan.variants.get(1).ok_or("missing 360p")?;
    assert!(!v360.can_download());
    assert_eq!(
        v360.blocked_reason(),
        Some(HlsBlockedReason::MissingChromeSegmentRequest)
    );
    Ok(())
}

fn sample_plan(host: &str) -> Result<MediaDownloadPlan, Box<dyn std::error::Error>> {
    let session = SessionId::next();
    let playlist = response_exchange(
        session,
        &format!("{host}/playlist.m3u8"),
        Some(CHROME_UA),
        None,
        "application/vnd.apple.mpegurl",
        b"#EXTM3U\n#EXTINF:2,\n0.ts\n#EXTINF:2,\n1.ts\n#EXTINF:2,\n2.ts\n#EXT-X-ENDLIST\n",
    )?;
    let first = response_exchange(
        session,
        &format!("{host}/0.ts"),
        Some(CHROME_UA),
        Some("https://player.test/watch?secret=private"),
        "video/mp2t",
        &[0x47; 188],
    )?;
    let inspected = inspect_hls_session(&playlist, &[first], None)?;
    let mut plan = inspected
        .variants
        .first()
        .and_then(HlsVariantEntry::media)
        .ok_or("missing media")?
        .clone();
    plan.convert_to_mp4 = false;
    Ok(plan)
}

#[tokio::test]
async fn pausing_holds_queued_fetches_and_keeps_completed_segments()
-> Result<(), Box<dyn std::error::Error>> {
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::TcpListener;
    use tokio::time::timeout;

    use crate::{HlsDownloadConfig, HlsDownloadOutcome, start_hls_download};

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let host = format!("http://{}", listener.local_addr()?);
    let plan = sample_plan(&host)?;
    let deadline = Duration::from_secs(5);
    for cancel in [false, true] {
        let dir = tempfile::tempdir()?;
        let mut config = HlsDownloadConfig::new(plan.clone(), dir.path().to_owned(), None);
        config.max_concurrency = 1;
        let handle = start_hls_download(config, || {})?;
        for request in 0..2 {
            let (mut socket, _) = timeout(deadline, listener.accept()).await??;
            // Closing a socket with unread request bytes can reset the connection
            // before the downloader receives the last segment.
            let mut reader = BufReader::new(&mut socket);
            let mut line = String::new();
            loop {
                line.clear();
                assert!(timeout(deadline, reader.read_line(&mut line)).await?? > 0);
                if line == "\r\n" {
                    break;
                }
            }
            if request == 0 {
                handle.set_paused(true);
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 188\r\nConnection: close\r\n\r\n")
                .await?;
            socket.write_all(&[0x47; 188]).await?;
            if request == 0 {
                timeout(deadline, async {
                    while handle.totals().completed != plan.cached_count + 1 {
                        tokio::task::yield_now().await;
                    }
                })
                .await?;
                assert_eq!(handle.totals().reused, plan.cached_count);
                assert_eq!(handle.totals().downloaded_bytes, 188);
                assert_eq!(handle.progress().downloaded_segments, 1);
                assert!(
                    timeout(Duration::from_millis(100), listener.accept())
                        .await
                        .is_err()
                );
                if cancel {
                    handle.cancel();
                    break;
                }
                handle.set_paused(false);
            }
        }
        let outcome =
            timeout(deadline, tokio::task::spawn_blocking(move || handle.wait())).await??;
        if cancel {
            assert_eq!(outcome, HlsDownloadOutcome::Cancelled);
            assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        } else {
            let HlsDownloadOutcome::Completed(summary) = outcome else {
                return Err(format!("resume did not complete: {outcome:?}").into());
            };
            assert_eq!(summary.downloaded_segments, 2);
            assert_eq!(std::fs::read(summary.path)?, [0x47; 188 * 3]);
        }
    }
    Ok(())
}

#[tokio::test]
async fn automatic_fetch_checks_initial_and_redirect_origins_before_connecting()
-> Result<(), Box<dyn std::error::Error>> {
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::TcpListener;
    use tokio::time::timeout;

    use crate::{HlsDownloadConfig, HlsDownloadError, HlsDownloadOutcome, start_hls_download};

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let other = TcpListener::bind("127.0.0.1:0").await?;
    let host = format!("http://{}", listener.local_addr()?);
    let mut plan = sample_plan(&host)?;
    plan.segments.truncate(2);
    plan.playlist.segments.truncate(2);
    plan.missing_count = 1;
    let deadline = Duration::from_secs(5);
    for offline in [true, false] {
        let dir = tempfile::tempdir()?;
        let allowed = if offline {
            Vec::new()
        } else {
            vec![plan.playlist.url.origin()]
        };
        let config = HlsDownloadConfig::new(plan.clone(), dir.path().to_owned(), None)
            .with_automatic_origins(allowed);
        let handle = start_hls_download(config, || {})?;
        if !offline {
            let (stream, _) = timeout(deadline, listener.accept()).await??;
            let mut socket = BufReader::new(stream);
            loop {
                let mut line = String::new();
                let count = timeout(deadline, socket.read_line(&mut line)).await??;
                assert!(count > 0);
                if line == "\r\n" {
                    break;
                }
                assert!(!line.to_lowercase().starts_with("referer:"));
                assert!(!line.contains("private"));
            }
            let reply = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{}/x.ts?secret=private\r\nContent-Length: 0\r\n\r\n",
                other.local_addr()?
            );
            socket.get_mut().write_all(reply.as_bytes()).await?;
        }
        let outcome =
            timeout(deadline, tokio::task::spawn_blocking(move || handle.wait())).await??;
        assert!(matches!(outcome,
            HlsDownloadOutcome::Failed(HlsDownloadError::Network { detail, .. })
            if detail == "origin not approved for automatic download"));
        let blocked = if offline { &listener } else { &other };
        assert!(
            timeout(Duration::from_millis(50), blocked.accept())
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
    }
    Ok(())
}
