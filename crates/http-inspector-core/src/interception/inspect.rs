use super::capture::{ERROR_BYTES, bounded_text};
use super::capture_context::{CaptureContext, TunnelCapture};
use super::forward::{UpstreamTarget, forward_pooled, handshake_http1, handshake_http2};
use super::handle::{ConnectionPermit, Engine, HEADER_READ_TIMEOUT, server_builder};
use super::pool::{PoolKey, PooledConnection};
use super::upstream::{UpstreamFailure, connect_deadline, connect_within, resolve_within};
use super::{ProxyBody, empty_response, failed_response, tunnel};
use h2_idle::StreamTracker;
use http::header::{HOST, UPGRADE};
use http::uri::Authority;
use http::{Method, Request, Response, StatusCode, Uri, Version};
use http_body_util::BodyExt;
use http_inspector_exchange::http_semantics::is_websocket_upgrade;
use http_inspector_exchange::{CaptureSource, FailureStage, Outcome};
use http_inspector_trust::{
    Destination, HttpProtocol, PreparedInspection, TlsInspector, UpstreamTlsError,
    downstream_protocol, upstream_protocol,
};
use hyper::body::Incoming;
use hyper::server::conn::http2 as server_http2;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::time::timeout;

const TLS_TIMEOUT: Duration = Duration::from_secs(10);
const H2_PING_INTERVAL: Duration = Duration::from_secs(20);
const H2_PING_TIMEOUT: Duration = Duration::from_secs(20);

mod h2_idle;

pub(super) async fn connect_tunnel(
    request: &mut Request<Incoming>,
    engine: &Arc<Engine>,
    capture: CaptureContext,
    permit: ConnectionPermit,
) -> Response<ProxyBody> {
    let Some(authority) = request.uri().authority().cloned() else {
        return failed_response(
            &capture,
            FailureStage::Request,
            StatusCode::BAD_REQUEST,
            "CONNECT requires an authority",
        );
    };

    let connect_started = Instant::now();
    let deadline = connect_deadline(engine);
    let addresses = match resolve_within(deadline, &authority, 443, engine).await {
        Ok(addresses) => addresses,
        Err(failure) => return failure.respond(&capture),
    };

    if let Some(inspector) = engine.inspector.clone() {
        return connect_inspected(request, engine, capture, inspector, &authority, permit);
    }

    let upstream = match connect_within(deadline, &addresses, engine).await {
        Ok(stream) => stream,
        Err(failure) => return failure.respond(&capture),
    };
    capture.writer.record_connect(connect_started.elapsed());

    let tunnel = TunnelCapture::start(capture);
    let on_upgrade = hyper::upgrade::on(request);
    tokio::spawn(async move {
        let _permit = permit;
        let client = async { on_upgrade.await.map(TokioIo::new) };
        tunnel::relay(client, upstream, tunnel).await;
    });

    empty_response(StatusCode::OK)
}

fn connect_inspected(
    request: &mut Request<Incoming>,
    engine: &Arc<Engine>,
    capture: CaptureContext,
    inspector: Arc<TlsInspector>,
    authority: &Authority,
    permit: ConnectionPermit,
) -> Response<ProxyBody> {
    let destination = match Destination::from_authority(authority) {
        Ok(destination) => Arc::new(destination),
        Err(error) => {
            return failed_response(
                &capture,
                FailureStage::Request,
                StatusCode::BAD_REQUEST,
                &error.to_string(),
            );
        }
    };
    let prepared = match inspector.prepare(&destination) {
        Ok(prepared) => prepared,
        Err(error) => {
            return failed_response(
                &capture,
                FailureStage::ClientTls,
                StatusCode::BAD_GATEWAY,
                &error.to_string(),
            );
        }
    };

    let on_upgrade = hyper::upgrade::on(request);
    let connection_engine = Arc::clone(engine);
    tokio::spawn(async move {
        run_inspected_connection(
            on_upgrade,
            prepared,
            destination,
            inspector,
            connection_engine,
            ConnectionCapture { capture, permit },
        )
        .await;
    });

    empty_response(StatusCode::OK)
}

struct ConnectionCapture {
    capture: CaptureContext,
    permit: ConnectionPermit,
}

async fn run_inspected_connection(
    on_upgrade: hyper::upgrade::OnUpgrade,
    prepared: PreparedInspection,
    destination: Arc<Destination>,
    inspector: Arc<TlsInspector>,
    engine: Arc<Engine>,
    ConnectionCapture { capture, permit }: ConnectionCapture,
) {
    let upgraded = match timeout(TLS_TIMEOUT, on_upgrade).await {
        Ok(Ok(upgraded)) => upgraded,
        Ok(Err(error)) => {
            if !capture.is_stopped() {
                capture.fail(FailureStage::Upgrade, &error.to_string());
            }
            return;
        }
        Err(_) => {
            if !capture.is_stopped() {
                capture.fail(FailureStage::Upgrade, "CONNECT upgrade timed out");
            }
            return;
        }
    };
    let tls = match timeout(TLS_TIMEOUT, prepared.accept(TokioIo::new(upgraded))).await {
        Ok(Ok(tls)) => tls,
        Ok(Err(error)) => {
            capture.fail(FailureStage::ClientTls, &error.to_string());
            return;
        }
        Err(_) => {
            capture.fail(FailureStage::ClientTls, "client TLS handshake timed out");
            return;
        }
    };

    let protocol = downstream_protocol(&tls);
    capture.settle(Outcome::InspectionEstablished);
    let attribution = capture.writer.exchange().connection().cloned();
    let streams = StreamTracker::new();
    let service_streams = streams.clone();
    let service = service_fn(move |mut request: Request<Incoming>| {
        let guard = service_streams.enter();
        request.extensions_mut().insert(Arc::clone(&permit));
        if let Some(attribution) = attribution.as_ref() {
            request.extensions_mut().insert(attribution.clone());
        }
        let response = proxy_https_request(
            request,
            Arc::clone(&engine),
            Arc::clone(&inspector),
            Arc::clone(&destination),
        );
        async move {
            let Ok(response) = response.await;
            Ok::<_, Infallible>(guard.hold_until_body_ends(response))
        }
    });
    let result = match protocol {
        HttpProtocol::Http1 => {
            server_builder()
                .serve_connection(TokioIo::new(tls), service)
                .with_upgrades()
                .await
        }
        HttpProtocol::Http2 => {
            let mut builder = server_http2::Builder::new(TokioExecutor::new());
            builder.timer(TokioTimer::new());
            builder.keep_alive_interval(Some(H2_PING_INTERVAL));
            builder.keep_alive_timeout(H2_PING_TIMEOUT);
            let connection = builder.serve_connection(TokioIo::new(tls), service);
            tokio::pin!(connection);
            tokio::select! {
                result = connection.as_mut() => result,
                () = streams.idle_for(HEADER_READ_TIMEOUT) => {
                    connection.as_mut().graceful_shutdown();
                    connection.await
                }
            }
        }
    };
    if let Err(error) = result {
        tracing::debug!(%error, "inspected HTTPS connection ended");
    }
}

async fn proxy_https_request(
    request: Request<Incoming>,
    engine: Arc<Engine>,
    inspector: Arc<TlsInspector>,
    destination: Arc<Destination>,
) -> Result<Response<ProxyBody>, Infallible> {
    let path = request
        .uri()
        .path_and_query()
        .map_or("/", http::uri::PathAndQuery::as_str);
    let target = destination.absolute_target(path);
    let capture = Arc::new(CaptureContext::start(
        &request,
        CaptureSource::InspectedHttps,
        &target,
        &engine,
    ));

    let response = match validate_inner_request(&request, &destination) {
        Ok(()) => {
            forward_https(
                request.map(BodyExt::boxed),
                &engine,
                &capture,
                &inspector,
                &destination,
            )
            .await
        }
        Err(message) => failed_response(
            &capture,
            FailureStage::Request,
            StatusCode::BAD_REQUEST,
            &message.to_string(),
        ),
    };
    Ok(response)
}

/// Reason an inspected request cannot be forwarded inside its CONNECT tunnel.
#[derive(Debug, Eq, PartialEq, thiserror::Error)]
enum InnerRequestError {
    #[error("nested CONNECT is not supported")]
    NestedConnect,
    #[error("HTTPS requests inside CONNECT must use origin-form targets")]
    NonOriginTarget,
    #[error("HTTP/2 requests inside CONNECT must use the https scheme")]
    SchemeMismatch,
    #[error("upgrade to `{protocol}` is not supported; only HTTP/1.1 websocket is supported")]
    UnsupportedUpgrade { protocol: String },
    #[error("the inspected request has no valid Host or :authority")]
    InvalidHost,
    #[error("the inspected Host or :authority does not match the CONNECT authority")]
    HostMismatch,
}

fn validate_inner_request<B>(
    request: &Request<B>,
    destination: &Destination,
) -> Result<(), InnerRequestError> {
    if request.method() == Method::CONNECT {
        return Err(InnerRequestError::NestedConnect);
    }
    if request.version() != Version::HTTP_2
        && (request.uri().scheme().is_some() || request.uri().authority().is_some())
    {
        return Err(InnerRequestError::NonOriginTarget);
    }
    if let Some(upgrade) = request.headers().get(UPGRADE)
        && (request.version() == Version::HTTP_2 || !is_websocket_upgrade(request.headers()))
    {
        let mut protocol = bounded_text(&String::from_utf8_lossy(upgrade.as_bytes()), ERROR_BYTES);
        if request.version() == Version::HTTP_2 {
            protocol.push_str(" over HTTP/2");
        }
        return Err(InnerRequestError::UnsupportedUpgrade { protocol });
    }
    let host = request
        .headers()
        .get(HOST)
        .map(|value| {
            value
                .to_str()
                .map_err(|_| InnerRequestError::InvalidHost)?
                .parse::<Authority>()
                .map_err(|_| InnerRequestError::InvalidHost)
        })
        .transpose()?;
    if request.version() == Version::HTTP_2 {
        if request
            .uri()
            .scheme()
            .is_some_and(|scheme| *scheme != http::uri::Scheme::HTTPS)
        {
            return Err(InnerRequestError::SchemeMismatch);
        }
        let authority = request
            .uri()
            .authority()
            .or(host.as_ref())
            .ok_or(InnerRequestError::InvalidHost)?;
        if !destination.matches_authority(authority)
            || host
                .as_ref()
                .is_some_and(|host| !destination.matches_authority(host))
        {
            return Err(InnerRequestError::HostMismatch);
        }
    } else {
        let authority = host.ok_or(InnerRequestError::InvalidHost)?;
        if !destination.matches_authority(&authority) {
            return Err(InnerRequestError::HostMismatch);
        }
    }
    Ok(())
}

pub(super) async fn forward_https(
    request: Request<ProxyBody>,
    engine: &Engine,
    capture: &Arc<CaptureContext>,
    inspector: &TlsInspector,
    destination: &Destination,
) -> Response<ProxyBody> {
    let path = request
        .uri()
        .path_and_query()
        .map_or_else(|| Uri::from_static("/"), |value| value.clone().into());
    let absolute = match destination
        .absolute_target(&path.to_string())
        .parse::<Uri>()
    {
        Ok(uri) => uri,
        Err(error) => {
            return failed_response(
                capture,
                FailureStage::Request,
                StatusCode::BAD_REQUEST,
                &error.to_string(),
            );
        }
    };
    let key = PoolKey::https(destination, inspector.upstream_tls_key().clone());
    let websocket = is_websocket_upgrade(request.headers());
    forward_pooled(
        request,
        UpstreamTarget {
            path,
            absolute: Some(absolute),
        },
        key,
        engine,
        capture,
        || dial_https(destination, inspector, engine, websocket),
    )
    .await
}

async fn dial_https(
    destination: &Destination,
    inspector: &TlsInspector,
    engine: &Engine,
    http1_only: bool,
) -> Result<(PooledConnection, Duration), UpstreamFailure> {
    let connect_started = Instant::now();
    let stream = match timeout(
        engine.connect_timeout,
        TcpStream::connect(destination.socket_target()),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => {
            return Err(UpstreamFailure::new(
                FailureStage::Connect,
                StatusCode::BAD_GATEWAY,
                error.to_string(),
            ));
        }
        Err(_) => return Err(UpstreamFailure::connect_timeout(engine)),
    };
    let handshake = async {
        if http1_only {
            inspector.handshake_http1(destination, stream).await
        } else {
            inspector.handshake(destination, stream).await
        }
    };
    let stream = match timeout(TLS_TIMEOUT, handshake).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(UpstreamTlsError::Handshake(error))) => {
            return Err(UpstreamFailure::new(
                FailureStage::UpstreamTls,
                StatusCode::BAD_GATEWAY,
                error.to_string(),
            ));
        }
        Err(_) => {
            return Err(UpstreamFailure::new(
                FailureStage::UpstreamTls,
                StatusCode::GATEWAY_TIMEOUT,
                "upstream TLS handshake timed out".to_owned(),
            ));
        }
    };
    let connect_duration = connect_started.elapsed();
    let connection = match upstream_protocol(&stream) {
        HttpProtocol::Http1 => handshake_http1(stream).await?,
        HttpProtocol::Http2 => handshake_http2(stream).await?,
    };
    Ok((connection, connect_duration))
}

#[cfg(test)]
mod inner_request_tests;
