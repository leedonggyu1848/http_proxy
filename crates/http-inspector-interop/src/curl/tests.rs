use super::*;
use http_inspector_exchange::{
    BodyPreviewWriter, CapturedHeader, ExchangeWriter, HeaderPreview, RecordId, SessionId,
};

fn exchange(
    method: Method,
    target: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Exchange {
    let writer = writer(method, target, headers);
    if let Some(body) = body {
        let preview = BodyPreviewWriter::new(8 * 1024);
        preview.observe(body);
        preview.complete();
        writer.attach_request_body(preview.preview());
    }
    writer.exchange().clone()
}

fn writer(method: Method, target: &str, headers: &[(&str, &str)]) -> ExchangeWriter {
    let headers = HeaderPreview::new(
        headers
            .iter()
            .map(|(name, value)| CapturedHeader::new((*name).into(), (*value).into()))
            .collect(),
        false,
    );
    ExchangeWriter::start(
        RecordId::new(1),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(method, target.to_owned(), headers, Vec::new()),
    )
}

fn command(exchange: &Exchange) -> String {
    curl_command(exchange, RedactedHeaders::Omit).map_or_else(
        |error| error.to_string(),
        |command| command.text().to_owned(),
    )
}

#[test]
fn quotes_special_characters_as_one_literal_word() {
    assert_eq!(quote("plain"), "'plain'");
    assert_eq!(quote("it's"), "'it'\\''s'");
    assert_eq!(quote("$HOME \\n `x`"), "'$HOME \\n `x`'");
    assert_eq!(quote("줄\n바꿈"), "'줄\n바꿈'");
    assert_eq!(quote(""), "''");
}

#[test]
fn encodes_unprintable_bytes_for_printf() {
    assert_eq!(
        printf_format(b"a\0b\\c%d'\n\xff"),
        "a\\000b\\\\c%%d'\\012\\377"
    );
    // Only a leading dash could be read as a printf option.
    assert_eq!(printf_format(b"-a-\x01"), "\\055a-\\001");
    assert_eq!(printf_format(b"--b\r\n"), "\\055-b\\015\\012");
}

#[test]
fn get_omits_method_framing_and_host_matching_the_url() {
    let record = exchange(
        Method::GET,
        "http://example.test/a?b=1",
        &[
            ("host", "example.test"),
            ("user-agent", "agent"),
            ("accept", "*/*"),
            ("proxy-connection", "keep-alive"),
            ("connection", "keep-alive, x-hop"),
            ("x-hop", "1"),
            ("te", "trailers"),
        ],
        None,
    );
    assert_eq!(
        command(&record),
        "curl 'http://example.test/a?b=1' \\\n  -H 'user-agent: agent' \\\n  -H 'accept: */*'"
    );
}

#[test]
fn repeated_connection_options_remove_fields_without_reordering_duplicates() {
    let record = exchange(
        Method::GET,
        "http://example.test/",
        &[
            ("x-kept", "first"),
            ("connection", "x-first"),
            ("x-first", "drop"),
            ("x-kept", "second"),
            ("Connection", " X-SECOND, x-first"),
            ("X-SECOND", "drop"),
            ("x-last", "third"),
        ],
        None,
    );
    assert_eq!(
        command(&record),
        "curl 'http://example.test/' \\\n  -H 'x-kept: first' \\\n  -H 'x-kept: second' \\\n  -H 'x-last: third' \\\n  -H 'User-Agent:' \\\n  -H 'Accept:'"
    );
}

#[test]
fn post_body_with_special_characters_stays_literal() {
    let body = "it's $HOME\n\\ 한글\t".as_bytes();
    let record = exchange(
        Method::POST,
        "http://example.test/",
        &[
            ("host", "other.test"),
            ("content-type", "text/plain"),
            ("x-quote", "a'b $c \\d 한"),
            ("x-empty", ""),
            ("accept-encoding", "gzip"),
            ("content-length", "20"),
        ],
        Some(body),
    );
    assert_eq!(
        command(&record),
        "curl 'http://example.test/' \\\n  -H 'host: other.test' \\\n  \
             -H 'content-type: text/plain' \\\n  -H 'x-quote: a'\\''b $c \\d 한' \\\n  \
             -H 'x-empty;' \\\n  -H 'accept-encoding: gzip' \\\n  -H 'User-Agent:' \\\n  \
             -H 'Accept:' \\\n  -H 'Expect:' \\\n  --data-binary 'it'\\''s $HOME\n\\ 한글\t' \\\n  --compressed"
    );
}

#[test]
fn binary_or_at_prefixed_bodies_are_piped_from_printf() {
    let multipart = b"--b\r\nContent-Disposition: form-data; name=\"f\"\r\n\r\nv\r\n--b--\r\n";
    for body in [
        &b"\x1f\x8b\0\xff"[..],
        b"@/etc/passwd",
        b"a\r\nb",
        b"-x\x01",
        multipart,
    ] {
        let record = exchange(
            Method::PUT,
            "http://example.test/",
            &[
                ("content-type", "application/octet-stream"),
                ("user-agent", "u"),
                ("accept", "a"),
            ],
            Some(body),
        );
        let text = command(&record);
        assert!(
            text.starts_with(&format!(
                "printf {} | curl -X PUT ",
                quote(&printf_format(body))
            )),
            "{text}"
        );
        assert!(text.ends_with("--data-binary @-"), "{text}");
    }
}

#[test]
fn methods_differing_from_the_curl_default_are_explicit() {
    let headers = [("user-agent", "u"), ("accept", "a")];
    let with =
        |method, body: Option<&[u8]>| command(&exchange(method, "http://h.test/", &headers, body));
    assert!(with(Method::HEAD, None).starts_with("curl --head 'http://h.test/'"));
    assert!(with(Method::DELETE, None).starts_with("curl -X DELETE 'http://h.test/'"));
    assert!(with(Method::GET, Some(b"q")).starts_with("curl -X GET 'http://h.test/'"));
    assert!(with(Method::POST, None).starts_with("curl -X POST 'http://h.test/'"));
    assert!(with(Method::POST, Some(b"q")).starts_with("curl 'http://h.test/'"));
    let empty_post = exchange(
        Method::POST,
        "http://h.test/",
        &[
            ("user-agent", "u"),
            ("accept", "a"),
            ("content-length", "0"),
        ],
        Some(b""),
    );
    assert!(command(&empty_post).contains("--data-binary ''"));
    assert!(
        command(&exchange(Method::GET, "http://h.test/{a}", &headers, None)).contains("--globoff")
    );
}

#[test]
fn redacted_headers_are_omitted_or_replaced_by_placeholders() {
    let record = exchange(
        Method::GET,
        "https://example.test/",
        &[
            ("authorization", "[REDACTED]"),
            ("cookie", "[REDACTED]"),
            ("cookie", "[REDACTED]"),
            ("proxy-authorization", "[REDACTED]"),
            ("user-agent", "u"),
            ("accept", "a"),
        ],
        None,
    );
    let omitted = curl_command(&record, RedactedHeaders::Omit);
    assert_eq!(
        omitted.as_ref().map(CurlCommand::text),
        Ok("curl 'https://example.test/' \\\n  -H 'user-agent: u' \\\n  -H 'accept: a'")
    );
    assert_eq!(
        omitted.as_ref().map(CurlCommand::redacted_headers),
        Ok(&["authorization".to_owned(), "cookie".to_owned()][..])
    );
    assert_eq!(omitted.map(|command| command.has_placeholders()), Ok(false));
    let placeholders = curl_command(&record, RedactedHeaders::Placeholder);
    assert!(
        placeholders
            .as_ref()
            .is_ok_and(|command| command.has_placeholders()
                && command.text().contains("-H 'authorization: <REDACTED>'")
                && command.text().matches("-H 'cookie: <REDACTED>'").count() == 2
                && !command.text().contains("proxy-authorization"))
    );
}

#[test]
fn refuses_requests_that_cannot_be_reproduced() {
    let headers = [("user-agent", "u")];
    let truncated = ExchangeWriter::start(
        RecordId::new(1),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::GET,
            "http://h.test/aaaa…".into(),
            HeaderPreview::default(),
            Vec::new(),
        )
        .with_target_truncated(true),
    );
    assert_eq!(
        curl_command(truncated.exchange(), RedactedHeaders::Omit),
        Err(CurlUnavailable::TruncatedUrl)
    );
    let unmarked = exchange(Method::GET, "http://h.test/aaaa…", &headers, None);
    assert!(curl_command(&unmarked, RedactedHeaders::Omit).is_ok());
    let lossy = exchange(
        Method::GET,
        "http://h.test/",
        &[("x-raw", "a\u{fffd}")],
        None,
    );
    assert_eq!(
        curl_command(&lossy, RedactedHeaders::Omit),
        Err(CurlUnavailable::UnreproducibleHeader("x-raw".into()))
    );
    let duplicate_lossy = exchange(
        Method::GET,
        "http://h.test/",
        &[("x-raw", "valid"), ("x-raw", "a\u{fffd}")],
        None,
    );
    assert_eq!(
        curl_command(&duplicate_lossy, RedactedHeaders::Omit),
        Err(CurlUnavailable::UnreproducibleHeader("x-raw".into()))
    );
    let undeclared = exchange(
        Method::POST,
        "http://h.test/",
        &[("content-length", "3")],
        None,
    );
    assert_eq!(
        curl_command(&undeclared, RedactedHeaders::Omit),
        Err(CurlUnavailable::BodyNotCaptured)
    );
}

#[test]
fn refuses_bodies_not_complete_in_memory() {
    let headers = [("user-agent", "u")];
    let long = writer(Method::POST, "http://h.test/", &headers);
    let preview = BodyPreviewWriter::new(4);
    preview.observe(b"abcdef");
    long.attach_request_body(preview.preview());
    let long = long.exchange();
    assert_eq!(
        curl_command(long, RedactedHeaders::Omit),
        Err(CurlUnavailable::BodyInProgress)
    );
    preview.complete();
    assert_eq!(
        curl_command(long, RedactedHeaders::Omit),
        Err(CurlUnavailable::BodyTruncated {
            retained: 4,
            observed: 6
        })
    );

    let cut = writer(Method::POST, "http://h.test/", &headers);
    let preview = BodyPreviewWriter::new(8);
    preview.cancel();
    cut.attach_request_body(preview.preview());
    assert_eq!(
        curl_command(cut.exchange(), RedactedHeaders::Omit),
        Err(CurlUnavailable::BodyIncomplete)
    );
}

#[test]
fn refuses_headerless_and_tunnel_records() {
    let omitted = ExchangeWriter::start(
        RecordId::new(2),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::GET,
            "http://h.test/".into(),
            HeaderPreview::new(Vec::new(), true),
            Vec::new(),
        ),
    );
    let omitted = omitted.exchange();
    assert_eq!(
        curl_command(omitted, RedactedHeaders::Omit),
        Err(CurlUnavailable::OmittedHeaders)
    );

    let tunnel = ExchangeWriter::start(
        RecordId::new(3),
        SessionId::next(),
        CaptureSource::Connect,
        CapturedRequest::new(
            Method::CONNECT,
            "h.test:443".into(),
            HeaderPreview::default(),
            Vec::new(),
        ),
    );
    let tunnel = tunnel.exchange();
    assert_eq!(
        curl_unavailable_reason(tunnel),
        Some(CurlUnavailable::Tunnel)
    );
    assert_eq!(
        curl_command(tunnel, RedactedHeaders::Omit),
        Err(CurlUnavailable::Tunnel)
    );
}
