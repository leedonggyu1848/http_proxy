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
