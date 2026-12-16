use http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, SET_COOKIE};
use http::{HeaderName, HeaderValue, Method, StatusCode};
use http_inspector_exchange::{
    BodyLifecycle, Exchange, ExchangeBuilder, FailureStage, ResponseFixture, TunnelState,
};

use super::{FilterKey, FilterProblem, FilterQuery, TextTerm};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn preserves_plain_words_urls_addresses_and_quoted_phrases() {
    let query = FilterQuery::parse(
        r#"localhost:8080 127.0.0.1:8080 [::1]:8080 http://example.test/a HTTPS://example.test/b "connection refused" -token "tag:value""#,
    );
    assert!(!query.has_fields());
    assert!(query.diagnostics.is_empty());
    assert_eq!(
        query.text,
        [
            ("localhost:8080", false),
            ("127.0.0.1:8080", false),
            ("[::1]:8080", false),
            ("http://example.test/a", false),
            ("HTTPS://example.test/b", false),
            ("connection refused", false),
            ("token", true),
            ("tag:value", false),
        ]
        .map(|(text, excluded)| TextTerm {
            text: text.into(),
            excluded
        })
    );
}

#[test]
fn skips_invalid_terms_and_reports_their_spans() -> TestResult {
    let input = "한글 methd:POST status:abc method:GET size:>abc duration:12m status:400, body:token url:\"oops";
    let query = FilterQuery::parse(input);
    let terms: Vec<_> = query
        .diagnostics
        .iter()
        .filter_map(|error| input.get(error.span.clone()))
        .collect();
    assert_eq!(
        terms,
        [
            "methd:POST",
            "status:abc",
            "size:>abc",
            "duration:12m",
            "status:400,",
            "body:token",
            "url:\"oops"
        ]
    );
    let problems: Vec<_> = query
        .diagnostics
        .iter()
        .map(|error| &error.problem)
        .collect();
    assert_eq!(
        problems,
        [
            &FilterProblem::UnknownKey("methd".into()),
            &FilterProblem::InvalidValue {
                key: FilterKey::Status,
                value: "abc".into()
            },
            &FilterProblem::InvalidValue {
                key: FilterKey::Size,
                value: ">abc".into()
            },
            &FilterProblem::InvalidValue {
                key: FilterKey::Duration,
                value: "12m".into()
            },
            &FilterProblem::MissingValue(FilterKey::Status),
            &FilterProblem::ReservedKey("body".into()),
            &FilterProblem::UnclosedQuote,
        ]
    );
    let get = ExchangeBuilder::http(Method::GET, "http://localhost:8080/")?.in_flight()?;
    let post = ExchangeBuilder::http(Method::POST, "http://localhost:8080/")?.in_flight()?;
    assert!(query.matches(&get));
    assert!(!query.matches(&post));
    Ok(())
}

#[test]
fn rejects_malformed_status_classes() {
    let input = "status:04xx status:004xx status:+4xx -status:04xx status:0xx status:6xx status:xx";
    let query = FilterQuery::parse(input);
    let terms: Vec<_> = query
        .diagnostics
        .iter()
        .filter_map(|error| input.get(error.span.clone()))
        .collect();
    assert_eq!(
        terms,
        [
            "status:04xx",
            "status:004xx",
            "status:+4xx",
            "-status:04xx",
            "status:0xx",
            "status:6xx",
            "status:xx",
        ]
    );
    assert!(query.diagnostics.iter().all(|error| matches!(
        error.problem,
        FilterProblem::InvalidValue {
            key: FilterKey::Status,
            ..
        }
    )));
}

#[test]
fn matches_status_classes() -> TestResult {
    let record = ExchangeBuilder::http(Method::GET, "http://example.test/")?
        .respond(ResponseFixture::new(StatusCode::NOT_FOUND))?;
    for (input, expected) in [
        ("status:1xx", false),
        ("status:2xx", false),
        ("status:3xx", false),
        ("status:4xx", true),
        ("status:5xx", false),
        ("status:4xx,5xx", true),
        ("-status:4xx", false),
        ("status:4XX", true),
    ] {
        let query = FilterQuery::parse(input);
        assert!(query.diagnostics.is_empty(), "{input}");
        assert_eq!(query.matches(&record), expected, "{input}");
    }
    Ok(())
}

#[test]
fn matches_fields_and_combinations_against_captured_values() -> TestResult {
    let record = ExchangeBuilder::http(
        Method::POST,
        "http://api.example.test:8080/api/users?page=1",
    )?
    .header(
        AUTHORIZATION,
        HeaderValue::from_static("Bearer PRIVATE_SENTINEL"),
    )
    .header(COOKIE, HeaderValue::from_static("session=PRIVATE_SENTINEL"))
    .header(
        HeaderName::from_static("x-tag"),
        HeaderValue::from_static("first, second"),
    )
    .header(
        HeaderName::from_static("x-empty"),
        HeaderValue::from_static(""),
    )
    .respond(
        ResponseFixture::new(StatusCode::NOT_FOUND)
            .header(
                CONTENT_TYPE,
                HeaderValue::from_static("application/problem+json; charset=utf-8"),
            )
            .header(
                SET_COOKIE,
                HeaderValue::from_static("session=PRIVATE_SENTINEL"),
            )
            .body(vec![b'x'; 11 * 1024], BodyLifecycle::Complete),
    )?;
    for (input, expected) in [
        ("method:POST url:/api/users", true),
        ("method:POST url:/api/orders", false),
        ("MeThOd:GET,pOsT -url:/static/ status:4XX", true),
        ("method:POS", false),
        ("-method:POST,GET", false),
        ("host:API.EXAMPLE.TEST:8080", true),
        ("domain:*.example.test", true),
        ("host:*.example.test:8080", true),
        ("host:*.example.test:80", false),
        ("host:*.api.example.test", false),
        ("url:localhost", false),
        ("path:?PAGE=1", true),
        ("path:api.example.test", false),
        (
            "status:404 status:>=400 status:<405 status:<=404 status:=404",
            true,
        ),
        ("status:200,404", true),
        ("status:>404", false),
        ("status:400", false),
        ("type:JSON", true),
        ("type:problem+json", false),
        (
            "header:Authorization req-header:cookie res-header:set-cookie",
            true,
        ),
        ("req-header:set-cookie", false),
        ("res-header:authorization", false),
        ("header:authorization=PRIVATE_SENTINEL", false),
        ("header:cookie=PRIVATE_SENTINEL", false),
        ("res-header:set-cookie=session", false),
        ("header:authorization=[redacted]", true),
        ("res-header:content-type=problem+json", true),
        (r#"header:"x-tag=first, second",x-none"#, true),
        ("header:x-empty=", true),
        ("header:x-tag=", false),
        ("size:>10kb size:<1MB size:=11264B", true),
        ("size:<=10kb", false),
        ("duration:<1s time:<=1000ms", true),
        ("is:failed,pending,tunnel,replay,https", false),
    ] {
        let query = FilterQuery::parse(input);
        assert!(
            query.diagnostics.is_empty(),
            "{input}: {:?}",
            query.diagnostics
        );
        assert_eq!(query.matches(&record), expected, "{input}");
    }
    Ok(())
}

#[test]
fn matches_outcome_types_connection_targets_and_replays() -> TestResult {
    let pending = ExchangeBuilder::http(Method::GET, "http://localhost:8080/")?.in_flight()?;
    let failed = ExchangeBuilder::http(Method::GET, "http://localhost:8080/")?
        .fail(FailureStage::Connect, "connection refused")?;
    let tunnel =
        ExchangeBuilder::connect("api.example.test:443").tunnel(0, 100, TunnelState::Closed)?;
    let inspection = ExchangeBuilder::connect("api.example.test:443").inspection_established()?;
    let replay = ExchangeBuilder::http(Method::GET, "http://localhost:8080/replay")?
        .replay_of(pending.id())
        .respond(ResponseFixture::new(StatusCode::OK))?;
    for (record, yes, no) in [
        (&pending, "is:pending", "status:>=100"),
        (&failed, "is:failed", "size:>0"),
        (
            &tunnel,
            "is:tunnel is:https host:api.example.test:443",
            "path:/",
        ),
        (&inspection, "is:https", "is:tunnel"),
        (&replay, "is:replay", "is:https"),
    ] {
        assert!(FilterQuery::parse(yes).matches(record), "{yes}");
        assert!(!FilterQuery::parse(no).matches(record), "{no}");
    }
    Ok(())
}

#[test]
fn completion_requires_a_whole_unquoted_key() -> TestResult {
    let text = r#"header:"한글 \"quoted status:" -DOMAIN:"#;
    let inside = text.find("status:").ok_or("missing quoted status")?;
    assert_eq!(
        FilterKey::for_completion(text, inside..inside + "status:".len()),
        None
    );
    let hostname = text.find("-DOMAIN:").ok_or("missing host key")?;
    assert_eq!(
        FilterKey::for_completion(text, hostname..text.len()),
        Some((FilterKey::Host, true))
    );
    assert_eq!(FilterKey::for_completion("status:404", 0..7), None);
    assert_eq!(
        FilterKey::for_completion(r#""unclosed status:"#, 10..17),
        None
    );
    Ok(())
}

#[test]
fn diagnostic_display_preserves_parser_messages() {
    for (input, problem, message) in [
        ("url:\"oops", FilterProblem::UnclosedQuote, "Unclosed quote"),
        ("\"\"", FilterProblem::EmptyTerm, "Empty search term"),
        (
            "Body:x",
            FilterProblem::ReservedKey("Body".into()),
            "Reserved filter key `Body`",
        ),
        (
            "Methd:GET",
            FilterProblem::UnknownKey("Methd".into()),
            "Unknown filter key `Methd`",
        ),
        (
            "STATUS:",
            FilterProblem::MissingValue(FilterKey::Status),
            "Missing value for `status`",
        ),
        (
            "STATUS:abc",
            FilterProblem::InvalidValue {
                key: FilterKey::Status,
                value: "abc".into(),
            },
            "Invalid status value `abc`",
        ),
    ] {
        let query = FilterQuery::parse(input);
        assert_eq!(query.diagnostics.len(), 1, "{input}");
        assert_eq!(
            query.diagnostics.first().map(|d| &d.problem),
            Some(&problem),
            "{input}"
        );
        assert_eq!(problem.to_string(), message);
    }
}

fn host_records() -> Result<[(&'static str, Exchange); 11], Box<dyn std::error::Error>> {
    Ok([
        (
            "app",
            ExchangeBuilder::http(Method::GET, "http://App.Example.test/a")?.in_flight()?,
        ),
        (
            "app-port",
            ExchangeBuilder::http(Method::GET, "http://app.example.test:8080/b")?.in_flight()?,
        ),
        (
            "app-tls",
            ExchangeBuilder::inspected_https(Method::GET, "https://app.example.test/c")?
                .in_flight()?,
        ),
        (
            "app-tunnel",
            ExchangeBuilder::connect("app.example.test:443").tunnel(1, 1, TunnelState::Closed)?,
        ),
        (
            "app-userinfo",
            ExchangeBuilder::http(Method::GET, "http://user@APP.example.test.:81/")?.in_flight()?,
        ),
        (
            "sub",
            ExchangeBuilder::http(Method::GET, "http://cdn.app.example.test/")?.in_flight()?,
        ),
        (
            "longer",
            ExchangeBuilder::http(Method::GET, "http://app.example.test.evil/")?.in_flight()?,
        ),
        (
            "prefix",
            ExchangeBuilder::http(Method::GET, "http://myapp.example.test/")?.in_flight()?,
        ),
        (
            "v6",
            ExchangeBuilder::http(Method::GET, "http://[::1]:8080/")?.in_flight()?,
        ),
        (
            "v6-other",
            ExchangeBuilder::http(Method::GET, "http://[::10]/")?.in_flight()?,
        ),
        (
            "origin-form",
            ExchangeBuilder::http(Method::GET, "/app.example.test")?.in_flight()?,
        ),
    ])
}

#[test]
fn exact_host_matches_the_map_domain_on_any_port_and_keeps_legacy_substring() -> TestResult {
    let records = host_records()?;
    // Exact terms use the host the Map keys its graph nodes by.
    for (name, record) in &records {
        let map_host =
            crate::url::parse_exchange_target(record.request().target(), record.source())
                .map(|url| url.origin().host().to_owned());
        let exact = FilterQuery::parse("host:=app.example.test").matches(record);
        assert_eq!(
            exact,
            map_host.as_deref() == Some("app.example.test"),
            "{name}"
        );
    }
    for (input, expected) in [
        (
            "host:=app.example.test",
            &["app", "app-port", "app-tls", "app-tunnel", "app-userinfo"][..],
        ),
        (
            "domain:=APP.example.test.",
            &["app", "app-port", "app-tls", "app-tunnel", "app-userinfo"],
        ),
        ("host:=[::1]", &["v6"]),
        (
            "host:=app.example.test,=[::1]",
            &[
                "app",
                "app-port",
                "app-tls",
                "app-tunnel",
                "app-userinfo",
                "v6",
            ],
        ),
        (
            "host:\"=app.example.test\",=myapp.example.test",
            &[
                "app",
                "app-port",
                "app-tls",
                "app-tunnel",
                "app-userinfo",
                "prefix",
            ],
        ),
        (
            "-host:=app.example.test,=[::1]",
            &["sub", "longer", "prefix", "v6-other", "origin-form"],
        ),
        ("host:=app.example.test host:=[::1]", &[]),
        (
            "host:app.example.test",
            &[
                "app",
                "app-port",
                "app-tls",
                "app-tunnel",
                "app-userinfo",
                "sub",
                "longer",
                "prefix",
            ],
        ),
        ("host:::1", &["v6", "v6-other"]),
    ] {
        let query = FilterQuery::parse(input);
        assert!(
            query.diagnostics.is_empty(),
            "{input}: {:?}",
            query.diagnostics
        );
        let matched: Vec<_> = records
            .iter()
            .filter(|(_, record)| query.matches(record))
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(matched, expected, "{input}");
    }
    Ok(())
}

#[test]
fn exact_host_rejects_ports_paths_and_user_info() {
    for value in [
        "=",
        "=app.example.test:8080",
        "=[::1]:8080",
        "=::1",
        "=a/b",
        "=u@a.test",
    ] {
        let query = FilterQuery::parse(&format!("host:{value}"));
        assert_eq!(
            query.diagnostics.first().map(|d| &d.problem),
            Some(&FilterProblem::InvalidValue {
                key: FilterKey::Host,
                value: value.into(),
            }),
            "{value}"
        );
    }
}
