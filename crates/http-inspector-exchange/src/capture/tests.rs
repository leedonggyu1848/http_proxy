use super::*;

#[test]
fn previews_redact_sensitive_headers_and_replace_invalid_bytes()
-> Result<(), http::header::InvalidHeaderValue> {
    let mut headers = HeaderMap::new();
    for name in [
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
    ] {
        headers.insert(
            http::HeaderName::from_static(name),
            http::HeaderValue::from_static("secret"),
        );
    }
    headers.insert("x-bytes", http::HeaderValue::from_bytes(b"\xff")?);
    let preview = capture_headers(&headers);
    for name in [
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
    ] {
        assert_eq!(preview.get(name).next(), Some("[REDACTED]"));
    }
    assert_eq!(preview.get("x-bytes").next(), Some("\u{fffd}"));
    Ok(())
}

#[test]
fn recognizes_previewable_image_media_types() {
    let previewable = |value| {
        MediaType::parse(value).is_some_and(|media| is_previewable_image_media_type(&media))
    };
    for value in [
        "image/png",
        "IMAGE/PNG",
        " image/png ; charset=binary",
        "image/jpeg",
        " IMAGE/JPEG ; q=1",
        "image/gif",
        "image/webp",
        "image/svg+xml",
        "image/bmp",
        "image/x-icon",
        "image/vnd.microsoft.icon",
    ] {
        assert!(previewable(value), "{value}");
    }
    for value in ["image/pngx", "image/avif", "text/plain; type=image/png", ""] {
        assert!(!previewable(value), "{value}");
    }
}

#[test]
fn retains_image_bodies_that_can_be_drawn() {
    let headers = |pairs: &[(&'static str, &str)]| {
        let mut map = HeaderMap::new();
        for &(name, value) in pairs {
            if let Ok(value) = http::HeaderValue::from_str(value) {
                map.insert(name, value);
            }
        }
        map
    };
    let retained = |map: &HeaderMap| {
        let preview = response_body_preview(map);
        preview.observe(&vec![0; BODY_PREVIEW_BYTES + 1]);
        preview
            .preview()
            .snapshot()
            .map(|snapshot| snapshot.bytes().len())
    };
    let too_large = (IMAGE_PREVIEW_BYTES + 1).to_string();
    assert_eq!(
        retained(&headers(&[("content-type", "image/png")])),
        Some(BODY_PREVIEW_BYTES + 1)
    );
    assert_eq!(
        retained(&headers(&[
            ("content-type", "image/png"),
            ("content-length", &too_large)
        ])),
        Some(BODY_PREVIEW_BYTES)
    );
    for media_type in ["image/jpeg", "IMAGE/JPEG; charset=binary"] {
        assert_eq!(
            retained(&headers(&[("content-type", media_type)])),
            Some(BODY_PREVIEW_BYTES + 1)
        );
        assert_eq!(
            retained(&headers(&[
                ("content-type", media_type),
                ("content-length", &too_large)
            ])),
            Some(BODY_PREVIEW_BYTES)
        );
    }
    assert_eq!(
        retained(&headers(&[("content-type", "text/plain")])),
        Some(BODY_PREVIEW_BYTES)
    );
}

#[test]
fn captures_auth_scheme_names_without_retaining_credentials() {
    let mut headers = HeaderMap::new();
    headers.append(
        http::header::AUTHORIZATION,
        http::HeaderValue::from_static("Bearer eyJhbGciOiJIUzI1NiJ9.SECRET_JWT"),
    );
    headers.append(
        http::header::COOKIE,
        http::HeaderValue::from_static("session=SECRET_COOKIE_VAL"),
    );
    headers.append("x-api-key", http::HeaderValue::from_static("sk_live_9999"));

    let schemes = capture_auth_schemes(&headers);
    assert_eq!(
        schemes,
        vec![AuthScheme::Bearer, AuthScheme::ApiKey, AuthScheme::Cookie]
    );
    let debug = format!("{schemes:?}");
    assert!(!debug.contains("SECRET_JWT"));
    assert!(!debug.contains("SECRET_COOKIE_VAL"));
    assert!(!debug.contains("sk_live_9999"));

    // Single-word raw token without whitespace maps to AuthorizationOther.
    let mut raw_token = HeaderMap::new();
    raw_token.append(
        http::header::AUTHORIZATION,
        http::HeaderValue::from_static("RAW_SECRET_NO_SPACE"),
    );
    assert_eq!(
        capture_auth_schemes(&raw_token),
        vec![AuthScheme::AuthorizationOther]
    );

    let mut basic = HeaderMap::new();
    basic.append(
        http::header::AUTHORIZATION,
        http::HeaderValue::from_static("basic dXNlcjpwYXNz"),
    );
    assert_eq!(capture_auth_schemes(&basic), vec![AuthScheme::Basic]);
}
