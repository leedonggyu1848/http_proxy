//! Sample exchanges for UI tests, built without a proxy or any socket.
//!
//! The fixtures use a fixed loopback origin, so tests can rely on the host
//! and port without binding anything. Each one reproduces the method, target,
//! headers, and bodies of the traffic the UI tests used to capture through a
//! real proxy.

use http::header::{CACHE_CONTROL, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HOST};
use http::{HeaderName, HeaderValue, Method, StatusCode};
pub use http_inspector_settings::port::launch_port;

use crate::exchange::{
    BodyLifecycle, Exchange, ExchangeBuilder, FailureStage, FixtureError, ResponseFixture,
};

/// Host of every fixture target.
pub const FIXTURE_HOST: &str = "127.0.0.1";
/// Port of every fixture target; nothing listens on it.
pub const FIXTURE_PORT: u16 = 18080;

fn authority() -> String {
    format!("{FIXTURE_HOST}:{FIXTURE_PORT}")
}

const fn value(text: &'static str) -> HeaderValue {
    HeaderValue::from_static(text)
}

fn request(method: Method, path: &str, long_header: bool) -> Result<ExchangeBuilder, FixtureError> {
    let authority = authority();
    let mut builder = ExchangeBuilder::http(method, format!("http://{authority}{path}"))?;
    builder = builder.header(HOST, value("127.0.0.1:18080"));
    if long_header {
        builder = builder.header(
            HeaderName::from_static("x-custom-very-long-request-header-name"),
            value("long-request-header-value-0123456789abcdef"),
        );
    }
    Ok(builder.header(CONNECTION, value("close")))
}

/// Three exchanges for layout tests.
///
/// An `OPTIONS` answered `204`, a `POST` answered `201` with JSON, and a
/// `GET` answered `200` with long headers, a long query, and a JSON body.
/// Every request carries a long header name.
///
/// # Errors
///
/// Returns [`FixtureError`] if the builder refuses a fixture, which a fixed
/// sample never triggers.
pub fn sample_exchanges() -> Result<Vec<Exchange>, FixtureError> {
    let options = request(Method::OPTIONS, "/api/v2/users", true)?.respond(
        ResponseFixture::new(StatusCode::NO_CONTENT)
            .header(CONTENT_LENGTH, value("0"))
            .header(CONNECTION, value("close")),
    )?;
    let post = request(Method::POST, "/api/v2/orders", true)?.respond(
        ResponseFixture::new(StatusCode::CREATED)
            .header(CONTENT_TYPE, value("application/json"))
            .header(CONTENT_LENGTH, value("18"))
            .header(CONNECTION, value("close"))
            .body("{\"created\":true}\r\n", BodyLifecycle::Complete),
    )?;
    let get = request(
        Method::GET,
        "/api/v2/users?page=7&filter=active&sort=created_at_desc&token=abcdef0123456789",
        true,
    )?
    .respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, value("application/json; charset=utf-8"))
            .header(
                HeaderName::from_static("x-request-id"),
                value("req-20261123-abcdef0123456789-extra-long-value"),
            )
            .header(
                HeaderName::from_static("x-custom-very-long-response-header-name"),
                value("value-spanning-more-than-narrow-detail-pane"),
            )
            .header(CACHE_CONTROL, value("no-store, max-age=0"))
            .header(CONTENT_LENGTH, value("59"))
            .header(CONNECTION, value("close"))
            .body(
                "{\"users\":[{\"id\":1,\"name\":\"Alice\"},{\"id\":2,\"name\":\"Bob\"}]}\r\n",
                BodyLifecycle::Complete,
            ),
    )?;
    Ok(vec![options, post, get])
}

/// A `GET` health check followed by a `POST` with JSON request and response
/// bodies, for tests that copy body text from the detail pane.
///
/// # Errors
///
/// Returns [`FixtureError`] if the builder refuses a fixture, which a fixed
/// sample never triggers.
pub fn json_body_exchanges() -> Result<Vec<Exchange>, FixtureError> {
    let json = value("application/json");
    let health = request(Method::GET, "/api/v2/health", false)?
        .header(CONTENT_TYPE, json.clone())
        .header(CONTENT_LENGTH, value("0"))
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, json.clone())
                .header(CONTENT_LENGTH, value("15"))
                .header(CONNECTION, value("close"))
                .body("{\"status\":\"ok\"}", BodyLifecycle::Complete),
        )?;
    let message = "{\"sender\":\"alice\",\"text\":\"hello  world\"}";
    let post = request(Method::POST, "/api/v2/messages", false)?
        .header(CONTENT_TYPE, json.clone())
        .header(CONTENT_LENGTH, HeaderValue::from(message.len()))
        .request_body(message, BodyLifecycle::Complete)
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, json)
                .header(CONTENT_LENGTH, value("39"))
                .header(CONNECTION, value("close"))
                .body(
                    "{\"accepted\":true,\"reply\":\"saved  item\"}",
                    BodyLifecycle::Complete,
                ),
        )?;
    Ok(vec![health, post])
}

/// One `GET` per entry of `paths`, each answered `200` with a two-byte body.
///
/// # Errors
///
/// Returns [`FixtureError`] if a path does not form a valid request target.
pub fn get_exchanges(paths: &[&str]) -> Result<Vec<Exchange>, FixtureError> {
    paths
        .iter()
        .map(|path| {
            request(Method::GET, path, false)?.respond(
                ResponseFixture::new(StatusCode::OK)
                    .header(CONTENT_LENGTH, value("2"))
                    .header(CONNECTION, value("close"))
                    .body("ok", BodyLifecycle::Complete),
            )
        })
        .collect()
}

/// Exchanges for the Map endpoint list and document, including a failed response.
///
/// # Errors
/// Returns [`FixtureError`] if a fixed fixture cannot be built.
pub fn endpoint_doc_exchanges() -> Result<Vec<Exchange>, FixtureError> {
    let json = value("application/json");
    let orders = "{\"items\":[{\"gift\":true,\"note\":null}],\"next\":\"c\"}";
    let first = request(Method::GET, "/api/v1/orders?page=1", false)?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, json.clone())
            .body(orders, BodyLifecycle::Complete),
    )?;
    let second = request(Method::GET, "/api/v1/orders?page=1", false)?
        .header(HeaderName::from_static("x-trace"), value("SECRET_TRACE"))
        .header(
            HeaderName::from_static("authorization"),
            value("Bearer SECRET_TOKEN"),
        )
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, json.clone())
                .body(
                    "{\"items\":[{\"gift\":false}],\"next\":\"d\"}",
                    BodyLifecycle::Complete,
                ),
        )?;
    let error = request(Method::GET, "/api/v1/orders", false)?.respond(
        ResponseFixture::new(StatusCode::BAD_GATEWAY)
            .header(CONTENT_TYPE, json.clone())
            .body("{\"error\":\"bad gateway\"}", BodyLifecycle::Complete),
    )?;
    let post = request(Method::POST, "/api/v1/cart/items", false)?
        .header(CONTENT_TYPE, json.clone())
        .request_body("{\"sku\":\"SECRET_SKU\"}", BodyLifecycle::Complete)
        .respond(
            ResponseFixture::new(StatusCode::CREATED)
                .header(CONTENT_TYPE, json)
                .body("{\"ok\":true}", BodyLifecycle::Complete),
        )?;
    let delete = request(Method::DELETE, "/api/v1/cart/items/42", false)?
        .respond(ResponseFixture::new(StatusCode::NO_CONTENT))?;
    Ok(vec![first, second, error, post, delete])
}

/// `count` keep-alive `GET`s to `/api/v1/users/{i}/orders?page={i % 10}`,
/// each answered `200` with the JSON body `{"ok":true}`.
///
/// # Errors
///
/// Returns [`FixtureError`] if the builder refuses a fixture, which a fixed
/// sample never triggers.
pub fn bulk_exchanges(count: usize) -> Result<Vec<Exchange>, FixtureError> {
    (0..count)
        .map(|index| {
            request(
                Method::GET,
                &format!("/api/v1/users/{index}/orders?page={}", index % 10),
                false,
            )?
            .respond(
                ResponseFixture::new(StatusCode::OK)
                    .header(CONTENT_TYPE, value("application/json"))
                    .header(CONTENT_LENGTH, value("11"))
                    .header(CONNECTION, value("keep-alive"))
                    .body("{\"ok\":true}", BodyLifecycle::Complete),
            )
        })
        .collect()
}

/// One request the proxy rejected at the request stage, as when the client
/// asks for an `ftp://` target.
///
/// # Errors
///
/// Returns [`FixtureError`] if the builder refuses the fixture, which the
/// fixed sample never triggers.
pub fn rejected_exchange() -> Result<Exchange, FixtureError> {
    ExchangeBuilder::http(Method::GET, "ftp://example.invalid/")?
        .header(HOST, value("example.invalid"))
        .header(CONNECTION, value("close"))
        .fail(FailureStage::Request, "unsupported scheme")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_exchanges_keep_the_methods_and_statuses_layout_tests_rely_on()
    -> Result<(), FixtureError> {
        let exchanges = sample_exchanges()?;
        let methods: Vec<_> = exchanges
            .iter()
            .map(|exchange| exchange.request().method().to_owned())
            .collect();
        assert_eq!(methods, [Method::OPTIONS, Method::POST, Method::GET]);
        assert!(exchanges.iter().all(|exchange| !exchange.is_live()));
        Ok(())
    }

    #[test]
    fn bulk_and_path_fixtures_follow_the_requested_shape() -> Result<(), FixtureError> {
        assert_eq!(bulk_exchanges(25)?.len(), 25);
        let got = get_exchanges(&["/a", "/b?x=1"])?;
        assert!(
            got.get(1)
                .is_some_and(|e| e.request().target().ends_with("/b?x=1"))
        );
        assert!(
            rejected_exchange()?
                .request()
                .target()
                .starts_with("ftp://")
        );
        assert_eq!(json_body_exchanges()?.len(), 2);
        Ok(())
    }
}
