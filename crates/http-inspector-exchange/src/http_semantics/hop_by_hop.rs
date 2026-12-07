//! Removal of hop-by-hop header fields before a message is forwarded.

use http::header::{
    CONNECTION, HeaderName, PROXY_AUTHENTICATE, PROXY_AUTHORIZATION, TE, TRAILER,
    TRANSFER_ENCODING, UPGRADE,
};
use http::{HeaderMap, HeaderValue};

const FIXED_HOP_BY_HOP: [&str; 3] = [
    "proxy-connection",
    "keep-alive",
    "proxy-authentication-info",
];

/// Removes fields that apply only to the current connection (RFC 9110 7.6.1).
///
/// Fields named by every `Connection` header are removed first, regardless of
/// case or how many `Connection` headers the message carries.
pub fn remove_hop_by_hop_headers(headers: &mut HeaderMap) {
    for name in connection_options(headers) {
        headers.remove(name);
    }
    for name in [
        CONNECTION,
        PROXY_AUTHENTICATE,
        PROXY_AUTHORIZATION,
        TE,
        TRAILER,
        TRANSFER_ENCODING,
        UPGRADE,
    ] {
        headers.remove(name);
    }
    for name in FIXED_HOP_BY_HOP {
        headers.remove(name);
    }
}

/// Selects captured header names that remain after hop-by-hop removal.
///
/// Only fields with names and values accepted by `http` take part in the
/// selection. Callers must use the original capture to retain field order,
/// duplicates, and values.
pub fn captured_end_to_end_header_names<'a>(
    fields: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<HeaderName> {
    let mut headers = HeaderMap::new();
    for (name, value) in fields {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            headers.append(name, value);
        }
    }
    remove_hop_by_hop_headers(&mut headers);
    headers.keys().cloned().collect()
}

/// Returns whether the headers request a WebSocket protocol upgrade.
pub fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    let connection_requests_upgrade = connection_options(headers).contains(&UPGRADE);
    let websocket_protocol = headers.get_all(UPGRADE).iter().any(|value| {
        value
            .as_bytes()
            .split(|byte| *byte == b',')
            .any(|protocol| protocol.trim_ascii().eq_ignore_ascii_case(b"websocket"))
    });
    connection_requests_upgrade && websocket_protocol
}

/// Removes hop-by-hop headers while retaining a normalized WebSocket upgrade.
pub fn remove_hop_by_hop_headers_keeping_websocket_upgrade(headers: &mut HeaderMap) {
    let websocket_upgrade = is_websocket_upgrade(headers);
    remove_hop_by_hop_headers(headers);
    if websocket_upgrade {
        headers.insert(UPGRADE, HeaderValue::from_static("websocket"));
        headers.insert(CONNECTION, HeaderValue::from_static("upgrade"));
    }
}

fn connection_options(headers: &HeaderMap) -> Vec<HeaderName> {
    headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .filter_map(|token| HeaderName::from_bytes(token.as_bytes()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;

    use super::*;

    #[test]
    fn detects_websocket_upgrade_case_insensitively() {
        let map = headers(&[("connection", "Upgrade"), ("upgrade", "WebSocket")]);
        assert!(is_websocket_upgrade(&map));
        assert!(!is_websocket_upgrade(&headers(&[
            ("connection", "upgrade"),
            ("upgrade", "h2c"),
        ])));
        assert!(!is_websocket_upgrade(&headers(&[("upgrade", "websocket")])));
    }

    #[test]
    fn keeps_only_websocket_upgrade_and_end_to_end_headers() {
        let mut map = headers(&[
            ("connection", "keep-alive, Upgrade"),
            ("upgrade", "h2c, WebSocket"),
            ("keep-alive", "timeout=5"),
            ("sec-websocket-key", "abc"),
        ]);
        remove_hop_by_hop_headers_keeping_websocket_upgrade(&mut map);
        assert_eq!(
            map.get(CONNECTION),
            Some(&HeaderValue::from_static("upgrade"))
        );
        assert_eq!(
            map.get(UPGRADE),
            Some(&HeaderValue::from_static("websocket"))
        );
        assert!(!map.contains_key("keep-alive"));
        assert_eq!(
            map.get("sec-websocket-key"),
            Some(&HeaderValue::from_static("abc"))
        );
    }

    #[test]
    fn non_websocket_headers_follow_existing_removal() {
        let mut expected = headers(&[
            ("connection", "upgrade, x-extra"),
            ("upgrade", "h2c"),
            ("x-extra", "value"),
            ("x-kept", "value"),
        ]);
        let mut actual = expected.clone();
        remove_hop_by_hop_headers(&mut expected);
        remove_hop_by_hop_headers_keeping_websocket_upgrade(&mut actual);
        assert_eq!(actual, expected);
    }

    #[test]
    fn captured_names_follow_repeated_connection_options() {
        let names = captured_end_to_end_header_names([
            ("Connection", "X-First"),
            ("connection", " x-SECOND ,"),
            ("x-first", "one"),
            ("X-SECOND", "two"),
            ("x-kept", "one"),
            ("x-kept", "two"),
        ]);
        assert_eq!(names, [HeaderName::from_static("x-kept")]);
    }

    fn headers(fields: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in fields {
            map.append(*name, HeaderValue::from_static(value));
        }
        map
    }

    #[test]
    fn removes_fields_listed_in_connection() {
        let mut map = headers(&[
            ("connection", "close, X-Internal"),
            ("x-internal", "secret"),
            ("x-kept", "yes"),
        ]);
        remove_hop_by_hop_headers(&mut map);
        assert!(!map.contains_key("x-internal"));
        assert!(!map.contains_key(CONNECTION));
        assert_eq!(map.get("x-kept"), Some(&HeaderValue::from_static("yes")));
    }

    #[test]
    fn handles_repeated_connection_headers_and_case() {
        let mut map = headers(&[
            ("connection", "X-First"),
            ("connection", " x-SECOND ,,"),
            ("x-first", "1"),
            ("x-second", "2"),
            ("x-second", "3"),
        ]);
        remove_hop_by_hop_headers(&mut map);
        assert!(map.is_empty());
    }

    #[test]
    fn removes_proxy_authenticate_and_fixed_fields() {
        let mut map = headers(&[
            ("proxy-authenticate", "Basic"),
            ("proxy-authorization", "Basic abc"),
            ("keep-alive", "timeout=5"),
            ("transfer-encoding", "chunked"),
            ("content-type", "text/plain"),
        ]);
        remove_hop_by_hop_headers(&mut map);
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("content-type"));
    }
}
