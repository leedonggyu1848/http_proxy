//! Unit tests for HAR 1.2 export, built with
//! [`ExchangeBuilder`](http_inspector_exchange::ExchangeBuilder) without starting a
//! proxy or opening network sockets.
#![expect(
    clippy::indexing_slicing,
    reason = "Reading a serde_json::Value by key yields Null instead of panicking."
)]

use std::error::Error;
use std::io::Write as _;
use std::time::SystemTime;

use http::header::{
    AUTHORIZATION, CONNECTION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HOST,
    PROXY_AUTHORIZATION, SET_COOKIE,
};
use http::{HeaderName, HeaderValue, Method, StatusCode, Version};
use serde_json::Value;

use super::{HarOptions, document, write};
use http_inspector_exchange::capture::{BODY_PREVIEW_BYTES, captured_request};
use http_inspector_exchange::{
    BodyLifecycle, BodyPreviewWriter, CaptureSource, CapturedRequest, CapturedResponse, Exchange,
    ExchangeWriter, FailureStage, HeaderPreview, Outcome, RecordId, SessionId, TunnelState,
    TunnelWriter,
};
use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};

type TestResult = Result<(), Box<dyn Error>>;

const TEST_HOST: &str = "127.0.0.1:8080";
const SENSITIVE_HEADERS: [&str; 4] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
];
const SECRETS: [&str; 4] = [
    "secret-authorization-token",
    "secret-proxy-credentials",
    "secret-session-cookie",
    "secret-set-cookie",
];
const REQUEST_BODY: &str = "name=request-body-text";
const RESPONSE_BODY: &str = "{\"answer\":\"response-body-text\"}";

fn with_headers<T>(
    target: T,
    headers: Vec<(HeaderName, String)>,
    add: impl Fn(T, HeaderName, HeaderValue) -> T,
) -> Result<T, Box<dyn Error>> {
    headers
        .into_iter()
        .try_fold(target, |target, (name, value)| {
            Ok(add(target, name, HeaderValue::try_from(value)?))
        })
}

fn sensitive_exchange() -> Result<Exchange, Box<dyn Error>> {
    let request_headers = vec![
        (HOST, TEST_HOST.to_owned()),
        (AUTHORIZATION, format!("Bearer {}", SECRETS[0])),
        (PROXY_AUTHORIZATION, format!("Basic {}", SECRETS[1])),
        (COOKIE, format!("session={}", SECRETS[2])),
        (CONTENT_TYPE, "application/x-www-form-urlencoded".to_owned()),
        (CONTENT_LENGTH, REQUEST_BODY.len().to_string()),
        (CONNECTION, "close".to_owned()),
    ];
    let response_headers = vec![
        (CONTENT_TYPE, "application/json".to_owned()),
        (SET_COOKIE, format!("id={}; HttpOnly", SECRETS[3])),
        (CONTENT_LENGTH, RESPONSE_BODY.len().to_string()),
        (CONNECTION, "close".to_owned()),
    ];
    let response = with_headers(
        ResponseFixture::new(StatusCode::OK),
        response_headers,
        ResponseFixture::header,
    )?
    .body(RESPONSE_BODY, BodyLifecycle::Complete);
    Ok(with_headers(
        ExchangeBuilder::http(
            Method::POST,
            format!("http://{TEST_HOST}/login?user=alice&empty"),
        )?,
        request_headers,
        ExchangeBuilder::header,
    )?
    .request_body(REQUEST_BODY, BodyLifecycle::Complete)
    .respond(response)?)
}

fn entries(document: &Value) -> &[Value] {
    document["log"]["entries"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

fn upgraded_record(tunnel: &TunnelWriter) -> Exchange {
    let writer = ExchangeWriter::start(
        RecordId::new(1),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::GET,
            format!("http://{TEST_HOST}/socket"),
            HeaderPreview::default(),
            Vec::new(),
        ),
    );
    let record = writer.exchange().clone();
    let body = BodyPreviewWriter::new(8);
    assert!(
        writer.settle(Outcome::Response(
            CapturedResponse::new(
                StatusCode::SWITCHING_PROTOCOLS,
                Version::HTTP_11,
                "Switching Protocols".into(),
                HeaderPreview::default(),
                body.preview(),
            )
            .with_upgrade(tunnel.preview()),
        ))
    );
    body.complete();
    record
}

#[test]
fn upgraded_response_exports_connection_note_and_failure() -> TestResult {
    let tunnel = TunnelWriter::new();
    tunnel.add_client_to_upstream(12);
    tunnel.add_upstream_to_client(7);
    let record = upgraded_record(&tunnel);
    tunnel.close();
    let har = document(
        std::slice::from_ref(&record),
        &HarOptions::default(),
        SystemTime::now(),
    );
    let entry = entries(&har).first().ok_or("missing entry")?;
    assert_eq!(entry["response"]["status"], 101);
    assert_eq!(entry["response"]["bodySize"], 0);
    assert_eq!(entry["request"]["bodySize"], -1);
    let note = "WebSocket connection: 12 bytes client to server, 7 bytes server to client";
    assert!(
        entry["comment"]
            .as_str()
            .is_some_and(|text| text.contains(note))
    );
    assert!(
        entry["response"]["content"]["comment"]
            .as_str()
            .is_some_and(|text| text.contains(note))
    );
    assert!(entry["response"].get("_error").is_none());

    let failed_tunnel = TunnelWriter::new();
    failed_tunnel.fail(FailureStage::Tunnel, "connection reset".into());
    let failed_record = upgraded_record(&failed_tunnel);
    let failed_har = document(
        std::slice::from_ref(&failed_record),
        &HarOptions::default(),
        SystemTime::now(),
    );
    let failed = entries(&failed_har).first().ok_or("missing failed entry")?;
    assert!(
        failed["response"]["_error"]
            .as_str()
            .is_some_and(|text| text.contains("connection reset"))
    );
    Ok(())
}

#[test]
fn exports_recorded_client_and_upstream_http_versions() -> TestResult {
    let http2 = ExchangeBuilder::inspected_https(Method::GET, "https://example.test/a")?
        .request_version(Version::HTTP_2)
        .respond(ResponseFixture::new(StatusCode::OK).version(Version::HTTP_2))?;
    let mixed = ExchangeBuilder::inspected_https(Method::GET, "https://example.test/b")?
        .request_version(Version::HTTP_2)
        .respond(ResponseFixture::new(StatusCode::OK).version(Version::HTTP_11))?;
    let default = ExchangeBuilder::http(Method::GET, format!("http://{TEST_HOST}/default"))?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let http10 = ExchangeBuilder::http(Method::GET, format!("http://{TEST_HOST}/legacy"))?
        .request_version(Version::HTTP_10)
        .respond(ResponseFixture::new(StatusCode::OK).version(Version::HTTP_11))?;

    let har = document(
        &[http2, mixed, default, http10],
        &HarOptions::default(),
        SystemTime::now(),
    );
    let [http2, mixed, default, http10] = entries(&har) else {
        return Err("expected four entries".into());
    };
    assert_eq!(http2["request"]["httpVersion"], "HTTP/2.0");
    assert_eq!(http2["response"]["httpVersion"], "HTTP/2.0");
    assert_eq!(mixed["request"]["httpVersion"], "HTTP/2.0");
    assert_eq!(mixed["response"]["httpVersion"], "HTTP/1.1");
    assert_eq!(default["request"]["httpVersion"], "HTTP/1.1");
    assert_eq!(http10["request"]["httpVersion"], "HTTP/1.0");
    Ok(())
}

fn header_names(headers: &Value) -> Vec<String> {
    headers
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|header| header["name"].as_str())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn header_value<'a>(headers: &'a Value, name: &str) -> Option<&'a str> {
    headers.as_array()?.iter().find_map(|header| {
        header["name"]
            .as_str()?
            .eq_ignore_ascii_case(name)
            .then(|| header["value"].as_str())?
    })
}

#[test]
fn default_export_leaves_out_sensitive_headers_and_bodies() -> TestResult {
    let record = sensitive_exchange()?;

    let har = document(&[record], &HarOptions::default(), SystemTime::now());
    let text = serde_json::to_string(&har)?;
    for secret in SECRETS {
        assert!(!text.contains(secret), "{secret} leaked");
    }
    assert!(!text.contains("[REDACTED]"));
    assert!(!text.contains("request-body-text"));
    assert!(!text.contains("response-body-text"));
    let entry = entries(&har).first().ok_or("missing entry")?;
    for headers in [&entry["request"]["headers"], &entry["response"]["headers"]] {
        let names = header_names(headers);
        assert_ne!(names.len(), 0);
        for name in SENSITIVE_HEADERS {
            assert!(
                !names.iter().any(|header| header == name),
                "{name} exported"
            );
        }
    }
    assert!(entry["request"].get("postData").is_none());
    assert!(entry["response"]["content"].get("text").is_none());
    assert_eq!(entry["response"]["content"]["size"], RESPONSE_BODY.len());
    assert_eq!(entry["request"]["cookies"], serde_json::json!([]));
    assert_eq!(entry["response"]["cookies"], serde_json::json!([]));
    assert_har_1_2(&har);
    Ok(())
}

#[test]
fn opt_in_adds_bodies_and_redacted_header_names_only() -> TestResult {
    let record = sensitive_exchange()?;

    let options = HarOptions {
        include_bodies: true,
        include_sensitive_headers: true,
        ..HarOptions::default()
    };
    let har = document(&[record], &options, SystemTime::now());
    let text = serde_json::to_string(&har)?;
    for secret in SECRETS {
        assert!(!text.contains(secret), "{secret} leaked");
    }
    let entry = entries(&har).first().ok_or("missing entry")?;
    let request = &entry["request"];
    for name in ["authorization", "cookie"] {
        assert_eq!(header_value(&request["headers"], name), Some("[REDACTED]"));
    }
    assert_eq!(
        header_value(&entry["response"]["headers"], "set-cookie"),
        Some("[REDACTED]")
    );
    assert_eq!(request["postData"]["text"], REQUEST_BODY);
    assert_eq!(
        request["postData"]["mimeType"],
        "application/x-www-form-urlencoded"
    );
    assert_eq!(request["bodySize"], REQUEST_BODY.len());
    assert_eq!(
        request["queryString"],
        serde_json::json!([
            { "name": "user", "value": "alice" },
            { "name": "empty", "value": "" },
        ])
    );
    let content = &entry["response"]["content"];
    assert_eq!(content["text"], RESPONSE_BODY);
    assert_eq!(content["mimeType"], "application/json");
    assert!(content.get("comment").is_none());
    assert_har_1_2(&har);
    Ok(())
}

#[test]
fn query_string_exports_raw_ordered_pairs_before_the_fragment() {
    assert_eq!(
        super::query_string("/p#frag?x=1", false),
        serde_json::json!([])
    );
    assert_eq!(
        super::query_string("/p?a=1&a=2&flag&empty=&q=a+b%2Bc&bad=%ZZ#frag?x=1", false),
        serde_json::json!([
            {"name": "a", "value": "1"},
            {"name": "a", "value": "2"},
            {"name": "flag", "value": ""},
            {"name": "empty", "value": ""},
            {"name": "q", "value": "a+b%2Bc"},
            {"name": "bad", "value": "%ZZ"}
        ])
    );
}

const TRUNCATED_URL_NOTE: &str = "URL truncated: only the first 4096 bytes were kept; request.url and queryString are incomplete.";

fn exchange_with_request(request: CapturedRequest) -> Exchange {
    let writer = ExchangeWriter::start(
        RecordId::new(1),
        SessionId::next(),
        CaptureSource::HttpProxy,
        request,
    );
    let record = writer.exchange().clone();
    let body = BodyPreviewWriter::new(8);
    assert!(writer.settle(Outcome::Response(CapturedResponse::new(
        StatusCode::OK,
        Version::HTTP_11,
        "OK".into(),
        HeaderPreview::default(),
        body.preview(),
    ))));
    body.complete();
    record
}

fn target_exchange(path: &str, truncated: bool) -> Exchange {
    exchange_with_request(
        CapturedRequest::new(
            Method::GET,
            format!("http://{TEST_HOST}{path}"),
            HeaderPreview::default(),
            Vec::new(),
        )
        .with_target_truncated(truncated),
    )
}

#[test]
fn truncated_url_adds_entry_note_and_marks_last_query_pair() -> TestResult {
    let har = document(
        &[
            target_exchange("/very/long/path…", true),
            target_exchange("/p?a=1&lon…", true),
            target_exchange("/p?a=1&b=va…", true),
            target_exchange("/p?a=1&b=2", false),
        ],
        &HarOptions::default(),
        SystemTime::now(),
    );
    assert_har_1_2(&har);
    let [path_entry, name_entry, value_entry, normal_entry] = entries(&har) else {
        return Err("expected four entries".into());
    };

    for entry in [path_entry, name_entry, value_entry] {
        assert_eq!(entry["comment"], TRUNCATED_URL_NOTE);
        assert!(
            entry["request"]["url"]
                .as_str()
                .is_some_and(|url| url.ends_with('…'))
        );
    }

    assert_eq!(path_entry["request"]["queryString"], serde_json::json!([]));
    assert_eq!(
        name_entry["request"]["queryString"],
        serde_json::json!([
            {"name": "a", "value": "1"},
            {"name": "lon…", "value": "", "comment": "Value truncated."},
        ])
    );
    assert_eq!(
        value_entry["request"]["queryString"],
        serde_json::json!([
            {"name": "a", "value": "1"},
            {"name": "b", "value": "va…", "comment": "Value truncated."},
        ])
    );

    assert!(normal_entry.get("comment").is_none());
    assert_eq!(
        normal_entry["request"]["queryString"],
        serde_json::json!([
            {"name": "a", "value": "1"},
            {"name": "b", "value": "2"},
        ])
    );
    Ok(())
}

#[test]
fn multibyte_over_limit_url_exports_truncation_notes() -> TestResult {
    let target = format!("http://{TEST_HOST}/p?q={}", "가".repeat(2000));
    let request = captured_request(&Method::GET, &target, &http::HeaderMap::new());
    assert!(request.target_truncated());

    let har = document(
        &[exchange_with_request(request)],
        &HarOptions::default(),
        SystemTime::now(),
    );
    assert_har_1_2(&har);
    let [entry] = entries(&har) else {
        return Err("expected one entry".into());
    };

    assert_eq!(entry["comment"], TRUNCATED_URL_NOTE);
    assert!(
        entry["request"]["url"]
            .as_str()
            .is_some_and(|url| url.ends_with('…'))
    );
    let query = entry["request"]["queryString"]
        .as_array()
        .ok_or("missing queryString")?;
    assert_eq!(query.len(), 1);
    assert_eq!(query[0]["name"], "q");
    assert!(
        query[0]["value"]
            .as_str()
            .is_some_and(|value| value.ends_with('…'))
    );
    assert_eq!(query[0]["comment"], "Value truncated.");
    Ok(())
}

#[test]
fn omits_complete_bodies_with_unknown_or_invalid_encoding() -> TestResult {
    for (encoding, reason) in [
        ("identity, Custom, ", "Unsupported Content-Encoding"),
        ("gzip", "Could not decompress"),
    ] {
        let record = ExchangeBuilder::http(Method::GET, format!("http://{TEST_HOST}/"))?.respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_ENCODING, HeaderValue::from_static(encoding))
                .body(b"readable wire bytes", BodyLifecycle::Complete),
        )?;
        let options = HarOptions {
            include_bodies: true,
            ..HarOptions::default()
        };
        let har = document(&[record], &options, SystemTime::now());
        let [entry] = entries(&har) else {
            return Err("expected one entry".into());
        };
        let content = &entry["response"]["content"];
        assert!(content.get("text").is_none());
        assert!(
            content["comment"]
                .as_str()
                .is_some_and(|note| note.contains(reason))
        );
    }
    Ok(())
}

#[test]
fn truncated_binary_and_compressed_bodies_are_marked() -> TestResult {
    let get = || -> Result<ExchangeBuilder, Box<dyn Error>> {
        Ok(
            ExchangeBuilder::http(Method::GET, format!("http://{TEST_HOST}/"))?
                .header(HOST, HeaderValue::from_static(TEST_HOST))
                .header(CONNECTION, HeaderValue::from_static("close")),
        )
    };
    let large = "a".repeat(BODY_PREVIEW_BYTES + 100);
    let truncated = get()?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
            .header(
                CONTENT_LENGTH,
                HeaderValue::try_from(large.len().to_string())?,
            )
            .body(large.as_bytes(), BodyLifecycle::Complete),
    )?;
    let binary = get()?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(
                CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            )
            .header(CONTENT_LENGTH, HeaderValue::from_static("3"))
            .body(vec![0xff, 0x00, 0x80], BodyLifecycle::Complete),
    )?;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(b"decoded text")?;
    let gzip = encoder.finish()?;
    let compressed = get()?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
            .header(CONTENT_ENCODING, HeaderValue::from_static("gzip"))
            .header(
                CONTENT_LENGTH,
                HeaderValue::try_from(gzip.len().to_string())?,
            )
            .body(gzip.clone(), BodyLifecycle::Complete),
    )?;

    let options = HarOptions {
        include_bodies: true,
        include_sensitive_headers: false,
        ..HarOptions::default()
    };
    let har = document(
        &[truncated, binary, compressed],
        &options,
        SystemTime::now(),
    );
    let [truncated, binary, compressed] = entries(&har) else {
        return Err("expected three entries".into());
    };
    let content = &truncated["response"]["content"];
    assert_eq!(
        content["text"].as_str().map(str::len),
        Some(BODY_PREVIEW_BYTES)
    );
    assert_eq!(content["size"], large.len());
    assert!(
        content["comment"]
            .as_str()
            .is_some_and(|comment| comment.starts_with("Truncated: only the first 8192 of"))
    );
    let content = &binary["response"]["content"];
    assert_eq!(content["text"], "/wCA");
    assert_eq!(content["encoding"], "base64");
    let content = &compressed["response"]["content"];
    assert_eq!(content["text"], "decoded text");
    assert_eq!(content["size"], 12);
    assert_eq!(compressed["response"]["bodySize"], gzip.len());
    assert_eq!(content["compression"], gzip.len() - 12);
    assert_har_1_2(&har);
    Ok(())
}

#[test]
fn an_interrupted_compressed_body_is_omitted_even_if_its_bytes_decode() -> TestResult {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(b"decoded text")?;
    let record = ExchangeBuilder::http(Method::GET, format!("http://{TEST_HOST}/"))?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_ENCODING, HeaderValue::from_static("gzip"))
            .body(encoder.finish()?, BodyLifecycle::Interrupted),
    )?;
    let options = HarOptions {
        include_bodies: true,
        include_sensitive_headers: false,
        ..HarOptions::default()
    };
    let har = document(&[record], &options, SystemTime::now());
    let [entry] = entries(&har) else {
        return Err("expected one entry".into());
    };
    let content = &entry["response"]["content"];
    assert!(content.get("text").is_none());
    assert!(
        content["comment"]
            .as_str()
            .is_some_and(|note| note.contains("partial compressed body"))
    );
    Ok(())
}

#[test]
fn failures_tunnels_and_pending_requests_follow_the_documented_mapping() -> TestResult {
    let host = HeaderValue::from_static(TEST_HOST);
    let tunnel = ExchangeBuilder::connect(TEST_HOST)
        .header(HOST, host.clone())
        .tunnel(4, 5, TunnelState::Closed)?;
    let pending = ExchangeBuilder::http(Method::GET, format!("http://{TEST_HOST}/slow"))?
        .header(HOST, host.clone())
        .request_body(Vec::new(), BodyLifecycle::Complete)
        .in_flight()?;
    let failed = ExchangeBuilder::http(Method::GET, format!("http://{TEST_HOST}/"))?
        .header(HOST, host)
        .header(CONNECTION, HeaderValue::from_static("close"))
        .fail(FailureStage::Connect, "connection refused")?;

    let har = document(
        &[tunnel, pending, failed],
        &HarOptions::default(),
        SystemTime::now(),
    );
    assert_har_1_2(&har);
    let [tunnel, pending, failed] = entries(&har) else {
        return Err("expected three entries".into());
    };
    assert_eq!(tunnel["request"]["method"], "CONNECT");
    assert_eq!(tunnel["request"]["url"], format!("https://{TEST_HOST}"));
    assert_eq!(tunnel["request"]["bodySize"], 4);
    assert_eq!(tunnel["response"]["status"], 200);
    assert_eq!(tunnel["response"]["bodySize"], 5);
    assert!(
        tunnel["comment"]
            .as_str()
            .is_some_and(|comment| comment.starts_with("CONNECT tunnel to"))
    );
    assert_eq!(pending["response"]["status"], 0);
    assert!(pending["response"].get("_error").is_none());
    assert!(
        pending["comment"]
            .as_str()
            .is_some_and(|comment| comment.contains("Still waiting"))
    );
    assert_eq!(failed["response"]["status"], 0);
    assert!(
        failed["response"]["_error"]
            .as_str()
            .is_some_and(|error| error.starts_with("Connection"))
    );
    Ok(())
}

#[test]
fn write_creates_a_private_file_and_never_replaces_one() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("export.har");
    let har = document(&[], &HarOptions::default(), SystemTime::now());
    assert_eq!(write(&path, &har)?, path);
    let written: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(written, har);
    assert_har_1_2(&written);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&path)?.permissions().mode() & 0o077, 0);
    }
    let error = write(&path, &serde_json::json!({}))
        .err()
        .ok_or("replaced")?;
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(&path)?)?,
        har
    );
    let missing = directory.path().join("missing").join("export.har");
    assert!(write(&missing, &har).is_err());
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
    Ok(())
}

/// Checks the fields and types HAR 1.2 requires, and that `time` is the sum
/// of the observed timings.
#[test]
fn empty_complete_request_differs_from_unavailable_and_incomplete_requests() -> TestResult {
    let options = HarOptions {
        include_bodies: true,
        include_sensitive_headers: false,
        ..HarOptions::default()
    };
    for (lifecycle, expected) in [
        (BodyLifecycle::Complete, None),
        (BodyLifecycle::Streaming, Some("still streaming")),
        (BodyLifecycle::Interrupted, Some("sender stopped")),
        (BodyLifecycle::Cancelled, Some("receiver stopped")),
    ] {
        let record = ExchangeBuilder::http(Method::POST, format!("http://{TEST_HOST}/"))?
            .request_body(Vec::new(), lifecycle)
            .in_flight()?;
        let har = document(&[record], &options, SystemTime::now());
        let request = &entries(&har)[0]["request"];
        assert_eq!(request["bodySize"], 0);
        match expected {
            None => assert!(request.get("postData").is_none()),
            Some(reason) => assert!(
                request["postData"]["comment"]
                    .as_str()
                    .is_some_and(|comment| comment.contains(reason))
            ),
        }
    }

    let record = ExchangeBuilder::http(Method::POST, format!("http://{TEST_HOST}/"))?
        .request_body(Vec::new(), BodyLifecycle::Complete)
        .in_flight()?;
    let preview = record
        .request()
        .body()
        .ok_or("missing request body")?
        .clone();
    preview.with_locked_prefix_for_test(|| {
        let har = document(&[record], &options, SystemTime::now());
        let request = &entries(&har)[0]["request"];
        assert!(
            request["postData"]["comment"]
                .as_str()
                .is_some_and(|comment| comment.contains("preview was being written"))
        );
    });
    Ok(())
}

fn assert_har_1_2(har: &Value) {
    let log = &har["log"];
    assert_eq!(log["version"], "1.2");
    assert!(log["creator"]["name"].is_string() && log["creator"]["version"].is_string());
    assert!(log["entries"].is_array());
    for entry in entries(har) {
        assert_entry(entry);
    }
}

fn assert_entry(entry: &Value) {
    let started = entry["startedDateTime"].as_str().unwrap_or_default();
    assert_eq!(started.len(), 24, "{started}");
    assert!(started.ends_with('Z') && started.as_bytes().get(10) == Some(&b'T'));
    assert!(entry["cache"].is_object());
    let request = &entry["request"];
    for field in ["method", "url", "httpVersion"] {
        assert!(request[field].is_string(), "request.{field}");
    }
    assert!(
        request["url"]
            .as_str()
            .is_some_and(|url| url.starts_with("http://") || url.starts_with("https://"))
    );
    let response = &entry["response"];
    assert!(response["status"].is_u64());
    for field in ["statusText", "httpVersion", "redirectURL"] {
        assert!(response[field].is_string(), "response.{field}");
    }
    for message in [request, response] {
        assert_message(message);
    }
    assert!(request["queryString"].is_array());
    if let Some(post_data) = request.get("postData") {
        assert!(post_data["mimeType"].is_string() && post_data["text"].is_string());
    }
    let content = &response["content"];
    assert!(content["size"].is_i64() && content["mimeType"].is_string());
    assert_timings(entry);
}

fn assert_message(message: &Value) {
    for field in ["cookies", "headers"] {
        assert!(message[field].is_array(), "{field}");
    }
    for field in ["headersSize", "bodySize"] {
        assert!(message[field].is_i64(), "{field}");
    }
    for header in message["headers"].as_array().into_iter().flatten() {
        assert!(header["name"].is_string() && header["value"].is_string());
    }
}

/// Checks that required phases are observed, optional ones are `-1` when
/// not, and `time` is their sum (`ssl` is already part of `connect`).
fn assert_timings(entry: &Value) {
    let timings = &entry["timings"];
    let mut sum = 0.0;
    for phase in [
        "blocked", "dns", "connect", "send", "wait", "receive", "ssl",
    ] {
        let value = timings[phase].as_f64().unwrap_or(f64::NAN);
        let required = matches!(phase, "send" | "wait" | "receive");
        assert!(
            value >= 0.0 || (!required && (value + 1.0).abs() < f64::EPSILON),
            "{phase}"
        );
        if value >= 0.0 && phase != "ssl" {
            sum += value;
        }
    }
    let time = entry["time"].as_f64().unwrap_or(f64::NAN);
    assert!((time - sum).abs() < 0.01, "time {time} != timings {sum}");
}

#[test]
fn reused_connection_exports_connection_id_and_unobserved_connect_timing() -> TestResult {
    let conn_id = http_inspector_exchange::ConnectionId::new(42);
    let record = ExchangeBuilder::http(Method::GET, format!("http://{TEST_HOST}/reused"))?
        .reused_connection(conn_id)
        .respond(ResponseFixture::new(StatusCode::OK).body("ok", BodyLifecycle::Complete))?;
    let har = document(&[record], &HarOptions::default(), SystemTime::now());
    assert_har_1_2(&har);
    let [entry] = entries(&har) else {
        return Err("expected one entry".into());
    };
    assert_eq!(entry["connection"], "42");
    assert_eq!(entry["timings"]["connect"], -1);
    Ok(())
}

#[test]
fn redacts_named_query_values_in_url_and_query_string() -> TestResult {
    let record = target_exchange(
        "/p?a=1&token=secret-one&b=2&token=secret-two&flag&empty=#frag?token=infrag",
        false,
    );
    let options = HarOptions {
        redacted_query_keys: vec!["token".into(), "empty".into(), "flag".into()],
        ..HarOptions::default()
    };

    let har = document(&[record], &options, SystemTime::now());
    assert_har_1_2(&har);
    let text = serde_json::to_string(&har)?;
    assert!(!text.contains("secret-one"));
    assert!(!text.contains("secret-two"));
    assert!(!text.contains("token=secret"));

    let [entry] = entries(&har) else {
        return Err("expected one entry".into());
    };
    assert_eq!(
        entry["request"]["url"],
        format!(
            "http://{TEST_HOST}/p?a=1&token=[REDACTED]&b=2&token=[REDACTED]&flag&empty=[REDACTED]#frag?token=infrag"
        )
    );
    assert_eq!(
        entry["request"]["queryString"],
        serde_json::json!([
            {"name": "a", "value": "1"},
            {"name": "token", "value": "[REDACTED]"},
            {"name": "b", "value": "2"},
            {"name": "token", "value": "[REDACTED]"},
            {"name": "flag", "value": ""},
            {"name": "empty", "value": "[REDACTED]"},
        ])
    );
    assert!(har["log"]["comment"].as_str().is_some_and(|comment| {
        comment.ends_with(" Query values for: token, empty were replaced with [REDACTED].")
    }));
    Ok(())
}

#[test]
fn query_redaction_matches_case_and_percent_encoded_names_and_preserves_wire_bytes() -> TestResult {
    let record = target_exchange(
        "/p?a=1&&Token=secA&to%6Ben=secB&access%5Ftoken=secC&a+b=secD&other=keep&",
        false,
    );
    let options = HarOptions {
        redacted_query_keys: vec![
            " Access_Token ".into(),
            "token".into(),
            "TOKEN".into(),
            "a b".into(),
            "unused".into(),
            "   ".into(),
        ],
        ..HarOptions::default()
    };

    let har = document(&[record], &options, SystemTime::now());
    assert_har_1_2(&har);
    let text = serde_json::to_string(&har)?;
    for secret in ["secA", "secB", "secC", "secD"] {
        assert!(!text.contains(secret), "{secret} leaked");
    }

    let [entry] = entries(&har) else {
        return Err("expected one entry".into());
    };
    assert_eq!(
        entry["request"]["url"],
        format!(
            "http://{TEST_HOST}/p?a=1&&Token=[REDACTED]&to%6Ben=[REDACTED]&access%5Ftoken=[REDACTED]&a+b=[REDACTED]&other=keep&"
        )
    );
    assert_eq!(
        entry["request"]["queryString"],
        serde_json::json!([
            {"name": "a", "value": "1"},
            {"name": "Token", "value": "[REDACTED]"},
            {"name": "to%6Ben", "value": "[REDACTED]"},
            {"name": "access%5Ftoken", "value": "[REDACTED]"},
            {"name": "a+b", "value": "[REDACTED]"},
            {"name": "other", "value": "keep"},
        ])
    );
    assert!(har["log"]["comment"].as_str().is_some_and(|comment| {
        comment
            .ends_with(" Query values for: Access_Token, token, a b were replaced with [REDACTED].")
    }));
    Ok(())
}

#[test]
fn query_redaction_covers_truncated_urls() -> TestResult {
    let truncated_value = target_exchange("/p?a=1&token=secret-prefix…", true);
    let truncated_name = target_exchange("/p?a=1&toke…", true);
    let options = HarOptions {
        redacted_query_keys: vec!["token".into()],
        ..HarOptions::default()
    };

    let har = document(
        &[truncated_value, truncated_name],
        &options,
        SystemTime::now(),
    );
    assert_har_1_2(&har);
    let text = serde_json::to_string(&har)?;
    assert!(!text.contains("secret-prefix"));

    let [value_entry, name_entry] = entries(&har) else {
        return Err("expected two entries".into());
    };
    assert_eq!(
        value_entry["request"]["url"],
        format!("http://{TEST_HOST}/p?a=1&token=[REDACTED]")
    );
    assert_eq!(value_entry["comment"], TRUNCATED_URL_NOTE);
    assert_eq!(
        value_entry["request"]["queryString"],
        serde_json::json!([
            {"name": "a", "value": "1"},
            {"name": "token", "value": "[REDACTED]", "comment": "Value truncated."},
        ])
    );
    assert_eq!(
        name_entry["request"]["url"],
        format!("http://{TEST_HOST}/p?a=1&toke…")
    );
    assert_eq!(
        name_entry["request"]["queryString"],
        serde_json::json!([
            {"name": "a", "value": "1"},
            {"name": "toke…", "value": "", "comment": "Value truncated."},
        ])
    );
    assert!(har["log"]["comment"].as_str().is_some_and(|comment| {
        comment.ends_with(" Query values for: token were replaced with [REDACTED].")
    }));
    Ok(())
}

#[test]
fn query_redaction_leaves_connect_and_unmatched_entries_unchanged() -> TestResult {
    let connect = ExchangeBuilder::connect(TEST_HOST).tunnel(4, 5, TunnelState::Closed)?;
    let unmatched = target_exchange("/p?other=1&flag#frag", false);
    let empty_query = target_exchange("/p?#frag", false);
    let options = HarOptions {
        redacted_query_keys: vec!["token".into()],
        ..HarOptions::default()
    };

    let now = SystemTime::now();
    let records = [connect, unmatched, empty_query];
    let baseline = document(&records, &HarOptions::default(), now);
    let redacted = document(&records, &options, now);
    assert_har_1_2(&redacted);
    assert_eq!(redacted, baseline);
    Ok(())
}
