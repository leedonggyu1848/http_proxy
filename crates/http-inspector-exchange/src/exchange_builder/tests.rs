use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{StatusCode, Version};

use super::*;
use crate::exchange::{BodyPreview, BodyRetention, CapturedResponse, Timing, TunnelState};

type TestResult = Result<(), FixtureError>;

const ALL_STAGES: [FailureStage; 9] = [
    FailureStage::Request,
    FailureStage::Connect,
    FailureStage::ConnectTimeout,
    FailureStage::Response,
    FailureStage::ResponseTimeout,
    FailureStage::Upgrade,
    FailureStage::ClientTls,
    FailureStage::UpstreamTls,
    FailureStage::Tunnel,
];

fn get() -> Result<ExchangeBuilder, FixtureError> {
    ExchangeBuilder::http(Method::GET, "http://example.test/")
}

fn response_of(exchange: &Exchange) -> Option<&CapturedResponse> {
    match exchange.outcome() {
        Outcome::Response(response) => Some(response),
        _ => None,
    }
}

#[test]
fn redacts_and_bounds_request_heads_like_the_capture_path() -> TestResult {
    let long_target = format!("http://example.test/{}", "a".repeat(8 * 1024));
    let exchange = ExchangeBuilder::http(Method::GET, long_target)?
        .header(
            AUTHORIZATION,
            HeaderValue::from_static("Bearer secret-token"),
        )
        .in_flight()?;
    let request = exchange.request();
    assert_eq!(
        request.headers().get("authorization").next(),
        Some("[REDACTED]")
    );
    assert_eq!(
        request.auth_schemes(),
        [crate::exchange::AuthScheme::Bearer]
    );
    assert!(request.target().ends_with('…'));
    assert!(request.target_truncated());
    assert!(exchange.outcome().is_in_flight());
    assert!(request.body().is_none());
    assert_eq!(exchange.timing(), Timing::default());
    Ok(())
}

#[test]
fn keeps_short_request_targets_unmarked() -> TestResult {
    let exchange = get()?.in_flight()?;
    assert!(!exchange.request().target_truncated());
    Ok(())
}

#[test]
fn forwards_an_empty_request_body_before_a_response() -> TestResult {
    let exchange = get()?.respond(ResponseFixture::new(StatusCode::NO_CONTENT))?;
    let body = exchange.request().body().and_then(BodyPreview::snapshot);
    assert_eq!(
        body.map(|body| body.lifecycle()),
        Some(BodyLifecycle::Complete)
    );
    assert_eq!(exchange.timing().connect(), Some(Duration::ZERO));
    assert_eq!(
        response_of(&exchange).map(CapturedResponse::reason),
        Some("No Content")
    );
    assert!(!exchange.is_live());
    Ok(())
}

#[test]
fn keeps_response_bodies_streaming_or_truncated() -> TestResult {
    let streaming = get()?
        .respond(ResponseFixture::new(StatusCode::OK).body("partial", BodyLifecycle::Streaming))?;
    assert!(streaming.is_live());
    assert_eq!(streaming.received_bytes(), Some(7));

    let large = vec![b'x'; BODY_PREVIEW_BYTES + 1];
    let truncated = get()?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
            .body(large, BodyLifecycle::Complete),
    )?;
    let snapshot = response_of(&truncated).and_then(|response| response.body().snapshot());
    assert_eq!(
        snapshot.map(|body| body.retention()),
        Some(BodyRetention::Truncated)
    );
    Ok(())
}

#[test]
fn attaches_the_request_body_only_once_forwarding_began() -> TestResult {
    let post = || ExchangeBuilder::http(Method::POST, "http://example.test/");
    let before = post()?
        .request_body("a=1", BodyLifecycle::Complete)
        .fail(FailureStage::Connect, "refused")?;
    assert!(before.request().body().is_none());
    assert_eq!(before.timing().connect(), None);

    let after = post()?
        .request_body("a=1", BodyLifecycle::Complete)
        .fail(FailureStage::ResponseTimeout, "no response")?;
    assert!(after.request().body().is_some());
    assert!(after.outcome().is_failure());
    assert_eq!(after.timing().connect(), Some(Duration::ZERO));
    Ok(())
}

#[test]
fn records_a_connect_time_only_after_connecting() -> TestResult {
    let connect = Duration::from_millis(7);
    let https = || ExchangeBuilder::inspected_https(Method::GET, "https://example.test/");
    for stage in [
        FailureStage::Request,
        FailureStage::Connect,
        FailureStage::ConnectTimeout,
    ] {
        let failed = get()?.connect_time(connect).fail(stage, "failed")?;
        assert_eq!(failed.timing().connect(), None, "{stage}");
    }
    let tls = https()?
        .connect_time(connect)
        .fail(FailureStage::UpstreamTls, "bad certificate")?;
    assert_eq!(tls.timing().connect(), None);
    for unforwarded in [
        get()?.connect_time(connect).in_flight()?,
        ExchangeBuilder::connect("example.test:443")
            .connect_time(connect)
            .fail(FailureStage::Connect, "refused")?,
        ExchangeBuilder::connect("example.test:443")
            .connect_time(connect)
            .inspection_established()?,
    ] {
        assert_eq!(unforwarded.timing().connect(), None);
    }
    let responded = https()?
        .connect_time(connect)
        .respond(ResponseFixture::new(StatusCode::OK))?;
    assert_eq!(responded.timing().connect(), Some(connect));
    let tunnel = ExchangeBuilder::connect("example.test:443")
        .connect_time(connect)
        .tunnel(0, 0, TunnelState::Closed)?;
    assert_eq!(tunnel.timing().connect(), Some(connect));
    Ok(())
}

#[test]
fn refuses_connect_on_the_http_paths() {
    assert_eq!(
        ExchangeBuilder::http(Method::CONNECT, "example.test:443").err(),
        Some(FixtureError::ConnectMethod)
    );
    assert_eq!(
        ExchangeBuilder::inspected_https(Method::CONNECT, "https://example.test/").err(),
        Some(FixtureError::ConnectMethod)
    );
}

#[test]
fn accepts_only_the_failure_stages_each_path_reports() -> TestResult {
    let accepted = |result: Result<Exchange, FixtureError>| match result {
        Ok(exchange) => Ok(exchange.outcome().is_failure()),
        Err(FixtureError::FailureStage { .. }) => Ok(false),
        Err(error) => Err(error),
    };
    for stage in ALL_STAGES {
        let plain = accepted(get()?.fail(stage, "failed"))?;
        let inspected = accepted(
            ExchangeBuilder::inspected_https(Method::GET, "https://example.test/")?
                .fail(stage, "failed"),
        )?;
        let connect = accepted(ExchangeBuilder::connect("example.test:443").fail(stage, "failed"))?;
        let tunnel = accepted(ExchangeBuilder::connect("example.test:443").tunnel(
            0,
            0,
            TunnelState::Failed {
                stage,
                message: "failed".to_owned(),
            },
        ))?;
        let http_stage = matches!(
            stage,
            FailureStage::Request
                | FailureStage::Connect
                | FailureStage::ConnectTimeout
                | FailureStage::Response
                | FailureStage::ResponseTimeout
        );
        assert_eq!(plain, http_stage, "plain {stage}");
        assert_eq!(
            inspected,
            http_stage || stage == FailureStage::UpstreamTls,
            "inspected {stage}"
        );
        assert_eq!(
            connect,
            matches!(
                stage,
                FailureStage::Request
                    | FailureStage::Connect
                    | FailureStage::ConnectTimeout
                    | FailureStage::Upgrade
                    | FailureStage::ClientTls
            ),
            "CONNECT {stage}"
        );
        assert_eq!(
            tunnel,
            matches!(stage, FailureStage::Upgrade | FailureStage::Tunnel),
            "tunnel {stage}"
        );
    }
    Ok(())
}

#[test]
fn refuses_targets_the_proxy_would_not_forward() -> TestResult {
    let origin_form = || ExchangeBuilder::http(Method::GET, "/path");
    assert!(
        origin_form()?
            .fail(FailureStage::Request, "bad target")
            .is_ok()
    );
    assert!(origin_form()?.in_flight().is_ok());
    assert!(matches!(
        origin_form()?.respond(ResponseFixture::new(StatusCode::OK)),
        Err(FixtureError::Target { .. })
    ));
    assert!(matches!(
        origin_form()?.fail(FailureStage::Connect, "refused"),
        Err(FixtureError::Target { .. })
    ));
    assert!(matches!(
        origin_form()?
            .request_body("", BodyLifecycle::Complete)
            .cancel(),
        Err(FixtureError::Target { .. })
    ));
    assert!(matches!(
        ExchangeBuilder::inspected_https(Method::GET, "http://example.test/"),
        Err(FixtureError::Target { .. })
    ));

    let no_authority = || ExchangeBuilder::connect("/");
    assert!(
        no_authority()
            .fail(FailureStage::Request, "no authority")
            .is_ok()
    );
    assert!(matches!(
        no_authority().tunnel(0, 0, TunnelState::Open),
        Err(FixtureError::Target { .. })
    ));
    assert!(matches!(
        no_authority().inspection_established(),
        Err(FixtureError::Target { .. })
    ));
    Ok(())
}

#[test]
fn refuses_responses_the_proxy_cannot_receive() -> TestResult {
    assert_eq!(
        get()?
            .respond(ResponseFixture::new(StatusCode::OK).version(Version::HTTP_2))
            .err(),
        Some(FixtureError::Version(Version::HTTP_2))
    );
    assert_eq!(
        get()?
            .respond(ResponseFixture::new(StatusCode::CONTINUE))
            .err(),
        Some(FixtureError::InformationalStatus(StatusCode::CONTINUE))
    );
    assert!(
        get()?
            .respond(ResponseFixture::new(StatusCode::SWITCHING_PROTOCOLS))
            .is_ok()
    );
    let with_body = |status| ResponseFixture::new(status).body("x", BodyLifecycle::Complete);
    for status in [StatusCode::NO_CONTENT, StatusCode::NOT_MODIFIED] {
        assert!(matches!(
            get()?.respond(with_body(status)),
            Err(FixtureError::UnexpectedBody { .. })
        ));
    }
    assert!(matches!(
        ExchangeBuilder::http(Method::HEAD, "http://example.test/")?
            .respond(with_body(StatusCode::OK)),
        Err(FixtureError::UnexpectedBody { .. })
    ));
    assert!(get()?.respond(with_body(StatusCode::OK)).is_ok());
    Ok(())
}

#[test]
fn records_client_and_upstream_versions_on_inspected_https() -> TestResult {
    let inspected = || ExchangeBuilder::inspected_https(Method::GET, "https://example.test/");
    let h2 = inspected()?
        .request_version(Version::HTTP_2)
        .respond(ResponseFixture::new(StatusCode::OK).version(Version::HTTP_2))?;
    assert_eq!(h2.request().version(), Version::HTTP_2);
    assert_eq!(
        response_of(&h2).map(CapturedResponse::version),
        Some(Version::HTTP_2)
    );

    let mixed = inspected()?
        .request_version(Version::HTTP_2)
        .respond(ResponseFixture::new(StatusCode::OK))?;
    assert_eq!(mixed.request().version(), Version::HTTP_2);
    assert_eq!(
        response_of(&mixed).map(CapturedResponse::version),
        Some(Version::HTTP_11)
    );
    assert_eq!(get()?.in_flight()?.request().version(), Version::HTTP_11);
    Ok(())
}

#[test]
fn refuses_request_versions_unsupported_by_the_route() -> TestResult {
    let plain_h2 = || get().map(|builder| builder.request_version(Version::HTTP_2));
    assert_eq!(
        plain_h2()?.in_flight().err(),
        Some(FixtureError::RequestVersion(Version::HTTP_2))
    );
    assert_eq!(
        plain_h2()?
            .respond(ResponseFixture::new(StatusCode::OK))
            .err(),
        Some(FixtureError::RequestVersion(Version::HTTP_2))
    );
    assert_eq!(
        plain_h2()?.fail(FailureStage::Request, "invalid").err(),
        Some(FixtureError::RequestVersion(Version::HTTP_2))
    );
    assert_eq!(
        plain_h2()?.cancel().err(),
        Some(FixtureError::RequestVersion(Version::HTTP_2))
    );
    assert_eq!(
        plain_h2()?.stop().err(),
        Some(FixtureError::RequestVersion(Version::HTTP_2))
    );
    assert_eq!(
        ExchangeBuilder::inspected_https(Method::GET, "https://example.test/")?
            .request_version(Version::HTTP_3)
            .in_flight()
            .err(),
        Some(FixtureError::RequestVersion(Version::HTTP_3))
    );
    Ok(())
}

#[test]
fn records_replays_cancellations_and_stops() -> TestResult {
    let original = get()?.cancel()?;
    assert!(matches!(original.outcome(), Outcome::Cancelled));
    let replay = get()?.replay_of(original.id()).stop()?;
    assert_eq!(replay.replay_of(), Some(original.id()));
    assert!(matches!(replay.outcome(), Outcome::Incomplete));
    assert_ne!(replay.id(), original.id());
    assert_eq!(replay.session(), original.session());
    Ok(())
}

#[test]
fn builds_connect_tunnels_in_every_state() -> TestResult {
    let connect = || ExchangeBuilder::connect("example.test:443");
    let open = connect().tunnel(3, 5, TunnelState::Open)?;
    assert_eq!(open.source(), CaptureSource::Connect);
    assert!(open.is_live());
    assert_eq!(open.received_bytes(), Some(5));

    let failed = connect().tunnel(
        0,
        0,
        TunnelState::Failed {
            stage: FailureStage::Tunnel,
            message: "reset".to_owned(),
        },
    )?;
    assert!(failed.outcome().is_failure());
    assert!(!failed.is_live());
    assert_eq!(
        connect()
            .tunnel(
                4,
                0,
                TunnelState::Failed {
                    stage: FailureStage::Upgrade,
                    message: "closed".to_owned(),
                },
            )
            .err(),
        Some(FixtureError::BytesBeforeUpgrade)
    );

    let inspected = connect().inspection_established()?;
    assert!(matches!(
        inspected.outcome(),
        Outcome::InspectionEstablished
    ));
    assert_eq!(inspected.timing().connect(), None);
    Ok(())
}
