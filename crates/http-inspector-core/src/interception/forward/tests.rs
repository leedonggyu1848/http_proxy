use super::*;
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};

fn empty_body() -> ProxyBody {
    Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed()
}

#[test]
fn http2_authority_prefers_client_host_and_preserves_trailers()
-> Result<(), Box<dyn std::error::Error>> {
    let path = Uri::from_static("/path");
    let absolute = Uri::from_static("https://localhost:8443/path");
    let mut request = Request::builder()
        .uri("/path")
        .header(HOST, "LOCALHOST:8443")
        .header(TE, "trailers")
        .header(http::header::CONNECTION, "te")
        .body(empty_body())?;
    let original = RequestHead::from_request(&request);
    prepare_upstream_head(&mut request, &path, Some(&absolute), HttpProtocol::Http2);
    assert_eq!(
        request.uri().authority().map(Authority::as_str),
        Some("LOCALHOST:8443")
    );
    assert_eq!(
        request.headers().get(TE),
        Some(&http::HeaderValue::from_static("trailers"))
    );
    assert!(!request.headers().contains_key(HOST));
    assert_eq!(request.version(), Version::HTTP_2);

    let mut retry = original.into_request(empty_body());
    prepare_upstream_head(&mut retry, &path, Some(&absolute), HttpProtocol::Http2);
    assert_eq!(
        retry.headers().get(TE),
        Some(&http::HeaderValue::from_static("trailers"))
    );
    Ok(())
}

#[test]
fn http2_authority_uses_connect_target_without_host() -> Result<(), Box<dyn std::error::Error>> {
    let path = Uri::from_static("/path");
    let absolute = Uri::from_static("https://localhost:8443/path");
    let mut request = Request::builder().uri("/path").body(empty_body())?;
    prepare_upstream_head(&mut request, &path, Some(&absolute), HttpProtocol::Http2);
    assert_eq!(
        request.uri().authority().map(Authority::as_str),
        Some("localhost:8443")
    );
    Ok(())
}

#[test]
fn keeps_http1_upstream_response_version_unchanged() {
    assert_eq!(
        downstream_version_override(HttpProtocol::Http1, Version::HTTP_11),
        None
    );
    assert_eq!(
        downstream_version_override(HttpProtocol::Http1, Version::HTTP_10),
        None
    );
    assert_eq!(
        downstream_version_override(HttpProtocol::Http2, Version::HTTP_2),
        None
    );
    assert_eq!(
        downstream_version_override(HttpProtocol::Http2, Version::HTTP_11),
        Some(Version::HTTP_11)
    );
}
