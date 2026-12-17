use std::path::PathBuf;
use std::sync::Arc;

use http::{Method, StatusCode};
use http_inspector_exchange::{
    BodyLifecycle, Exchange, ExchangeBuilder, ResponseFixture, SessionId,
};

use super::*;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SIMPLE_MPD: &[u8] = br#"<?xml version="1.0" encoding="utf-8"?>
<MPD type="static" mediaPresentationDuration="PT2S">
  <Period id="0">
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <Representation id="v1" bandwidth="500000" width="320" height="180">
        <SegmentTemplate initialization="init-v.m4s" media="seg-v-$Number$.m4s" duration="1" startNumber="1" />
      </Representation>
    </AdaptationSet>
    <AdaptationSet contentType="audio" mimeType="audio/mp4">
      <Representation id="a1" bandwidth="64000">
        <SegmentTemplate initialization="init-a.m4s" media="seg-a-$Number$.m4s" duration="1" startNumber="1" />
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;

fn captured_http(session: SessionId, url: &str, body: &[u8]) -> TestResult<Exchange> {
    Ok(ExchangeBuilder::http(Method::GET, url)?
        .session(session)
        .respond(
            ResponseFixture::new(StatusCode::OK).body(body.to_vec(), BodyLifecycle::Complete),
        )?)
}

fn captured_https(session: SessionId, url: &str, body: &[u8]) -> TestResult<Exchange> {
    Ok(ExchangeBuilder::inspected_https(Method::GET, url)?
        .session(session)
        .respond(
            ResponseFixture::new(StatusCode::OK).body(body.to_vec(), BodyLifecycle::Complete),
        )?)
}

#[test]
fn inspect_and_build_plan_reuses_complete_session_captures_only() -> TestResult {
    let session = SessionId::next();
    let other_session = SessionId::next();
    let mpd = captured_http(session, "http://cdn.test/vod/demo.mpd", SIMPLE_MPD)?;
    let init_v = captured_http(session, "http://cdn.test/vod/init-v.m4s", b"init")?;
    let seg_v1_partial = ExchangeBuilder::http(Method::GET, "http://cdn.test/vod/seg-v-1.m4s")?
        .session(session)
        .respond(
            ResponseFixture::new(StatusCode::PARTIAL_CONTENT)
                .body(b"part".to_vec(), BodyLifecycle::Complete),
        )?;
    let seg_v2_other_session =
        captured_http(other_session, "http://cdn.test/vod/seg-v-2.m4s", b"other")?;

    assert!(is_dash_manifest_record(&mpd));
    assert!(!is_dash_manifest_record(&init_v));

    let inspected = inspect_captured(&mpd, &Storage::unavailable())?;
    let plan = build_plan(
        &inspected,
        inspected.default_selection,
        &[mpd, init_v, seg_v1_partial, seg_v2_other_session],
        &Storage::unavailable(),
    )?;
    assert_eq!(plan.cached_count, 1);
    assert_eq!(plan.missing_count, 5);
    assert_eq!(manual_origin(&plan), None);
    Ok(())
}

#[test]
fn manual_origin_and_validation_enforce_manifest_https_origin() -> TestResult {
    let session = SessionId::next();
    let mpd = captured_https(
        session,
        "https://media.test/vod/demo.mpd?sig=secret-query-value",
        SIMPLE_MPD,
    )?;
    let inspected = inspect_captured(&mpd, &Storage::unavailable())?;
    let plan = build_plan(
        &inspected,
        inspected.default_selection,
        &[mpd],
        &Storage::unavailable(),
    )?;
    assert_eq!(manual_origin(&plan).as_deref(), Some("https://media.test"));
    assert!(!format!("{inspected:?}").contains("secret-query-value"));
    assert!(!format!("{plan:?}").contains("secret-query-value"));

    let attempt = |origin: &str, cookie: &str, authorization: &str| {
        let auth = ManualAuth {
            displayed_origin: origin.to_owned(),
            cookie: cookie.to_owned(),
            authorization: authorization.to_owned(),
        };
        assert!(!format!("{auth:?}").contains("synthetic-secret"));
        start_download_with_manual(
            plan.clone(),
            PathBuf::new(),
            None,
            &Storage::unavailable(),
            Arc::new(|| {}),
            auth,
        )
    };

    assert!(matches!(
        attempt("https://media.test", "a=1\r\nX: y", ""),
        Err(DashStartError::Credentials(
            ManualCredentialsError::InvalidCookie
        ))
    ));
    assert!(matches!(
        attempt("https://media.test", "", "Bearer synthetic-secret\n"),
        Err(DashStartError::Credentials(
            ManualCredentialsError::InvalidAuthorization
        ))
    ));
    assert!(matches!(
        attempt("https://other.test", "sid=1", "Bearer synthetic-secret"),
        Err(DashStartError::Credentials(
            ManualCredentialsError::OriginMismatch
        ))
    ));
    Ok(())
}

#[test]
fn manual_start_rejects_non_blank_credentials_for_http_plan() -> TestResult {
    let session = SessionId::next();
    let mpd = captured_http(session, "http://media.test/vod/demo.mpd", SIMPLE_MPD)?;
    let inspected = inspect_captured(&mpd, &Storage::unavailable())?;
    let plan = build_plan(
        &inspected,
        inspected.default_selection,
        &[mpd],
        &Storage::unavailable(),
    )?;
    assert_eq!(manual_origin(&plan), None);
    let auth = ManualAuth {
        displayed_origin: "https://media.test".to_owned(),
        cookie: "sid=synthetic".to_owned(),
        authorization: String::new(),
    };
    let result = start_download_with_manual(
        plan,
        PathBuf::new(),
        None,
        &Storage::unavailable(),
        Arc::new(|| {}),
        auth,
    );
    assert!(matches!(
        result,
        Err(DashStartError::Credentials(
            ManualCredentialsError::NotEligible
        ))
    ));
    Ok(())
}
