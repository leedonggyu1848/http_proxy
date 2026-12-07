use std::error::Error;
use std::net::{IpAddr, Ipv4Addr};

use super::*;
use http_inspector_exchange::{
    BodyLifecycle, BodyPreviewWriter, CapturedHeader, CapturedRequest, ExchangeWriter,
    HeaderPreview, RecordId, SessionId,
};

const PROXY: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080);

fn exchange(
    source: CaptureSource,
    method: Method,
    target: &str,
    headers: &[(&str, &str)],
    omitted_headers: bool,
    body: Option<(&[u8], usize, BodyLifecycle)>,
) -> Exchange {
    let headers = HeaderPreview::new(
        headers
            .iter()
            .map(|(name, value)| CapturedHeader::new((*name).into(), (*value).into()))
            .collect(),
        omitted_headers,
    );
    let writer = ExchangeWriter::start(
        RecordId::new(42),
        SessionId::next(),
        source,
        CapturedRequest::new(method, target.to_owned(), headers, Vec::new()),
    );
    if let Some((bytes, limit, end)) = body {
        let preview = BodyPreviewWriter::new(limit);
        preview.observe(bytes);
        match end {
            BodyLifecycle::Streaming => {}
            BodyLifecycle::Complete => preview.complete(),
            BodyLifecycle::Interrupted => preview.interrupt(),
            BodyLifecycle::Cancelled => preview.cancel(),
        }
        writer.attach_request_body(preview.preview());
    }
    writer.exchange().clone()
}

fn base_draft() -> Result<ReplayDraft, ReplayError> {
    let record = exchange(
        CaptureSource::HttpProxy,
        Method::GET,
        "http://example.test/items",
        &[("host", "example.test"), ("accept", "application/json")],
        false,
        Some((b"", 64, BodyLifecycle::Complete)),
    );
    ReplayDraft::new(record)
}

#[test]
fn new_strips_framing_clears_redacted_and_tracks_missing_body() -> Result<(), Box<dyn Error>> {
    let connect = exchange(
        CaptureSource::Connect,
        Method::CONNECT,
        "example.test:443",
        &[],
        false,
        None,
    );
    let connect_err = ReplayDraft::new(connect).err().ok_or("CONNECT must fail")?;
    assert!(matches!(connect_err, ReplayError::ConnectTunnel));
    assert_eq!(
        connect_err.to_string(),
        "CONNECT tunnels cannot be replayed"
    );

    let complete = exchange(
        CaptureSource::HttpProxy,
        Method::POST,
        "http://example.test/submit",
        &[
            ("connection", "keep-alive, x-hop"),
            ("x-hop", "drop"),
            ("proxy-connection", "keep-alive"),
            ("content-length", "5"),
            ("authorization", REDACTED_VALUE),
            ("x-keep", "value"),
        ],
        false,
        Some((b"hello", 64, BodyLifecycle::Complete)),
    );
    let draft = ReplayDraft::new(complete)?;
    assert_eq!(draft.method, "POST");
    assert_eq!(draft.url, "http://example.test/submit");
    assert_eq!(draft.body.as_ref(), b"hello");
    assert!(!draft.body_missing);
    assert!(draft.automatic_host);
    assert_eq!(
        draft.headers,
        vec![
            ReplayField {
                enabled: true,
                name: "authorization".to_owned(),
                value: String::new(),
            },
            ReplayField {
                enabled: true,
                name: "x-keep".to_owned(),
                value: "value".to_owned(),
            },
        ]
    );

    let truncated = exchange(
        CaptureSource::HttpProxy,
        Method::POST,
        "http://example.test/",
        &[],
        false,
        Some((b"abcdef", 4, BodyLifecycle::Complete)),
    );
    assert!(ReplayDraft::new(truncated)?.body_missing);

    let streaming = exchange(
        CaptureSource::HttpProxy,
        Method::POST,
        "http://example.test/",
        &[],
        false,
        Some((b"ab", 64, BodyLifecycle::Streaming)),
    );
    assert!(ReplayDraft::new(streaming)?.body_missing);

    let omitted = exchange(
        CaptureSource::HttpProxy,
        Method::GET,
        "http://example.test/",
        &[],
        true,
        Some((b"", 64, BodyLifecycle::Complete)),
    );
    assert!(ReplayDraft::new(omitted)?.body_missing);
    Ok(())
}

#[test]
fn new_strips_repeated_connection_options_and_preserves_duplicate_fields()
-> Result<(), Box<dyn Error>> {
    let record = exchange(
        CaptureSource::HttpProxy,
        Method::GET,
        "http://example.test/",
        &[
            ("Connection", "x-first"),
            ("connection", "X-Second, keep-alive"),
            ("x-first", "drop 1"),
            ("X-FIRST", "drop 2"),
            ("x-second", "drop 3"),
            ("x-keep", "first"),
            ("X-Keep", "second"),
        ],
        false,
        Some((b"", 64, BodyLifecycle::Complete)),
    );
    let draft = ReplayDraft::new(record)?;
    assert_eq!(
        draft.headers,
        vec![
            ReplayField {
                enabled: true,
                name: "x-keep".to_owned(),
                value: "first".to_owned(),
            },
            ReplayField {
                enabled: true,
                name: "X-Keep".to_owned(),
                value: "second".to_owned(),
            },
        ]
    );
    Ok(())
}

#[test]
fn new_keeps_invalid_captured_fields_for_request_validation() -> Result<(), Box<dyn Error>> {
    let record = exchange(
        CaptureSource::HttpProxy,
        Method::GET,
        "http://example.test/",
        &[
            ("bad name", "value"),
            ("x-invalid", "\r\n"),
            ("keep-alive", "\r\n"),
            ("content-length", "\r\n"),
            ("connection", "x-hop"),
            ("x-hop", "\r\n"),
            ("x-hop", "valid"),
        ],
        false,
        Some((b"", 64, BodyLifecycle::Complete)),
    );
    let mut draft = ReplayDraft::new(record)?;
    assert_eq!(
        draft
            .headers
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        ["bad name", "x-invalid", "keep-alive"]
    );
    assert!(matches!(
        draft.request(PROXY),
        Err(ReplayError::Header(ReplayHeaderError::InvalidName { .. }))
    ));
    draft
        .headers
        .get_mut(0)
        .ok_or("missing invalid name")?
        .enabled = false;
    assert!(matches!(
        draft.request(PROXY),
        Err(ReplayError::Header(ReplayHeaderError::InvalidValue { name }))
            if name.as_str() == "x-invalid"
    ));
    draft
        .headers
        .get_mut(1)
        .ok_or("missing invalid value")?
        .enabled = false;
    assert!(matches!(
        draft.request(PROXY),
        Err(ReplayError::Header(ReplayHeaderError::InvalidValue { name }))
            if name.as_str() == "keep-alive"
    ));
    Ok(())
}

#[test]
fn request_validates_method_url_and_loop_guard() -> Result<(), Box<dyn Error>> {
    let mut draft = base_draft()?;
    for bad_method in ["", "GET POST"] {
        draft.method = bad_method.to_owned();
        let err = draft.request(PROXY).err().ok_or("bad method must fail")?;
        assert!(matches!(err, ReplayError::InvalidMethod), "{bad_method}");
        assert_eq!(err.to_string(), "Invalid method");
    }
    for disallowed in ["CONNECT", "TRACE"] {
        draft.method = disallowed.to_owned();
        let err = draft
            .request(PROXY)
            .err()
            .ok_or("disallowed method must fail")?;
        assert!(matches!(err, ReplayError::DisallowedMethod), "{disallowed}");
        assert_eq!(err.to_string(), "CONNECT and TRACE cannot be replayed");
    }
    draft.method = "GET".to_owned();

    draft.url = "http://example.test/a b…".to_owned();
    let truncated_err = draft
        .request(PROXY)
        .err()
        .ok_or("truncated URL must fail")?;
    assert!(matches!(
        truncated_err,
        ReplayError::Url(ReplayUrlError::Truncated)
    ));
    assert!(
        truncated_err.to_string().contains("truncated"),
        "{truncated_err}"
    );

    let invalid_url_cases = [
        ("not a url", ReplayUrlError::Invalid),
        (
            "/relative/path",
            ReplayUrlError::UnsupportedSchemeOrMissingHost,
        ),
        (
            "ftp://example.test/file",
            ReplayUrlError::UnsupportedSchemeOrMissingHost,
        ),
        (
            "http://example.test/#section",
            ReplayUrlError::CredentialsOrFragment,
        ),
        ("http://127.0.0.1:8080/loop", ReplayUrlError::TargetsProxy),
        ("http://localhost:8080/loop", ReplayUrlError::TargetsProxy),
        ("http://[::1]:8080/loop", ReplayUrlError::TargetsProxy),
    ];
    for (bad_url, expected) in invalid_url_cases {
        draft.url = bad_url.to_owned();
        let err = draft.request(PROXY).err().ok_or("bad URL must fail")?;
        assert!(
            matches!(err, ReplayError::Url(actual) if actual == expected),
            "{bad_url}: got {err:?}"
        );
    }

    for ok_url in [
        "http://127.0.0.1:9090/ok",
        "https://localhost/ok",
        "https://example.test:8443/ok?q=1",
    ] {
        draft.url = ok_url.to_owned();
        assert!(draft.request(PROXY).is_ok(), "{ok_url}");
    }
    Ok(())
}

#[test]
fn request_validates_headers_host_and_framing() -> Result<(), Box<dyn Error>> {
    let mut draft = base_draft()?;
    draft.body_missing = true;
    let incomplete_err = draft.request(PROXY).err().ok_or("missing body must fail")?;
    assert!(matches!(incomplete_err, ReplayError::IncompleteCapture));
    assert_eq!(
        incomplete_err.to_string(),
        "Incomplete body or headers: load a complete replacement before sending"
    );
    draft.body_missing = false;

    draft.headers.push(ReplayField {
        enabled: true,
        name: "expect".to_owned(),
        value: "100-continue".to_owned(),
    });
    draft.headers.push(ReplayField {
        enabled: true,
        name: "connection".to_owned(),
        value: "x-hop".to_owned(),
    });
    draft.headers.push(ReplayField {
        enabled: true,
        name: "x-hop".to_owned(),
        value: "drop".to_owned(),
    });
    draft.url = "http://updated.test:8081/path".to_owned();
    draft.body = Bytes::from_static("한글".as_bytes());
    let request = draft.request(PROXY)?;
    assert_eq!(
        request.headers().get(HOST).and_then(|v| v.to_str().ok()),
        Some("updated.test:8081")
    );
    assert_eq!(
        request
            .headers()
            .get(http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()),
        Some("6")
    );
    assert!(!request.headers().contains_key(http::header::EXPECT));
    assert!(!request.headers().contains_key("x-hop"));
    assert_eq!(
        request.extensions().get::<RecordId>().copied(),
        Some(RecordId::new(42))
    );

    draft.automatic_host = false;
    let manual_host = draft.request(PROXY)?;
    assert_eq!(
        manual_host
            .headers()
            .get(HOST)
            .and_then(|v| v.to_str().ok()),
        Some("example.test")
    );
    Ok(())
}

#[test]
fn request_reports_each_header_rejection_variant() -> Result<(), Box<dyn Error>> {
    let mut draft = base_draft()?;
    let bad_headers = [
        (
            "bad name",
            "ok",
            ReplayHeaderError::InvalidName {
                name: "bad name".to_owned(),
            },
            "Invalid header name: bad name",
        ),
        (
            "x-val",
            "\r\n",
            ReplayHeaderError::InvalidValue {
                name: http::HeaderName::from_static("x-val"),
            },
            "Invalid value for header x-val",
        ),
        (
            "authorization",
            "",
            ReplayHeaderError::RedactedValue,
            "Enter redacted header values or disable their rows",
        ),
        (
            "cookie",
            "",
            ReplayHeaderError::RedactedValue,
            "Enter redacted header values or disable their rows",
        ),
        (
            "x-secret",
            REDACTED_VALUE,
            ReplayHeaderError::RedactedValue,
            "Enter redacted header values or disable their rows",
        ),
        (
            "x-raw",
            "a\u{fffd}b",
            ReplayHeaderError::NonUtf8Value {
                name: http::HeaderName::from_static("x-raw"),
            },
            "Header x-raw was captured with non-UTF-8 bytes and cannot be reproduced; re-enter its value or disable the row",
        ),
    ];
    for (name, value, expected, expected_message) in bad_headers {
        draft.headers.push(ReplayField {
            enabled: true,
            name: name.to_owned(),
            value: value.to_owned(),
        });
        let err = draft.request(PROXY).err().ok_or("bad header must fail")?;
        assert!(
            matches!(err, ReplayError::Header(ref actual) if *actual == expected),
            "{name}: {value} -> {err:?}"
        );
        assert_eq!(err.to_string(), expected_message);
        if let Some(last) = draft.headers.last_mut() {
            last.enabled = false;
        }
        assert!(draft.request(PROXY).is_ok(), "disabled {name}");
        draft.headers.pop();
    }
    Ok(())
}

#[test]
fn load_body_file_replaces_body_and_enforces_limit() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let ok_path = directory.path().join("body.bin");
    std::fs::write(&ok_path, b"payload")?;
    let mut draft = base_draft()?;
    draft.body_missing = true;
    draft.load_body_file(&ok_path)?;
    assert_eq!(draft.body.as_ref(), b"payload");
    assert!(!draft.body_missing);

    let large_path = directory.path().join("large.bin");
    std::fs::File::create(&large_path)?.set_len(REPLAY_BODY_FILE_LIMIT_BYTES + 1)?;
    let too_large = draft
        .load_body_file(&large_path)
        .err()
        .ok_or("oversized file must fail")?;
    assert!(matches!(too_large, ReplayBodyFileError::TooLarge));
    assert_eq!(too_large.to_string(), "Body files are limited to 16 MiB");
    assert_eq!(draft.body.as_ref(), b"payload");

    let missing_err = draft
        .load_body_file(&directory.path().join("does-not-exist.bin"))
        .err()
        .ok_or("missing file must fail")?;
    assert!(matches!(missing_err, ReplayBodyFileError::Io(_)));

    let omitted = exchange(
        CaptureSource::HttpProxy,
        Method::POST,
        "http://example.test/",
        &[],
        true,
        None,
    );
    let mut omitted_draft = ReplayDraft::new(omitted)?;
    omitted_draft.load_body_file(&ok_path)?;
    assert!(omitted_draft.body_missing);
    Ok(())
}

#[test]
fn needs_confirmation_flags_methods_with_side_effects() -> Result<(), Box<dyn Error>> {
    let mut draft = base_draft()?;
    for safe in ["GET", "HEAD", "OPTIONS"] {
        draft.method = safe.to_owned();
        assert!(!draft.needs_confirmation(), "{safe}");
    }
    for unsafe_method in ["POST", "PUT", "PATCH", "DELETE"] {
        draft.method = unsafe_method.to_owned();
        assert!(draft.needs_confirmation(), "{unsafe_method}");
    }
    Ok(())
}
