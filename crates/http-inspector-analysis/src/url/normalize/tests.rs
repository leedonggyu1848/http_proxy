use super::*;

#[test]
fn normalizes_host_case_and_default_ports() {
    let plain_url = parse_url("HTTP://Example.COM:80/api/v1/").ok_or("parse");
    assert!(plain_url.is_ok());
    if let Ok(url) = plain_url {
        assert_eq!(url.origin().to_string(), "http://example.com");
        assert_eq!(url.segments(), ["api", "v1"]);
        assert_eq!(url.path_only(), "http://example.com/api/v1");
    }

    let tls_url = parse_url("https://API.Example.com:443///users//profile/").ok_or("p");
    assert!(tls_url.is_ok());
    if let Ok(url) = tls_url {
        assert_eq!(url.origin().to_string(), "https://api.example.com");
        assert_eq!(url.segments(), ["users", "profile"]);
    }

    let custom_port = parse_url("https://Example.com:8443/v2").ok_or("p");
    assert!(custom_port.is_ok());
    if let Ok(url) = custom_port {
        assert_eq!(url.origin().to_string(), "https://example.com:8443");
        assert_eq!(url.origin().port(), Some(8443));
    }
}

#[test]
fn keeps_percent_encoding_in_keys_and_decodes_only_for_display() {
    let url = parse_url("https://example.com/docs/hello%20world/%ED%95%9C%EA%B8%80");
    assert!(url.is_some());
    if let Some(url) = url {
        assert_eq!(
            url.segments(),
            ["docs", "hello%20world", "%ED%95%9C%EA%B8%80"]
        );
        assert_eq!(percent_decode_display("hello%20world"), "hello world");
        assert_eq!(percent_decode_display("%ED%95%9C%EA%B8%80"), "한글");
        assert_eq!(percent_decode_display("bad%ZZescape"), "bad%ZZescape");
    }
}

#[test]
fn strips_query_values_and_fragments_completely() {
    let url = parse_url(
        "https://example.com/auth/callback?access_token=SUPER_SECRET_123&state=XYZ_999&empty_val=&flag#frag=secret",
    );
    assert!(url.is_some());
    if let Some(url) = url {
        assert_eq!(url.segments(), ["auth", "callback"]);
        assert_eq!(
            url.query_param_names(),
            ["access_token", "state", "empty_val", "flag"]
        );
        let path_only = url.path_only();
        assert!(!path_only.contains("SUPER_SECRET_123"));
        assert!(!path_only.contains("XYZ_999"));
        assert!(!path_only.contains("frag"));
    }
}

#[test]
fn parses_connect_tunnels_and_ipv6_authorities() {
    let tunnel = parse_exchange_target("Example.COM:443", CaptureSource::Connect);
    assert!(tunnel.is_some());
    if let Some(url) = tunnel {
        assert!(url.is_tunnel());
        assert_eq!(url.origin().to_string(), "https://example.com");
        assert_eq!(url.segments().len(), 0);
    }

    let ipv6 = parse_url("http://[::1]:8080/health");
    assert!(ipv6.is_some());
    if let Some(url) = ipv6 {
        assert_eq!(url.origin().host(), "[::1]");
        assert_eq!(url.origin().port(), Some(8080));
        assert_eq!(url.origin().to_string(), "http://[::1]:8080");
    }
}

#[test]
fn resolves_relative_and_absolute_redirect_locations_without_query_values() {
    let Some(base) = parse_url("https://app.example.com/auth/login?next=secret") else {
        unreachable!("base URL is valid");
    };
    let abs = resolve_location(&base, "https://id.other.com/oauth?code=SECRET_CODE");
    assert_eq!(
        abs.as_ref().map(NormalizedUrl::path_only).as_deref(),
        Some("https://id.other.com/oauth")
    );
    assert_eq!(
        abs.as_ref().map(NormalizedUrl::query_param_names),
        Some(&["code".to_owned()][..])
    );

    let root_rel = resolve_location(&base, "/dashboard/home?session=TOPSECRET");
    assert_eq!(
        root_rel.as_ref().map(NormalizedUrl::path_only).as_deref(),
        Some("https://app.example.com/dashboard/home")
    );

    let proto_rel = resolve_location(&base, "//cdn.example.com/static/app.js?v=42");
    assert_eq!(
        proto_rel.as_ref().map(NormalizedUrl::path_only).as_deref(),
        Some("https://cdn.example.com/static/app.js")
    );

    let rel = resolve_location(&base, "../welcome");
    assert_eq!(
        rel.as_ref().map(NormalizedUrl::path_only).as_deref(),
        Some("https://app.example.com/welcome")
    );

    // Relative Location with `://` inside a query parameter value must resolve as relative
    // and strip all query values cleanly (e.g. OAuth / login `?next=https://...`).
    let oauth_rel = resolve_location(
        &base,
        "/login?next=https://app.example.com/home?token=SECRET_REDIRECT",
    );
    assert_eq!(
        oauth_rel.as_ref().map(NormalizedUrl::path_only).as_deref(),
        Some("https://app.example.com/login")
    );
    assert_eq!(
        oauth_rel.as_ref().map(NormalizedUrl::query_param_names),
        Some(&["next".to_owned()][..])
    );
    assert!(
        oauth_rel
            .as_ref()
            .is_none_or(|url| !format!("{url:?}").contains("SECRET_REDIRECT"))
    );

    let dir_rel = resolve_location(&base, "callback?return_to=https://app.example.com/done");
    assert_eq!(
        dir_rel.as_ref().map(NormalizedUrl::path_only).as_deref(),
        Some("https://app.example.com/auth/callback")
    );
}

#[test]
fn rejects_hosts_with_whitespace_or_control_characters() {
    assert_eq!(parse_url("http://bad host.example/path"), None);
    assert_eq!(parse_url("http://evil\r\n.example/path"), None);
    assert_eq!(parse_url("http://tab\t.example:8080/path"), None);
    assert_eq!(parse_url("http://[::1 bad]/path"), None);
    assert_eq!(parse_origin_header("https://bad host.example"), None);
}

#[test]
fn parses_origin_header_and_rejects_null() {
    assert_eq!(parse_origin_header("null"), None);
    assert_eq!(parse_origin_header("NULL"), None);
    assert_eq!(
        parse_origin_header("https://Web.Example.com:443").map(|o| o.to_string()),
        Some("https://web.example.com".to_owned())
    );
}

#[test]
fn validates_and_normalizes_graph_hosts() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(
        GraphHost::parse("  API.Example.COM. ")?.as_str(),
        "api.example.com"
    );
    assert_eq!(GraphHost::parse("[2001:DB8::1]")?.as_str(), "[2001:db8::1]");

    for invalid in [
        "",
        "   ",
        ".",
        "...",
        "example.com:443",
        "example.com:",
        "[::1]:8080",
        "[]",
        "https://example.com",
        "example.com/path",
        "user@example.com",
        "bad host.test",
        "evil\r\n.test",
    ] {
        let err = GraphHost::parse(invalid);
        assert!(err.is_err(), "expected {invalid:?} to be rejected");
    }

    let http = http_inspector_exchange::ExchangeBuilder::http(
        http::Method::GET,
        "http://API.Example.COM.:8080/v1/items",
    )?
    .in_flight()?;
    assert_eq!(
        GraphHost::from_exchange(&http)
            .as_ref()
            .map(GraphHost::as_str),
        Some("api.example.com")
    );

    let connect = http_inspector_exchange::ExchangeBuilder::connect("Example.COM:443").tunnel(
        0,
        0,
        http_inspector_exchange::TunnelState::Closed,
    )?;
    assert_eq!(
        GraphHost::from_exchange(&connect)
            .as_ref()
            .map(GraphHost::as_str),
        Some("example.com")
    );

    let ipv6 =
        http_inspector_exchange::ExchangeBuilder::http(http::Method::GET, "http://[::1]:9000/ws")?
            .in_flight()?;
    assert_eq!(
        GraphHost::from_exchange(&ipv6)
            .as_ref()
            .map(GraphHost::as_str),
        Some("[::1]")
    );
    Ok(())
}
