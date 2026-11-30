use std::error::Error;

use http::header::CONTENT_TYPE;
use http::{HeaderValue, Method, StatusCode};
use serde_json::json;

use super::*;
use crate::endpoint_schema::FieldShape;
use http_inspector_content::format::BodyFormat;
use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};
use http_inspector_exchange::{MemoryBodySource, ReadBodyOutcome};

type TestResult = Result<(), Box<dyn Error>>;

/// A finished `POST` whose request and response bodies have `content_type`.
fn exchange(content_type: &'static str) -> Result<Exchange, Box<dyn Error>> {
    let media = HeaderValue::from_static(content_type);
    Ok(
        ExchangeBuilder::http(Method::POST, "http://api.example.test/users/42")?
            .header(CONTENT_TYPE, media.clone())
            .request_body("preview", BodyLifecycle::Complete)
            .respond(
                ResponseFixture::new(StatusCode::OK)
                    .header(CONTENT_TYPE, media)
                    .body("preview", BodyLifecycle::Complete),
            )?,
    )
}

fn response_analysis(observation: &EndpointObservation) -> Option<&BodyAnalysis> {
    match &observation.response {
        ResponseObservation::Received { body, .. } => Some(&body.analysis),
        ResponseObservation::Missing => None,
    }
}

#[test]
fn structured_bodies_are_described_from_the_body_source() -> TestResult {
    let exchange = exchange("application/json")?;
    let bodies = MemoryBodySource::new()
        .with_body(exchange.id(), BodySide::Request, r#"{"name":"SECRET"}"#)
        .with_body(exchange.id(), BodySide::Response, r#"{"id":7}"#);

    let observation = observe_exchange(&exchange, &bodies);

    assert_eq!(
        observation.request_body.analysis,
        BodyAnalysis::Fields(FieldShape::from_json(&json!({ "name": "value" })))
    );
    assert_eq!(
        response_analysis(&observation),
        Some(&BodyAnalysis::Fields(FieldShape::from_json(
            &json!({ "id": 0 })
        )))
    );
    assert_eq!(
        observation.request_body.content_type.as_deref(),
        Some("application/json")
    );
    Ok(())
}

#[test]
fn unreadable_bodies_are_excluded_with_the_source_reason() -> TestResult {
    let exchange = exchange("application/json")?;
    let bodies = MemoryBodySource::new()
        .with_outcome(
            exchange.id(),
            BodySide::Request,
            ReadBodyOutcome::DecodeFailed,
        )
        .with_body(
            exchange.id(),
            BodySide::Response,
            vec![b' '; MAX_ANALYZED_BODY_BYTES + 1],
        );

    let observation = observe_exchange(&exchange, &bodies);
    assert_eq!(
        observation.request_body.analysis,
        BodyAnalysis::Excluded(ExclusionReason::DecodeFailed)
    );
    assert_eq!(
        response_analysis(&observation),
        Some(&BodyAnalysis::Excluded(ExclusionReason::TooLarge))
    );

    let missing = observe_exchange(&exchange, &MemoryBodySource::new());
    assert_eq!(
        missing.request_body.analysis,
        BodyAnalysis::Excluded(ExclusionReason::Unavailable)
    );
    Ok(())
}

#[test]
fn bodies_without_field_structure_are_not_read() -> TestResult {
    let exchange = exchange("text/html")?;
    let observation = observe_exchange(&exchange, &MemoryBodySource::new());
    assert_eq!(
        observation.request_body.analysis,
        BodyAnalysis::Unstructured
    );
    assert_eq!(
        response_analysis(&observation),
        Some(&BodyAnalysis::Unstructured)
    );
    Ok(())
}

#[test]
fn custom_headers_skip_standard_credential_and_fetch_metadata_names() {
    assert!(is_custom_header("x-request-id"));
    assert!(is_custom_header("x-client-version"));
    assert!(!is_custom_header("user-agent"));
    assert!(!is_custom_header("cookie"));
    assert!(!is_custom_header("x-api-key"));
    assert!(!is_custom_header("sec-fetch-mode"));
    assert_eq!(bounded(&"x".repeat(100)).len(), MAX_HEADER_NAME_BYTES);
}

/// What the Map detail panel makes of a body of a Body tab format.
#[derive(Debug, Eq, PartialEq)]
enum MapReading {
    Fields,
    Parts,
    Unstructured,
}

impl MapReading {
    fn expected_for(format: BodyFormat) -> Self {
        match format {
            BodyFormat::Json | BodyFormat::Form => Self::Fields,
            BodyFormat::Multipart => Self::Parts,
            BodyFormat::Css
            | BodyFormat::Markup
            | BodyFormat::Xml
            | BodyFormat::JavaScript
            | BodyFormat::Text => Self::Unstructured,
        }
    }

    fn of(analysis: &BodyAnalysis) -> Option<Self> {
        match analysis {
            BodyAnalysis::Fields(_) => Some(Self::Fields),
            BodyAnalysis::Parts(_) => Some(Self::Parts),
            BodyAnalysis::Unstructured => Some(Self::Unstructured),
            BodyAnalysis::Empty | BodyAnalysis::Excluded(_) | BodyAnalysis::Invalid => None,
        }
    }
}

#[test]
fn body_tab_and_map_classify_bodies_alike() {
    let late_json = [
        vec![b' '; content_detect::SNIFF_BYTES],
        br#"{"a":1}"#.to_vec(),
    ]
    .concat();
    let multipart = b"--B\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nx\r\n--B--";
    for (content_type, body, expected) in [
        (
            Some("application/json"),
            &br#"{"a":1}"#[..],
            BodyFormat::Json,
        ),
        (
            Some("application/problem+json; charset=utf-8"),
            br#"{"title":"x"}"#,
            BodyFormat::Json,
        ),
        (None, br#"{"a":1}"#, BodyFormat::Json),
        (None, b" [1,2]", BodyFormat::Json),
        (Some("text/plain"), br#"{"a":1}"#, BodyFormat::Json),
        (None, b"{oops", BodyFormat::Text),
        (None, b"42", BodyFormat::Text),
        (Some("text/plain"), b"hello", BodyFormat::Text),
        (
            Some("application/x-www-form-urlencoded"),
            b"a=1&b=2",
            BodyFormat::Form,
        ),
        (
            Some("multipart/form-data; boundary=B"),
            multipart,
            BodyFormat::Multipart,
        ),
        (Some("application/xml"), b"<a>1</a>", BodyFormat::Xml),
        (Some("application/atom+xml"), b"<feed/>", BodyFormat::Xml),
        (None, b"<a>1</a>", BodyFormat::Text),
        (Some("jsonish"), br#"{"a":1}"#, BodyFormat::Json),
        (None, &late_json, BodyFormat::Text),
    ] {
        let media = content_type.and_then(MediaType::parse);
        let body_tab = content_detect::settle(media.as_ref(), body);
        assert_eq!(body_tab, expected, "{content_type:?} {body:?}");
        let map = analyze(
            media.as_ref(),
            content_type,
            || ReadBodyOutcome::Complete(body.to_vec()),
            || BodyAnalysis::Unstructured,
        );
        assert_eq!(
            MapReading::of(&map),
            Some(MapReading::expected_for(body_tab)),
            "{content_type:?} {body:?}"
        );
    }
}
