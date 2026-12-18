use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use http::HeaderValue;
use http::header::{CACHE_CONTROL, EXPIRES, HOST, IF_MODIFIED_SINCE, IF_NONE_MATCH, PRAGMA, TE};
use http::uri::Authority;
use http::{HeaderMap, Method, Request, Response, StatusCode, Uri, Version};
use http_body_util::BodyExt;
use http_inspector_exchange::http_semantics::{
    is_websocket_upgrade, remove_hop_by_hop_headers,
    remove_hop_by_hop_headers_keeping_websocket_upgrade,
};
use http_inspector_exchange::{
    BodyPreview, BodyPreviewWriter, BodySide, ConnectionId, FailureStage, Outcome,
};
use http_inspector_trust::HttpProtocol;
use hyper::body::Incoming;
use hyper::client::conn::http1 as client_http1;
use hyper::client::conn::http2 as client_http2;
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;

use super::capture::{BODY_PREVIEW_BYTES, ObservedBody, captured_response, response_body_preview};
use super::capture_context::CaptureContext;
use super::handle::ConnectionPermit;
use super::handle::Engine;
use super::pool::{
    MAX_RETRY_BODY_BYTES, PoolKey, PoolReturnBody, PooledConnection, RetryBodyHandle,
    is_idempotent_method, is_stale_connection_error, replayable_body, response_allows_keep_alive,
};
use super::target::upstream_target;
use super::upstream::{UpstreamFailure, connect_upstream};
use super::{ProxyBody, failed_response};

mod upgrade;
use upgrade::finalize_upgrade;

struct RequestHead {
    method: Method,
    uri: Uri,
    version: Version,
    headers: HeaderMap,
}

impl RequestHead {
    fn from_request<B>(request: &Request<B>) -> Self {
        Self {
            method: request.method().clone(),
            uri: request.uri().clone(),
            version: request.version(),
            headers: request.headers().clone(),
        }
    }

    fn into_request(self, body: ProxyBody) -> Request<ProxyBody> {
        let mut request = Request::new(body);
        *request.method_mut() = self.method;
        *request.uri_mut() = self.uri;
        *request.version_mut() = self.version;
        *request.headers_mut() = self.headers;
        request
    }
}

struct ForwardContext<'a> {
    key: PoolKey,
    target: UpstreamTarget,
    bypass_cache: bool,
    request_method: Method,
    request_version: Version,
    engine: &'a Engine,
    capture: &'a Arc<CaptureContext>,
    request_body_preview: BodyPreview,
}

pub(super) struct UpstreamTarget {
    pub(super) path: Uri,
    pub(super) absolute: Option<Uri>,
}

/// Only the first attempt can own a retry, with the original downstream
/// headers and the handle for the same observed body.
struct RetryRequest {
    head: RequestHead,
    body: RetryBodyHandle<ObservedBody<ProxyBody>>,
}

enum SendFailure {
    Timeout,
    Response(hyper::Error),
}

impl SendFailure {
    fn is_stale(&self) -> bool {
        matches!(self, Self::Response(error) if is_stale_connection_error(error))
    }

    fn respond(&self, context: &ForwardContext<'_>) -> Response<ProxyBody> {
        match self {
            Self::Timeout => failed_response(
                context.capture,
                FailureStage::ResponseTimeout,
                StatusCode::GATEWAY_TIMEOUT,
                &format!(
                    "no response headers within {} ms",
                    context.engine.response_timeout.as_millis()
                ),
            ),
            Self::Response(error) => failed_response(
                context.capture,
                FailureStage::Response,
                StatusCode::BAD_GATEWAY,
                &error.to_string(),
            ),
        }
    }
}

pub(super) async fn forward_http(
    request: Request<ProxyBody>,
    engine: &Engine,
    capture: &Arc<CaptureContext>,
) -> Response<ProxyBody> {
    let target_parts = match upstream_target(&request) {
        Ok(parts) => parts,
        Err(message) => {
            return failed_response(
                capture,
                FailureStage::Request,
                StatusCode::BAD_REQUEST,
                &message.to_string(),
            );
        }
    };

    let authority = target_parts.authority;
    let key = PoolKey::plain(&authority, 80);
    forward_pooled(
        request,
        UpstreamTarget {
            path: target_parts.path,
            absolute: None,
        },
        key,
        engine,
        capture,
        || dial_plain(&authority, engine),
    )
    .await
}

async fn dial_plain(
    authority: &http::uri::Authority,
    engine: &Engine,
) -> Result<(PooledConnection, Duration), UpstreamFailure> {
    let connect_started = Instant::now();
    let stream = connect_upstream(authority, 80, engine).await?;
    let connect_duration = connect_started.elapsed();
    let connection = handshake_http1(stream).await?;
    Ok((connection, connect_duration))
}

/// Runs the HTTP/1.1 client handshake over `stream` and spawns its connection
/// driver task, returning a fresh [`PooledConnection`].
pub(super) async fn handshake_http1<IO>(stream: IO) -> Result<PooledConnection, UpstreamFailure>
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, connection) = client_http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| {
            UpstreamFailure::new(
                FailureStage::Connect,
                StatusCode::BAD_GATEWAY,
                error.to_string(),
            )
        })?;
    let driver = tokio::spawn(async move {
        if let Err(error) = connection.with_upgrades().await {
            tracing::debug!(%error, "upstream HTTP connection ended");
        }
    })
    .abort_handle();
    Ok(PooledConnection::fresh(
        ConnectionId::next(),
        sender,
        driver,
    ))
}

pub(super) async fn handshake_http2<IO>(stream: IO) -> Result<PooledConnection, UpstreamFailure>
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, connection) = client_http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
        .await
        .map_err(|error| {
            UpstreamFailure::new(
                FailureStage::Connect,
                StatusCode::BAD_GATEWAY,
                error.to_string(),
            )
        })?;
    let driver = tokio::spawn(async move {
        if let Err(error) = connection.await {
            tracing::debug!(%error, "upstream HTTP/2 connection ended");
        }
    })
    .abort_handle();
    Ok(PooledConnection::fresh_http2(
        ConnectionId::next(),
        sender,
        driver,
    ))
}

impl UpstreamTarget {
    /// Use the negotiated protocol for this attempt, which can change on retry.
    fn prepare_head(&self, request: &mut Request<ProxyBody>, protocol: HttpProtocol) {
        let absolute = self.absolute.as_ref();
        let host_authority = request
            .headers()
            .get(HOST)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<Authority>().ok());
        let trailers = request
            .headers()
            .get(TE)
            .filter(|value| value.as_bytes().eq_ignore_ascii_case(b"trailers"))
            .cloned();
        remove_hop_by_hop_headers_keeping_websocket_upgrade(request.headers_mut());
        match protocol {
            HttpProtocol::Http1 => {
                *request.uri_mut() = self.path.clone();
                if request.version() != Version::HTTP_10 {
                    *request.version_mut() = Version::HTTP_11;
                }
                if !request.headers().contains_key(HOST)
                    && let Some(authority) = absolute.and_then(Uri::authority)
                    && let Ok(value) = authority.as_str().parse()
                {
                    request.headers_mut().insert(HOST, value);
                }
            }
            HttpProtocol::Http2 => {
                if let Some(absolute) = absolute {
                    let mut parts = absolute.clone().into_parts();
                    if let Some(authority) = host_authority {
                        parts.authority = Some(authority);
                    }
                    if let Ok(uri) = Uri::from_parts(parts) {
                        *request.uri_mut() = uri;
                    }
                }
                *request.version_mut() = Version::HTTP_2;
                request.headers_mut().remove(HOST);
                if let Some(trailers) = trailers {
                    request.headers_mut().insert(TE, trailers);
                }
            }
        }
    }
}

/// Gives WebSocket handshakes a fresh connection and pools ordinary requests.
async fn acquire_connection<F, Fut>(
    websocket: bool,
    key: &PoolKey,
    engine: &Engine,
    capture: &CaptureContext,
    dial: &mut F,
) -> Result<PooledConnection, UpstreamFailure>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(PooledConnection, Duration), UpstreamFailure>>,
{
    if !websocket && let Some(reused) = engine.upstream_pool.checkout(key).await {
        return Ok(reused);
    }
    let (fresh, connect_duration) = dial().await?;
    capture.writer.record_connect(connect_duration);
    if !websocket {
        engine.upstream_pool.register_shared(key.clone(), &fresh);
    }
    Ok(fresh)
}

/// Forwards a request and retries an idempotent request once if its reused
/// upstream connection was closed before answering.
pub(super) async fn forward_pooled<F, Fut>(
    mut request: Request<ProxyBody>,
    target: UpstreamTarget,
    key: PoolKey,
    engine: &Engine,
    capture: &Arc<CaptureContext>,
    mut dial: F,
) -> Response<ProxyBody>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(PooledConnection, Duration), UpstreamFailure>>,
{
    let websocket = is_websocket_upgrade(request.headers());
    // One decision covers the initial send, a stale-connection retry and the response.
    let bypass_cache = !websocket
        && matches!(*request.method(), Method::GET | Method::HEAD)
        && engine.cache_disabled.load(Ordering::Relaxed);
    let client_upgrade = websocket.then(|| hyper::upgrade::on(&mut request));
    let permit = request.extensions_mut().remove::<ConnectionPermit>();
    let mut conn = match acquire_connection(websocket, &key, engine, capture, &mut dial).await {
        Ok(conn) => conn,
        Err(failure) => return failure.respond(capture),
    };
    capture.writer.record_upstream_connection(conn.metadata());

    let request_body = BodyPreviewWriter::new(BODY_PREVIEW_BYTES);
    let context = ForwardContext {
        key,
        target,
        bypass_cache,
        request_method: request.method().clone(),
        request_version: request.version(),
        engine,
        capture,
        request_body_preview: request_body.preview(),
    };
    let retry_head = (!websocket && conn.is_reused() && is_idempotent_method(request.method()))
        .then(|| RequestHead::from_request(&request));
    context.target.prepare_head(&mut request, conn.protocol());

    // Attaching the preview starts the send timer, after header preparation
    // and before an empty body can report completion.
    capture
        .writer
        .attach_request_body(context.request_body_preview.clone());
    let (request, retry) = observe_request(request, request_body, capture, retry_head);

    match send_once(&mut conn, request, &context).await {
        Ok(response) => {
            if response.status() == StatusCode::SWITCHING_PROTOCOLS
                && let Some(upgrade) = client_upgrade
            {
                finalize_upgrade(response, conn, upgrade, permit, &context)
            } else {
                finalize_response(response, conn, context)
            }
        }
        Err(error) => {
            let Some(retry) = retry.filter(|_| error.is_stale()) else {
                let response = error.respond(&context);
                conn.close();
                return response;
            };
            engine
                .upstream_pool
                .invalidate_shared(&context.key, conn.id());
            conn.close();
            retry_on_fresh_connection(retry, error, context, dial).await
        }
    }
}

/// Observe each downstream byte once, including any unread tail on retry.
fn observe_request(
    request: Request<ProxyBody>,
    writer: BodyPreviewWriter,
    capture: &CaptureContext,
    retry_head: Option<RequestHead>,
) -> (Request<ProxyBody>, Option<RetryRequest>) {
    let observed =
        request.map(|body| ObservedBody::new(body, writer, capture.body_sinks(BodySide::Request)));
    let Some(head) = retry_head else {
        return (observed.map(BodyExt::boxed), None);
    };
    let (parts, body) = observed.into_parts();
    let (attempt, body) = replayable_body(body, MAX_RETRY_BODY_BYTES);
    (
        Request::from_parts(parts, attempt.boxed()),
        Some(RetryRequest { head, body }),
    )
}

async fn retry_on_fresh_connection<F, Fut>(
    retry: RetryRequest,
    original_error: SendFailure,
    context: ForwardContext<'_>,
    mut dial: F,
) -> Response<ProxyBody>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(PooledConnection, Duration), UpstreamFailure>>,
{
    let Some(retry_body) = retry.body.take_retry_body() else {
        return original_error.respond(&context);
    };

    let connect_started = Instant::now();
    let (mut fresh, connect_duration) = match dial().await {
        Ok(pair) => pair,
        Err(failure) => return failure.respond(context.capture),
    };
    context
        .capture
        .writer
        .record_connect_at(connect_started, connect_duration);
    context
        .capture
        .writer
        .record_upstream_connection(fresh.metadata());
    context
        .engine
        .upstream_pool
        .register_shared(context.key.clone(), &fresh);

    let send_complete = context.capture.writer.restart_send();
    let retry_body = retry_body.with_on_end(send_complete);
    let mut request = retry.head.into_request(retry_body.boxed());
    context.target.prepare_head(&mut request, fresh.protocol());
    match send_once(&mut fresh, request, &context).await {
        Ok(response) => finalize_response(response, fresh, context),
        Err(error) => {
            let response = error.respond(&context);
            fresh.close();
            response
        }
    }
}

async fn send_once(
    conn: &mut PooledConnection,
    mut request: Request<ProxyBody>,
    context: &ForwardContext<'_>,
) -> Result<Response<Incoming>, SendFailure> {
    if context.bypass_cache {
        let headers = request.headers_mut();
        headers.remove(IF_NONE_MATCH);
        headers.remove(IF_MODIFIED_SINCE);
        headers.insert(
            CACHE_CONTROL,
            HeaderValue::from_static("no-cache, no-store"),
        );
        headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    }
    match timeout(
        context.engine.response_timeout,
        conn.sender_mut().send_request(request),
    )
    .await
    {
        Ok(Ok(response)) => Ok(response),
        _ if context.capture.is_stopped() => {
            // Shutdown cancels the upstream driver independently. Let capture
            // drop record an incomplete exchange without a synthetic response.
            std::future::pending().await
        }
        Ok(Err(error)) => Err(SendFailure::Response(error)),
        Err(_) => Err(SendFailure::Timeout),
    }
}

fn finalize_response(
    mut response: Response<Incoming>,
    conn: PooledConnection,
    context: ForwardContext<'_>,
) -> Response<ProxyBody> {
    let keep_alive = response_allows_keep_alive(
        &context.request_method,
        context.request_version,
        response.status(),
        response.version(),
        response.headers(),
    );
    context.capture.record_response_head(response.headers());
    let response_body = response_body_preview(response.headers());
    context.capture.settle(Outcome::Response(captured_response(
        &response,
        response_body.preview(),
    )));
    if let Some(version) = downstream_version_override(conn.protocol(), context.request_version) {
        *response.version_mut() = version;
    }
    remove_hop_by_hop_headers(response.headers_mut());
    if context.bypass_cache {
        let headers = response.headers_mut();
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.remove(EXPIRES);
    }
    let (parts, body) = response.into_parts();
    let observed = ObservedBody::new(
        body,
        response_body,
        context.capture.body_sinks(BodySide::Response),
    );
    let pooled = PoolReturnBody::new(
        observed,
        conn.into_return(
            Arc::clone(&context.engine.upstream_pool),
            context.key,
            keep_alive,
            context.request_body_preview,
        ),
    );
    Response::from_parts(parts, pooled.boxed())
}

fn downstream_version_override(protocol: HttpProtocol, client_version: Version) -> Option<Version> {
    (protocol == HttpProtocol::Http2 && client_version != Version::HTTP_2).then_some(client_version)
}

#[cfg(test)]
mod tests;
