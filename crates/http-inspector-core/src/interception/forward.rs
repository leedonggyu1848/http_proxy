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

#[derive(Clone)]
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
    path: Uri,
    absolute: Option<Uri>,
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

enum SendOutcome {
    Response(Response<Incoming>),
    Stale(hyper::Error),
    Failed(Response<ProxyBody>),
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

fn prepare_upstream_head(
    request: &mut Request<ProxyBody>,
    path: &Uri,
    absolute: Option<&Uri>,
    protocol: HttpProtocol,
) {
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
            *request.uri_mut() = path.clone();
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

    let request_version = request.version();
    let retry_head = (!websocket && conn.is_reused() && is_idempotent_method(request.method()))
        .then(|| RequestHead::from_request(&request));
    let can_retry = retry_head.is_some();
    prepare_upstream_head(
        &mut request,
        &target.path,
        target.absolute.as_ref(),
        conn.protocol(),
    );

    let request_body_writer = BodyPreviewWriter::new(BODY_PREVIEW_BYTES);
    let request_body_preview = request_body_writer.preview();
    capture
        .writer
        .attach_request_body(request_body_preview.clone());

    let (parts, body) = request.into_parts();
    let request_method = parts.method.clone();
    let observed_body = ObservedBody::new(
        body,
        request_body_writer,
        capture.body_sinks(BodySide::Request),
    );
    let (first_request, retry_state) = if let Some(head) = retry_head {
        let (attempt_body, retry_handle) = replayable_body(observed_body, MAX_RETRY_BODY_BYTES);
        (
            Request::from_parts(parts, attempt_body.boxed()),
            Some((head, retry_handle)),
        )
    } else {
        (Request::from_parts(parts, observed_body.boxed()), None)
    };

    let context = ForwardContext {
        key,
        path: target.path,
        absolute: target.absolute,
        bypass_cache,
        request_method,
        request_version,
        engine,
        capture,
        request_body_preview,
    };

    match send_once(&mut conn, first_request, can_retry, &context).await {
        SendOutcome::Response(response)
            if websocket && response.status() == StatusCode::SWITCHING_PROTOCOLS =>
        {
            if let Some(client_upgrade) = client_upgrade {
                finalize_upgrade(response, conn, client_upgrade, permit, &context)
            } else {
                finalize_response(response, conn, context)
            }
        }
        SendOutcome::Response(response) => finalize_response(response, conn, context),
        SendOutcome::Failed(response) => {
            conn.close();
            response
        }
        SendOutcome::Stale(error) => {
            engine
                .upstream_pool
                .invalidate_shared(&context.key, conn.id());
            conn.close();
            retry_on_fresh_connection(retry_state, error, context, dial).await
        }
    }
}

async fn retry_on_fresh_connection<F, Fut>(
    retry_state: Option<(RequestHead, RetryBodyHandle<ObservedBody<ProxyBody>>)>,
    original_error: hyper::Error,
    context: ForwardContext<'_>,
    mut dial: F,
) -> Response<ProxyBody>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(PooledConnection, Duration), UpstreamFailure>>,
{
    let Some((head, handle)) = retry_state else {
        return failed_response(
            context.capture,
            FailureStage::Response,
            StatusCode::BAD_GATEWAY,
            &original_error.to_string(),
        );
    };
    let Some(retry_body) = handle.take_retry_body() else {
        return failed_response(
            context.capture,
            FailureStage::Response,
            StatusCode::BAD_GATEWAY,
            &original_error.to_string(),
        );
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
    let mut retry_request = head.into_request(retry_body.boxed());
    prepare_upstream_head(
        &mut retry_request,
        &context.path,
        context.absolute.as_ref(),
        fresh.protocol(),
    );
    match send_once(&mut fresh, retry_request, false, &context).await {
        SendOutcome::Response(response) => finalize_response(response, fresh, context),
        SendOutcome::Failed(response) => {
            fresh.close();
            response
        }
        SendOutcome::Stale(error) => {
            fresh.close();
            failed_response(
                context.capture,
                FailureStage::Response,
                StatusCode::BAD_GATEWAY,
                &error.to_string(),
            )
        }
    }
}

async fn send_once(
    conn: &mut PooledConnection,
    mut request: Request<ProxyBody>,
    allow_stale_retry: bool,
    context: &ForwardContext<'_>,
) -> SendOutcome {
    let engine = context.engine;
    let capture = context.capture;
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
    let Ok(response) = timeout(
        engine.response_timeout,
        conn.sender_mut().send_request(request),
    )
    .await
    else {
        if capture.is_stopped() {
            return std::future::pending().await;
        }
        return SendOutcome::Failed(failed_response(
            capture,
            FailureStage::ResponseTimeout,
            StatusCode::GATEWAY_TIMEOUT,
            &format!(
                "no response headers within {} ms",
                engine.response_timeout.as_millis()
            ),
        ));
    };
    match response {
        Ok(response) => SendOutcome::Response(response),
        Err(_) if capture.is_stopped() => {
            // `drop(runtime)` cancels the spawned upstream connection driver
            // independently of this task; wait to be cancelled so
            // `CaptureContext::drop` records `Outcome::Incomplete` without
            // sending a synthetic error response to the client.
            std::future::pending().await
        }
        Err(error) if allow_stale_retry && is_stale_connection_error(&error) => {
            SendOutcome::Stale(error)
        }
        Err(error) => SendOutcome::Failed(failed_response(
            capture,
            FailureStage::Response,
            StatusCode::BAD_GATEWAY,
            &error.to_string(),
        )),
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
    if let Some(log) = context.capture.log.as_ref() {
        log.response_head(context.capture.id(), response.headers());
    }
    context
        .capture
        .record_response_credentials(response.headers());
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
