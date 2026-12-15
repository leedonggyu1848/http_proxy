use super::*;

#[test]
fn parses_master_playlist_with_relative_variants() -> Result<(), Box<dyn std::error::Error>> {
    let base = HlsUrl::parse_absolute("https://cdn.example/video/master.m3u8?token=abc")?;
    let text = "\u{FEFF}#EXTM3U\r\n\
            #EXT-X-VERSION:3\r\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\"\r\n\
            720p/index.m3u8\r\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360\r\n\
            ../low/index.m3u8?q=low\r\n";

    let Playlist::Master(master) = parse_playlist(&base, text)? else {
        return Err("expected master playlist".into());
    };
    assert_eq!(master.variants.len(), 2);
    let first = master.variants.first().ok_or("missing first variant")?;
    assert_eq!(first.bandwidth, Some(2_500_000));
    assert_eq!(first.resolution.as_deref(), Some("1280x720"));
    assert_eq!(first.codecs.as_deref(), Some("avc1.64001f,mp4a.40.2"));
    assert_eq!(
        first.url.as_str(),
        "https://cdn.example/video/720p/index.m3u8"
    );
    assert_eq!(first.bandwidth_label(), "2.50 Mbps");

    let second = master.variants.get(1).ok_or("missing second variant")?;
    assert_eq!(
        second.url.as_str(),
        "https://cdn.example/low/index.m3u8?q=low"
    );
    assert_eq!(second.bandwidth_label(), "800 kbps");
    Ok(())
}

#[test]
fn parses_media_playlist_with_relative_ts_segments() -> Result<(), Box<dyn std::error::Error>> {
    let base = HlsUrl::parse_absolute("http://127.0.0.1:9000/live/720p/index.m3u8")?;
    let text = "#EXTM3U\n\
            #EXT-X-VERSION:3\n\
            #EXT-X-TARGETDURATION:4\n\
            #EXT-X-MEDIA-SEQUENCE:10\n\
            #EXTINF:4.000,\n\
            seg0.ts\n\
            #EXT-X-DISCONTINUITY\n\
            #EXTINF:3.5,part two\n\
            ../shared/seg1.ts?sig=1\n\
            #EXT-X-ENDLIST\n";

    let Playlist::Media(media) = parse_playlist(&base, text)? else {
        return Err("expected media playlist".into());
    };
    assert!(media.end_list);
    assert_eq!(media.media_sequence, 10);
    assert_eq!(media.unsupported, None);
    assert_eq!(media.segments.len(), 2);
    let s0 = media.segments.first().ok_or("missing seg 0")?;
    let s1 = media.segments.get(1).ok_or("missing seg 1")?;
    assert_eq!(s0.media_sequence, 10);
    assert_eq!(s0.url.as_str(), "http://127.0.0.1:9000/live/720p/seg0.ts");
    assert_eq!(s1.media_sequence, 11);
    assert_eq!(
        s1.url.as_str(),
        "http://127.0.0.1:9000/live/shared/seg1.ts?sig=1"
    );
    Ok(())
}

#[test]
fn accepts_mapped_fmp4_and_blocks_encryption_and_unmapped_m4s()
-> Result<(), Box<dyn std::error::Error>> {
    let base = HlsUrl::parse_absolute("https://example.test/index.m3u8")?;

    let enc = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n#EXTINF:4.0,\nseg0.ts\n";
    let Playlist::Media(media) = parse_playlist(&base, enc)? else {
        return Err("expected media".into());
    };
    assert_eq!(
        media.unsupported,
        Some(UnsupportedHlsFeature::Encrypted("AES-128".to_owned()))
    );

    let key_none = "#EXTM3U\n#EXT-X-KEY:METHOD=NONE\n#EXTINF:4.0,\nseg0.ts\n";
    let Playlist::Media(media_ok) = parse_playlist(&base, key_none)? else {
        return Err("expected media".into());
    };
    assert_eq!(media_ok.unsupported, None);

    let fmp4 = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4.0,\nseg0.m4s\n";
    let Playlist::Media(media_fmp4) = parse_playlist(&base, fmp4)? else {
        return Err("expected media".into());
    };
    assert_eq!(media_fmp4.unsupported, None);
    assert_eq!(
        media_fmp4.init_map.ok_or("missing init map")?.url,
        base.resolve("init.mp4")?
    );
    assert_eq!(media_fmp4.segments.len(), 1);

    let m4s = "#EXTM3U\n#EXTINF:4.0,\nseg0.m4s\n";
    let Playlist::Media(media_m4s) = parse_playlist(&base, m4s)? else {
        return Err("expected media".into());
    };
    assert_eq!(
        media_m4s.unsupported,
        Some(UnsupportedHlsFeature::NonMpegTsSegment("m4s".to_owned()))
    );
    Ok(())
}

#[test]
fn allows_disguised_extensions_and_blocks_known_non_ts_containers()
-> Result<(), Box<dyn std::error::Error>> {
    let base = HlsUrl::parse_absolute("https://example.test/index.m3u8")?;
    let unsupported =
        |name: &str| -> Result<Option<UnsupportedHlsFeature>, Box<dyn std::error::Error>> {
            let text = format!("#EXTM3U\n#EXTINF:4.0,\n{name}\n");
            let Playlist::Media(media) = parse_playlist(&base, &text)? else {
                return Err("expected media".into());
            };
            Ok(media.unsupported)
        };
    for name in [
        "seg.ts",
        "seg.image",
        "seg.png",
        "seg.jpg",
        "seg.jpeg",
        "seg.gif",
        "seg.webp",
        "seg",
    ] {
        assert_eq!(unsupported(name)?, None, "{name}");
    }
    for (name, ext) in [
        ("seg.mp4", "mp4"),
        ("seg.aac", "aac"),
        ("seg.mp3", "mp3"),
        ("seg.vtt", "vtt"),
        ("seg.webvtt", "webvtt"),
        ("seg.cmfv", "cmfv"),
        ("seg.cmfa", "cmfa"),
        ("seg.m4a", "m4a"),
        ("seg.m4v", "m4v"),
        ("seg.M4S", "m4s"),
    ] {
        assert_eq!(
            unsupported(name)?,
            Some(UnsupportedHlsFeature::NonMpegTsSegment(ext.to_owned())),
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn accepts_repeated_map_but_rejects_changes_and_missing_uri()
-> Result<(), Box<dyn std::error::Error>> {
    let base = HlsUrl::parse_absolute("https://example.test/v/index.m3u8")?;
    for (attrs, supported) in [
        (r#"URI="./init.mp4""#, true),
        (r#"URI="next.mp4""#, false),
        ("", false),
    ] {
        let text = format!(
            "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:2,\n0.m4s\n#EXT-X-MAP:{attrs}\n#EXTINF:2,\n1.m4s\n"
        );
        let Playlist::Media(media) = parse_playlist(&base, &text)? else {
            return Err("expected media".into());
        };
        assert_eq!(
            media.unsupported,
            (!supported).then_some(UnsupportedHlsFeature::InitMap)
        );
        assert_eq!(media.segments.len(), 2);
    }
    Ok(())
}
