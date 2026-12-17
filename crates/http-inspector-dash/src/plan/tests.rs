use http::{HeaderName, HeaderValue};
use http_inspector_exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SINGLE_FILE_SEGMENT_BASE: &str =
    include_str!("../../tests/fixtures/single-file-segment-base.mpd");
const MANIFEST_URL: &str = "https://cdn.example.test/vod/movie.mpd?sig=synthetic";
const MANIFEST: &str = r#"<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT4S">
  <Period>
    <AdaptationSet contentType="video" mimeType="video/mp4" codecs="avc1.4d401f">
      <SegmentTemplate timescale="1" duration="2" initialization="$RepresentationID$/init.mp4" media="$RepresentationID$/$Number$.m4s"/>
      <Representation id="low" bandwidth="100" height="360"/>
      <Representation id="high" bandwidth="900" height="720"/>
    </AdaptationSet>
    <AdaptationSet contentType="audio" mimeType="audio/mp4" codecs="mp4a.40.2" lang="en">
      <Representation id="aud" bandwidth="64">
        <SegmentList><SegmentURL media="https://audio.example.test/a1.m4s"/></SegmentList>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;

#[derive(Clone, Copy)]
struct Reply<'a> {
    status: StatusCode,
    content_type: &'a str,
    body: &'a [u8],
    end: BodyLifecycle,
}

fn exchange(
    session: SessionId,
    method: Method,
    url: &str,
    reply: Reply<'_>,
) -> Result<Exchange, Box<dyn std::error::Error>> {
    let response = ResponseFixture::new(reply.status)
        .header(
            HeaderName::from_static("content-type"),
            HeaderValue::from_str(reply.content_type)?,
        )
        .body(reply.body.to_vec(), reply.end);
    let builder = if url.starts_with("https://") {
        ExchangeBuilder::inspected_https(method, url)?
    } else {
        ExchangeBuilder::http(method, url)?
    };
    Ok(builder.session(session).respond(response)?)
}

fn ok_get(
    session: SessionId,
    url: &str,
    body: &[u8],
) -> Result<Exchange, Box<dyn std::error::Error>> {
    exchange(
        session,
        Method::GET,
        url,
        Reply {
            status: StatusCode::OK,
            content_type: "video/mp4",
            body,
            end: BodyLifecycle::Complete,
        },
    )
}

fn manifest_record(session: SessionId) -> Result<Exchange, Box<dyn std::error::Error>> {
    exchange(
        session,
        Method::GET,
        MANIFEST_URL,
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: MANIFEST.as_bytes(),
            end: BodyLifecycle::Complete,
        },
    )
}

#[test]
fn recognizes_manifest_records() -> TestResult {
    let session = SessionId::next();
    assert!(is_dash_manifest_record(&manifest_record(session)?));
    let by_path = ok_get(session, "https://cdn.example.test/a/stream.MPD?x=1", b"")?;
    assert!(is_dash_manifest_record(&by_path));
    let other = ok_get(session, "https://cdn.example.test/a/stream.m3u8", b"")?;
    assert!(!is_dash_manifest_record(&other));
    let not_found = exchange(
        session,
        Method::GET,
        MANIFEST_URL,
        Reply {
            status: StatusCode::NOT_FOUND,
            content_type: "application/dash+xml",
            body: b"",
            end: BodyLifecycle::Complete,
        },
    )?;
    assert!(!is_dash_manifest_record(&not_found));
    let post = exchange(
        session,
        Method::POST,
        MANIFEST_URL,
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: b"",
            end: BodyLifecycle::Complete,
        },
    )?;
    assert!(!is_dash_manifest_record(&post));
    Ok(())
}

#[test]
fn inspects_manifest_and_picks_best_default() -> TestResult {
    let record = manifest_record(SessionId::next())?;
    let session = inspect_dash_session(&record, None)?;
    assert_eq!(session.source_record_id, record.id());
    assert_eq!(session.manifest.representations.len(), 3);
    assert_eq!(
        session.default_selection,
        DashSelection {
            primary: 1,
            audio: Some(2)
        }
    );
    Ok(())
}

#[test]
fn refuses_incomplete_or_failed_manifest_bodies() -> TestResult {
    let session = SessionId::next();
    let streaming = exchange(
        session,
        Method::GET,
        MANIFEST_URL,
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: MANIFEST.as_bytes(),
            end: BodyLifecycle::Streaming,
        },
    )?;
    assert_eq!(
        inspect_dash_session(&streaming, None).err(),
        Some(DashInspectError::IncompleteManifest)
    );
    let forbidden = exchange(
        session,
        Method::GET,
        MANIFEST_URL,
        Reply {
            status: StatusCode::FORBIDDEN,
            content_type: "application/dash+xml",
            body: MANIFEST.as_bytes(),
            end: BodyLifecycle::Complete,
        },
    )?;
    assert_eq!(
        inspect_dash_session(&forbidden, None).err(),
        Some(DashInspectError::IncompleteManifest)
    );
    let live = exchange(
        session,
        Method::GET,
        MANIFEST_URL,
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: MANIFEST.replace("static", "dynamic").as_bytes(),
            end: BodyLifecycle::Complete,
        },
    )?;
    assert_eq!(
        inspect_dash_session(&live, None).err(),
        Some(DashInspectError::Parse(DashParseError::Unsupported(
            crate::DashUnsupported::Dynamic
        )))
    );
    Ok(())
}

/// Captures of planned URLs that must not be reused: another session,
/// non-200, interrupted body, and a non-GET request.
fn uncacheable_records(session: SessionId) -> Result<Vec<Exchange>, Box<dyn std::error::Error>> {
    let other_session = SessionId::next();
    Ok(vec![
        ok_get(
            other_session,
            "https://cdn.example.test/vod/high/2.m4s",
            b"two",
        )?,
        exchange(
            session,
            Method::GET,
            "https://cdn.example.test/vod/high/2.m4s",
            Reply {
                status: StatusCode::NOT_FOUND,
                content_type: "video/mp4",
                body: b"",
                end: BodyLifecycle::Complete,
            },
        )?,
        exchange(
            session,
            Method::GET,
            "https://audio.example.test/a1.m4s",
            Reply {
                status: StatusCode::OK,
                content_type: "audio/mp4",
                body: b"partial",
                end: BodyLifecycle::Interrupted,
            },
        )?,
        exchange(
            session,
            Method::POST,
            "https://cdn.example.test/vod/high/2.m4s",
            Reply {
                status: StatusCode::OK,
                content_type: "video/mp4",
                body: b"post",
                end: BodyLifecycle::Complete,
            },
        )?,
    ])
}

#[test]
fn plans_cached_and_missing_segments_per_session() -> TestResult {
    let session = SessionId::next();
    let record = manifest_record(session)?;
    let mut records = vec![
        record.clone(),
        ok_get(
            session,
            "https://cdn.example.test/vod/high/init.mp4",
            b"init",
        )?,
        ok_get(session, "https://cdn.example.test/vod/high/1.m4s", b"one")?,
        // A query mismatch is a different resource.
        ok_get(session, "https://cdn.example.test/vod/high/2.m4s?x=1", b"q")?,
    ];
    records.extend(uncacheable_records(session)?);
    let plan_session = inspect_dash_session(&record, None)?;
    let plan = build_download_plan(
        &plan_session,
        plan_session.default_selection,
        &records,
        None,
    )?;

    let roles: Vec<_> = plan
        .primary
        .segments
        .iter()
        .map(|s| (s.role, s.is_cached()))
        .collect();
    assert_eq!(
        roles,
        [
            (DashSegmentRole::Init, true),
            (DashSegmentRole::Media(0), true),
            (DashSegmentRole::Media(1), false),
        ]
    );
    assert_eq!(
        (plan.primary.cached_count, plan.primary.missing_count),
        (2, 1)
    );
    assert_eq!(plan.primary.representation_id, "high");
    let audio = plan.audio.as_ref().ok_or("audio track")?;
    assert_eq!((audio.cached_count, audio.missing_count), (0, 1));
    assert_eq!((plan.cached_count, plan.missing_count), (2, 2));
    assert_eq!(plan.suggested_file_name, "movie-720p.mp4");
    assert_eq!(plan.tracks().count(), 2);
    Ok(())
}

#[test]
fn newest_complete_capture_wins() -> TestResult {
    let session = SessionId::next();
    let record = manifest_record(session)?;
    let older = ok_get(session, "https://cdn.example.test/vod/low/1.m4s", b"old")?;
    let newer = ok_get(session, "https://cdn.example.test/vod/low/1.m4s", b"new")?;
    let records = vec![record.clone(), older, newer.clone()];
    let plan_session = inspect_dash_session(&record, None)?;
    let selection = DashSelection {
        primary: 0,
        audio: None,
    };
    let plan = build_download_plan(&plan_session, selection, &records, None)?;
    let cached = plan
        .primary
        .segments
        .iter()
        .find_map(|segment| match &segment.source {
            DashSegmentSource::Cached(cached) => Some(cached.record_id),
            DashSegmentSource::Fetch => None,
        });
    assert_eq!(cached, Some(newer.id()));
    assert!(plan.audio.is_none());
    Ok(())
}

#[test]
fn rejects_invalid_selection() -> TestResult {
    let record = manifest_record(SessionId::next())?;
    let plan_session = inspect_dash_session(&record, None)?;
    let selection = DashSelection {
        primary: 2,
        audio: None,
    };
    assert_eq!(
        build_download_plan(&plan_session, selection, &[], None).err(),
        Some(DashSelectionError::NotPrimary)
    );
    Ok(())
}

#[test]
fn manual_credentials_bind_to_https_manifest_origin_only() -> TestResult {
    let session = SessionId::next();
    let record = manifest_record(session)?;
    let plan_session = inspect_dash_session(&record, None)?;
    let selection = DashSelection {
        primary: 0,
        audio: Some(2),
    };
    let plan = build_download_plan(&plan_session, selection, &[], None)?;
    assert_eq!(
        plan.manual_credentials_origin().as_deref(),
        Some("https://cdn.example.test")
    );

    // Everything on the manifest origin cached: only the audio CDN is fetched,
    // and a segment origin never becomes the credential origin.
    let records: Vec<Exchange> = ["init.mp4", "1.m4s", "2.m4s"]
        .iter()
        .map(|name| {
            ok_get(
                session,
                &format!("https://cdn.example.test/vod/low/{name}"),
                b"x",
            )
        })
        .collect::<Result<_, _>>()?;
    let plan = build_download_plan(&plan_session, selection, &records, None)?;
    assert_eq!(plan.missing_count, 1);
    assert_eq!(plan.manual_credentials_origin(), None);

    let http_record = exchange(
        session,
        Method::GET,
        "http://cdn.example.test/vod/movie.mpd",
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: MANIFEST.as_bytes(),
            end: BodyLifecycle::Complete,
        },
    )?;
    let http_session = inspect_dash_session(&http_record, None)?;
    let plan = build_download_plan(&http_session, selection, &[], None)?;
    assert_eq!(plan.manual_credentials_origin(), None);
    Ok(())
}

#[test]
fn manual_credentials_origin_pins_mpd_host_for_other_and_mixed_media() -> TestResult {
    let session = SessionId::next();
    let other_only_mpd = r#"<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT4S">
  <BaseURL>https://other.example/media/</BaseURL>
  <Period>
    <AdaptationSet contentType="video" mimeType="video/mp4" codecs="avc1.4d401f">
      <Representation id="v" bandwidth="500"><BaseURL>video.mp4</BaseURL></Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    let record = exchange(
        session,
        Method::GET,
        "https://site.example/vod/manifest.mpd?token=synthetic-signed",
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: other_only_mpd.as_bytes(),
            end: BodyLifecycle::Complete,
        },
    )?;
    let parsed = inspect_dash_session(&record, None)?;
    let plan = build_download_plan(&parsed, parsed.default_selection, &[], None)?;
    assert_eq!(
        plan.manifest_url.as_str(),
        "https://site.example/vod/manifest.mpd?token=synthetic-signed"
    );
    assert_eq!(plan.manual_credentials_origin(), None);

    // Mixed hosts: video at other.example, audio at uppercase + default port of site.example.
    let mixed_mpd = r#"<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT4S">
  <Period>
    <AdaptationSet contentType="video" mimeType="video/mp4" codecs="avc1.4d401f">
      <Representation id="v" bandwidth="500"><BaseURL>https://other.example/video.mp4</BaseURL></Representation>
    </AdaptationSet>
    <AdaptationSet contentType="audio" mimeType="audio/mp4" codecs="mp4a.40.2">
      <Representation id="a" bandwidth="128"><BaseURL>https://SITE.EXAMPLE:443/audio.mp4</BaseURL></Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    let mixed_record = exchange(
        session,
        Method::GET,
        "https://Site.Example:443/vod/mixed.mpd?sig=secret",
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: mixed_mpd.as_bytes(),
            end: BodyLifecycle::Complete,
        },
    )?;
    let mixed_session = inspect_dash_session(&mixed_record, None)?;
    let mixed_plan =
        build_download_plan(&mixed_session, mixed_session.default_selection, &[], None)?;
    assert_eq!(
        mixed_plan.manual_credentials_origin().as_deref(),
        Some("https://site.example")
    );
    Ok(())
}

#[test]
fn manual_credentials_origin_checks_non_default_ports_and_downgrade() -> TestResult {
    let session = SessionId::next();
    let port_mpd = r#"<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT4S">
  <Period>
    <AdaptationSet contentType="video" mimeType="video/mp4" codecs="avc1.4d401f">
      <Representation id="v-same-port" bandwidth="500"><BaseURL>https://SITE.EXAMPLE:8443/v.mp4</BaseURL></Representation>
      <Representation id="v-default-port" bandwidth="400"><BaseURL>https://site.example/v.mp4</BaseURL></Representation>
      <Representation id="v-http" bandwidth="300"><BaseURL>http://site.example:8443/v.mp4</BaseURL></Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    let port_record = exchange(
        session,
        Method::GET,
        "https://Site.Example:8443/vod/port.mpd",
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: port_mpd.as_bytes(),
            end: BodyLifecycle::Complete,
        },
    )?;
    let port_session = inspect_dash_session(&port_record, None)?;
    let same_port = build_download_plan(
        &port_session,
        DashSelection {
            primary: 0,
            audio: None,
        },
        &[],
        None,
    )?;
    assert_eq!(
        same_port.manual_credentials_origin().as_deref(),
        Some("https://site.example:8443")
    );
    for idx in [1, 2] {
        let different = build_download_plan(
            &port_session,
            DashSelection {
                primary: idx,
                audio: None,
            },
            &[],
            None,
        )?;
        assert_eq!(different.manual_credentials_origin(), None);
    }
    Ok(())
}

#[test]
fn plans_single_file_segment_base_with_whole_role() -> TestResult {
    let session = SessionId::next();
    let record = exchange(
        session,
        Method::GET,
        "https://site.example/vod/on-demand.mpd?sig=synthetic",
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: SINGLE_FILE_SEGMENT_BASE.as_bytes(),
            end: BodyLifecycle::Complete,
        },
    )?;
    let parsed = inspect_dash_session(&record, None)?;
    let cached_audio = ok_get(
        session,
        "https://site.example/vod/media/audio-en.mp4",
        b"ftyp-audio",
    )?;
    let plan = build_download_plan(
        &parsed,
        parsed.default_selection,
        &[record, cached_audio],
        None,
    )?;
    assert_eq!(plan.primary.segments.len(), 1);
    assert_eq!(
        plan.primary
            .segments
            .first()
            .map(|s| (s.role, s.is_cached())),
        Some((DashSegmentRole::Whole, false))
    );
    let audio = plan.audio.as_ref().ok_or("audio track")?;
    assert_eq!(audio.segments.len(), 1);
    assert_eq!(
        audio.segments.first().map(|s| (s.role, s.is_cached())),
        Some((DashSegmentRole::Whole, true))
    );
    assert_eq!((plan.cached_count, plan.missing_count), (1, 1));
    assert_eq!(
        plan.manual_credentials_origin().as_deref(),
        Some("https://site.example")
    );
    Ok(())
}

#[test]
fn plan_debug_hides_urls() -> TestResult {
    let session = SessionId::next();
    let record = exchange(
        session,
        Method::GET,
        "https://cdn.example.test/vod/movie.mpd?token=synthetic-signed-secret&exp=999",
        Reply {
            status: StatusCode::OK,
            content_type: "application/dash+xml",
            body: MANIFEST.as_bytes(),
            end: BodyLifecycle::Complete,
        },
    )?;
    let cached = ok_get(
        session,
        "https://cdn.example.test/vod/high/init.mp4",
        b"init",
    )?;
    let plan_session = inspect_dash_session(&record, None)?;
    let plan = build_download_plan(
        &plan_session,
        plan_session.default_selection,
        &[record, cached],
        None,
    )?;
    let first_source = plan
        .primary
        .segments
        .first()
        .map_or_default(|s| format!("{:?}", s.source));
    for debug in [
        format!("{plan:?}"),
        format!("{plan_session:?}"),
        first_source,
    ] {
        assert!(!debug.contains("example.test"), "{debug}");
        assert!(!debug.contains("synthetic"), "{debug}");
        assert!(!debug.contains("token="), "{debug}");
    }
    Ok(())
}

#[test]
fn playback_distinguishes_live_windows_from_manual_and_static_plans() -> TestResult {
    let session = SessionId::next();
    let (vod, live) = inspect_playback_session(&manifest_record(session)?, None)?;
    assert!(!live);
    assert_eq!(vod.manifest.duration_ms, Some(4000));
    let dynamic = MANIFEST
        .replace(
            r#"type="static" mediaPresentationDuration="PT4S""#,
            r#"type="dynamic""#,
        )
        .replace(r#"duration="2" "#, "")
        .replace(
            r#"media="$RepresentationID$/$Number$.m4s"/>"#,
            r#"media="$RepresentationID$/$Time$.m4s">
          <SegmentTimeline><S t="40" d="2" r="1"/></SegmentTimeline>
        </SegmentTemplate>"#,
        );
    let window = ok_get(session, MANIFEST_URL, dynamic.as_bytes())?;
    assert!(matches!(
        inspect_dash_session(&window, None),
        Err(DashInspectError::Parse(DashParseError::Unsupported(
            crate::DashUnsupported::Dynamic
        )))
    ));
    let (plan, live) = inspect_playback_session(&window, None)?;
    assert!(live);
    assert_eq!(plan.manifest.duration_ms, None);
    let [low, _, audio] = plan.manifest.representations.as_slice() else {
        return Err("missing live representations".into());
    };
    assert_eq!(low.segments.len(), 2);
    assert_eq!(
        low.segments.last().map(|segment| &segment.url),
        Some(&HlsUrl::parse_absolute(
            "https://cdn.example.test/vod/low/42.m4s"
        )?)
    );
    assert_eq!(audio.segments.len(), 1);
    for invalid in [
        dynamic.replace(r#"r="1""#, r#"r="-2""#),
        dynamic.replace(r#"r="1""#, r#"r="20000""#),
        dynamic.replace("<Period>", "<Period><ContentProtection/>"),
        dynamic.replace("</Period>", "</Period><Period/>"),
    ] {
        let record = ok_get(session, MANIFEST_URL, invalid.as_bytes())?;
        assert!(inspect_playback_session(&record, None).is_err());
    }
    Ok(())
}

#[test]
fn empty_automatic_origins_deny_missing_segments_even_if_counts_are_wrong() -> TestResult {
    use crate::{DashDownloadConfig, DashDownloadError, DashDownloadOutcome, start_dash_download};

    let record = manifest_record(SessionId::next())?;
    let inspected = inspect_dash_session(&record, None)?;
    let selection = DashSelection {
        audio: None,
        ..inspected.default_selection
    };
    let mut plan = build_download_plan(&inspected, selection, &[], None)?;
    plan.missing_count = 0;
    let dir = tempfile::tempdir()?;
    let config =
        DashDownloadConfig::new(plan, dir.path().to_owned(), None).with_automatic_origins(vec![]);
    let outcome = start_dash_download(config, || {})?.wait();
    assert!(matches!(outcome,
        DashDownloadOutcome::Failed(DashDownloadError::Transfer {detail, .. })
        if detail.contains("origin not approved")));
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

const OPEN_NUMBER: &str = r#"<MPD type="dynamic">
  <BaseURL>https://video.test:8443/live/</BaseURL>
  <Period>
    <SegmentTemplate timescale="1000" startNumber="7" initialization="$RepresentationID$/init.mp4"/>
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <SegmentTemplate duration="2000" media="$RepresentationID$/$Bandwidth$/seg-$Number%09d$.m4s?sig=private"/>
      <Representation id="720" bandwidth="800000"><BaseURL>channel/</BaseURL></Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;

#[test]
fn open_live_template_matches_exact_observed_urls_without_expanding_a_range() -> TestResult {
    let session = SessionId::next();
    let record = ok_get(session, MANIFEST_URL, OPEN_NUMBER.as_bytes())?;
    assert!(inspect_dash_session(&record, None).is_err());
    let (observed, live) = inspect_playback_session(&record, None)?;
    assert!(live);
    assert!(!format!("{observed:?}").contains("private"));
    let mut rep = observed
        .manifest
        .representations
        .into_iter()
        .next()
        .ok_or("missing rep")?;
    assert_eq!(rep.segments.len(), 0);
    assert!(rep.is_open_template());
    assert_eq!(
        rep.init.as_ref().map(|s| s.url.as_str()),
        Some("https://video.test:8443/live/channel/720/init.mp4")
    );
    let exact = "https://video.test:8443/live/channel/720/800000/seg-001234567.m4s?sig=private";
    let url = HlsUrl::parse_absolute(exact)?;
    let segment = rep.observed_segment(&url)?.ok_or("not matched")?;
    assert_eq!(
        (segment.index, segment.duration_ms),
        (1_234_560, Some(2000))
    );
    assert_eq!(segment.url.as_str(), exact);
    for invalid in [
        exact.replace("private", "other"),
        exact.replace(":8443", ""),
        exact.replace("720", "360"),
        exact.replace("800000", "900000"),
        exact.replace("001234567", "000000006"),
        exact.replace("001234567", "1234567"),
        exact.replace("001234567", "0001234567"),
        exact.replace("001234567", "+01234567"),
        exact.replace("001234567", "18446744073709551615"),
        exact.replace("https:", "http:"),
    ] {
        assert!(
            rep.observed_segment(&HlsUrl::parse_absolute(&invalid)?)?
                .is_none()
        );
    }
    let limited = OPEN_NUMBER.replace(
        r#"startNumber="7""#,
        r#"startNumber="7" endNumber="1234566""#,
    );
    let limited = ok_get(session, MANIFEST_URL, limited.as_bytes())?;
    let (bounded, _) = inspect_playback_session(&limited, None)?;
    let only = bounded
        .manifest
        .representations
        .first()
        .ok_or("missing rep")?;
    assert!(only.observed_segment(&url)?.is_none());
    rep.segments.resize(20_000, segment);
    assert_eq!(
        rep.observed_segment(&url),
        Err(crate::DashLimit::SegmentsPerRepresentation)
    );
    Ok(())
}

#[test]
fn observed_templates_still_reject_static_unbounded_protected_or_ambiguous_input() -> TestResult {
    for invalid in [
        OPEN_NUMBER.replace("dynamic", "static"),
        OPEN_NUMBER.replace("<Period>", "<Period><ContentProtection/>"),
        OPEN_NUMBER.replace("$Number%09d$", "$Number$-$Number$"),
        OPEN_NUMBER
            .replace("video.test", "$Number$.test")
            .replace("seg-$Number%09d$", "seg"),
        OPEN_NUMBER.replace("$Number%09d$", "#$Number$"),
        OPEN_NUMBER.replace(r#"duration="2000""#, r#"duration="0""#),
    ] {
        let record = ok_get(SessionId::next(), MANIFEST_URL, invalid.as_bytes())?;
        assert!(inspect_playback_session(&record, None).is_err());
    }
    Ok(())
}

#[test]
fn open_live_timeline_rejects_off_grid_or_earlier_times() -> TestResult {
    let xml = OPEN_NUMBER.replace("$Number%09d$", "$Time$").replace(
        r#"sig=private"/>"#,
        r#"sig=private"><SegmentTimeline><S t="9000" d="2000" r="-1"/></SegmentTimeline></SegmentTemplate>"#);
    let record = ok_get(SessionId::next(), MANIFEST_URL, xml.as_bytes())?;
    let (observed, live) = inspect_playback_session(&record, None)?;
    assert!(live);
    let rep = observed
        .manifest
        .representations
        .first()
        .ok_or("missing rep")?;
    for (value, index) in [
        (7000, None),
        (9000, Some(0)),
        (9001, None),
        (1_001_009_000, Some(500_500)),
    ] {
        let url = HlsUrl::parse_absolute(&format!(
            "https://video.test:8443/live/channel/720/800000/seg-{value}.m4s?sig=private"
        ))?;
        assert_eq!(
            rep.observed_segment(&url)?.map(|segment| segment.index),
            index
        );
    }
    Ok(())
}
