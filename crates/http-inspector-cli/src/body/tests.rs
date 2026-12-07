use std::error::Error;

use http::header::CONTENT_TYPE;
use http::{HeaderValue, Method, StatusCode};
use http_inspector_exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

use crate::protocol::RecordRef;

use super::*;

fn response(media: &'static str, body: &[u8]) -> Result<Exchange, Box<dyn Error>> {
    Ok(
        ExchangeBuilder::http(Method::GET, "http://api.example.test/feed")?.respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, HeaderValue::from_static(media))
                .body(body.to_vec(), BodyLifecycle::Complete),
        )?,
    )
}

fn request(id: http_inspector_exchange::RecordId) -> BodyRequest {
    BodyRequest {
        id: RecordRef::new(id.value()),
        side: BodySide::Response,
        view: None,
        max_bytes: None,
        path: None,
    }
}

#[test]
fn prints_pretty_text_like_the_body_tab() -> Result<(), Box<dyn Error>> {
    let record = response("application/json", br#"{"items":[{"id":7}]}"#)?;
    let document = render(&record, &request(record.id()))?;
    let media = MediaType::parse("application/json");
    let input = BodyInput {
        bytes: br#"{"items":[{"id":7}]}"#,
        encodings: &[],
        media_type: media.as_ref(),
        capture: BodyCapture::Whole,
    };
    let Prepared::Text(shared) = view::prepare(&input, ViewMode::Pretty) else {
        return Err("expected text".into());
    };
    assert_eq!(document["text"], shared.styled.text());
    assert_eq!(document["format"], "JSON");
    assert_eq!(document["capture"], "whole");

    let cut = render(
        &record,
        &BodyRequest {
            max_bytes: Some(5),
            ..request(record.id())
        },
    )?;
    assert_eq!(cut["truncated"], true);
    assert_eq!(cut["text"].as_str().map(str::len), Some(5));
    Ok(())
}

#[test]
fn selects_json_paths_and_xpaths() -> Result<(), Box<dyn Error>> {
    let json_record = response("application/json", br#"{"items":[{"id":7}]}"#)?;
    let found = render(
        &json_record,
        &BodyRequest {
            path: Some(TreePath::Json("$.items[0].id".to_owned())),
            ..request(json_record.id())
        },
    )?;
    assert_eq!(found["text"], "7");
    assert_eq!(
        canonical_json_path("$.echo.x-client"),
        r#"$.echo["x-client"]"#
    );
    assert_eq!(
        canonical_json_path(r#"$.a[0]["b.c"].d"#),
        r#"$.a[0]["b.c"].d"#
    );
    assert_eq!(canonical_json_path("$.items[2].id"), "$.items[2].id");
    assert_eq!(
        canonical_json_path(r#"$["a\"]"].b-c"#),
        r#"$["a\"]"]["b-c"]"#
    );
    let missing = render(
        &json_record,
        &BodyRequest {
            path: Some(TreePath::Json("$.nothing".to_owned())),
            ..request(json_record.id())
        },
    );
    assert_eq!(
        missing.err().map(|error| error.code),
        Some(ErrorCode::PathNotFound)
    );

    let xml = response(
        "application/xml",
        b"<rss><channel><title>News</title></channel></rss>",
    )?;
    let tree = render(
        &xml,
        &BodyRequest {
            view: Some(BodyView::Tree),
            ..request(xml.id())
        },
    )?;
    let paths: Vec<&str> = tree["nodes"].as_array().map_or_else(Vec::new, |nodes| {
        nodes
            .iter()
            .filter_map(|node| node["path"].as_str())
            .collect()
    });
    let title = paths
        .iter()
        .find(|path| path.ends_with("title"))
        .ok_or("no title row")?;
    let selected = render(
        &xml,
        &BodyRequest {
            path: Some(TreePath::Xml((*title).to_owned())),
            ..request(xml.id())
        },
    )?;
    assert!(
        selected["text"]
            .as_str()
            .is_some_and(|text| text.contains("News"))
    );
    Ok(())
}

#[test]
fn refuses_binary_text_and_prints_hex() -> Result<(), Box<dyn Error>> {
    let gif = include_bytes!("../../../../tests/fixtures/images/animated.gif");
    let record = response("image/gif", gif)?;
    let default = render(&record, &request(record.id()));
    assert_eq!(
        default.err().map(|error| error.code),
        Some(ErrorCode::BinaryBody)
    );
    let text = render(
        &record,
        &BodyRequest {
            view: Some(BodyView::Raw),
            ..request(record.id())
        },
    );
    assert_eq!(
        text.err().map(|error| error.code),
        Some(ErrorCode::BinaryBody)
    );
    let hex = render(
        &record,
        &BodyRequest {
            view: Some(BodyView::Hex),
            max_bytes: Some(16),
            ..request(record.id())
        },
    )?;
    assert!(
        hex["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("00000000  47 49 46"))
    );
    assert_eq!(hex["truncated"], true);

    let octets = response("application/octet-stream", b"\x00\x01")?;
    assert_eq!(
        render(&octets, &request(octets.id()))
            .err()
            .map(|error| error.code),
        Some(ErrorCode::BinaryBody)
    );
    let empty = render(
        &record,
        &BodyRequest {
            side: BodySide::Request,
            ..request(record.id())
        },
    )?;
    assert_eq!(empty["text"], "");
    let failed = ExchangeBuilder::http(Method::GET, "http://api.example.test/down")?
        .fail(http_inspector_exchange::FailureStage::Connect, "refused")?;
    assert_eq!(
        render(&failed, &request(failed.id()))
            .err()
            .map(|error| error.code),
        Some(ErrorCode::BodyUnavailable)
    );
    Ok(())
}

#[test]
fn sniffs_decoded_bytes_before_utf8_replacement() -> Result<(), Box<dyn Error>> {
    let mut at_boundary = vec![b'a'; 1023];
    at_boundary.extend_from_slice("한".as_bytes());
    at_boundary.push(0);
    let record = response("text/plain", &at_boundary)?;
    let raw = render(
        &record,
        &BodyRequest {
            view: Some(BodyView::Raw),
            ..request(record.id())
        },
    )?;
    assert!(
        raw["text"]
            .as_str()
            .is_some_and(|text| text.ends_with('\0'))
    );

    at_boundary.truncate(1023);
    at_boundary.push(0);
    let binary_record = response("text/plain", &at_boundary)?;
    for view in [BodyView::Raw, BodyView::Pretty, BodyView::Tree] {
        let result = render(
            &binary_record,
            &BodyRequest {
                view: Some(view),
                ..request(binary_record.id())
            },
        );
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::BinaryBody)
        );
    }

    let mut invalid_utf8 = vec![b'a'];
    invalid_utf8.extend([0xff; 600]);
    invalid_utf8.push(0);
    let invalid_record = response("text/plain", &invalid_utf8)?;
    assert_eq!(
        render(&invalid_record, &request(invalid_record.id()))
            .err()
            .map(|error| error.code),
        Some(ErrorCode::BinaryBody)
    );
    let hex = render(
        &invalid_record,
        &BodyRequest {
            view: Some(BodyView::Hex),
            ..request(invalid_record.id())
        },
    )?;
    assert!(
        hex["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("00000000  61 ff"))
    );
    Ok(())
}

#[test]
fn preserves_request_and_response_body_errors() -> Result<(), Box<dyn Error>> {
    let record = ExchangeBuilder::http(Method::GET, "http://api.example.test/down")?
        .fail(http_inspector_exchange::FailureStage::Connect, "refused")?;
    let absent_request = render(
        &record,
        &BodyRequest {
            side: BodySide::Request,
            ..request(record.id())
        },
    )
    .err()
    .ok_or("request preview is absent")?;
    assert_eq!(absent_request.code, ErrorCode::BodyUnavailable);
    assert_eq!(absent_request.message, "The request has no body");

    let pending =
        ExchangeBuilder::http(Method::GET, "http://api.example.test/down")?.in_flight()?;
    let absent_response = render(&pending, &request(pending.id()))
        .err()
        .ok_or("response message is absent")?;
    assert_eq!(absent_response.code, ErrorCode::BodyUnavailable);
    assert_eq!(
        absent_response.message,
        format!("The record has no response ({})", pending.outcome())
    );
    Ok(())
}

#[test]
fn renders_captured_request_body_fields() -> Result<(), Box<dyn Error>> {
    let record = ExchangeBuilder::http(Method::POST, "http://api.example.test/upload")?
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .request_body(br#"{"ok":true}"#, BodyLifecycle::Complete)
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let document = render(
        &record,
        &BodyRequest {
            side: BodySide::Request,
            view: Some(BodyView::Raw),
            ..request(record.id())
        },
    )?;
    assert_eq!(document["side"], "request");
    assert_eq!(document["media_type"], "application/json");
    assert_eq!(document["content_encoding"], json!([]));
    assert_eq!(document["observed_bytes"], 11);
    assert_eq!(document["retained_bytes"], 11);
    assert_eq!(document["capture"], "whole");
    assert_eq!(document["text"], r#"{"ok":true}"#);
    Ok(())
}
