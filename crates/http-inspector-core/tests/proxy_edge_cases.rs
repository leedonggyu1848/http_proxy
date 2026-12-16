//! Forwarding edge cases from the design document's verification strategy.
//!
//! Every case drives the proxy over real loopback TCP connections.

use std::collections::HashSet;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::{Request, Response};
use http_body::{Body, Frame, SizeHint};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::{
    BodyLifecycle, BodyRetention, FailureStage, HeaderPreview, Outcome, TunnelState,
};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;

pub mod common;

use common::{TEST_TIMEOUT, TestError, next_record, read_headers, settled, wait_for_body_end};

const CHUNK_BYTES: usize = 64 * 1024;
const CHUNK_COUNT: usize = 64;
const LARGE_BODY_BYTES: u64 = (CHUNK_BYTES * CHUNK_COUNT) as u64;

type TestBody = BoxBody<Bytes, Infallible>;

// Linux drops SYNs when the accept queue is full; macOS resets the connection.
#[cfg(target_os = "linux")]
async fn fill_accept_queue(address: SocketAddr) -> Result<Vec<TcpStream>, TestError> {
    let mut connections = Vec::new();
    for _ in 0..4096 {
        match timeout(Duration::from_millis(100), TcpStream::connect(address)).await {
            Ok(Ok(stream)) => connections.push(stream),
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => return Ok(connections),
        }
    }
    Err("could not fill the listener accept queue".into())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn https_inspection_uses_the_configured_connect_timeout() -> Result<(), TestError> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.bind("127.0.0.1:0".parse()?)?;
    let upstream = socket.listen(1)?;
    let port = upstream.local_addr()?.port();
    let directory = tempfile::tempdir()?;
    let _queued_connections = fill_accept_queue(upstream.local_addr()?).await?;
    let limit = Duration::from_millis(50);
    let inspection = http_inspector_trust::HttpsInspection::new(directory.path().join("ca"));
    let mut proxy = ProxyHandle::start(
        ProxyConfig::loopback(0)
            .with_connect_timeout(limit)
            .with_https_inspection(inspection),
    )?;
    let mut roots = rustls::RootCertStore::empty();
    let ca_path = proxy.ca_info().ok_or("missing CA")?.certificate_path();
    let certificates = <rustls::pki_types::CertificateDer<'_> as
        rustls::pki_types::pem::PemObject>::pem_file_iter(ca_path)?;
    for certificate in certificates {
        roots.add(certificate?)?;
    }
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config));
    let mut client = TcpStream::connect(proxy.local_addr()).await?;
    client
        .write_all(
            format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    assert!(
        read_headers(&mut client)
            .await?
            .starts_with(b"HTTP/1.1 200")
    );
    let name = rustls::pki_types::ServerName::try_from("127.0.0.1")?;
    let mut client = timeout(TEST_TIMEOUT, connector.connect(name, client)).await??;
    let started = std::time::Instant::now();
    client
        .write_all(
            format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    let response = timeout(Duration::from_secs(1), read_headers(&mut client)).await??;
    assert!(response.starts_with(b"HTTP/1.1 504"));
    assert!(started.elapsed() < Duration::from_secs(1));
    let setup = next_record(&mut proxy).await?;
    assert!(matches!(
        settled(&setup).await?,
        Outcome::InspectionEstablished
    ));
    let exchange = next_record(&mut proxy).await?;
    assert!(matches!(
        settled(&exchange).await?,
        Outcome::Failed {
            stage: FailureStage::ConnectTimeout,
            ..
        }
    ));
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn cache_toggle_bypasses_validation_and_restores_it_live() -> Result<(), TestError> {
    let (address, server) = serve_upstream(|request| async move {
        let headers = request.headers();
        let conditional =
            headers.contains_key("if-none-match") || headers.contains_key("if-modified-since");
        let status = if conditional { 304 } else { 200 };
        let body = if conditional { "" } else { "fresh" };
        Response::builder()
            .status(status)
            .header("cache-control", "public, max-age=3600")
            .header("expires", "Wed, 21 Oct 2037 07:28:00 GMT")
            .header("x-cache-request", headers["cache-control"].clone())
            .header("x-pragma", headers["pragma"].clone())
            .body(Full::new(Bytes::from_static(body.as_bytes())).boxed())
    })
    .await?;
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    for (method, disabled) in [
        ("GET", None),
        ("GET", Some(true)),
        ("HEAD", Some(true)),
        ("GET", Some(false)),
    ] {
        if let Some(value) = disabled {
            proxy.set_cache_disabled(value);
        }
        let request = format!(
            "{method} http://{address}/ HTTP/1.1\r\nHost: {address}\r\nIf-None-Match: \"v1\"\r\nIf-Modified-Since: Wed, 21 Oct 2015 07:28:00 GMT\r\nCache-Control: max-age=600\r\nPragma: example\r\nConnection: close\r\n\r\n"
        );
        let response = exchange_raw(proxy.local_addr(), &request).await?;
        if disabled == Some(true) {
            assert!(response.starts_with("HTTP/1.1 200"));
            assert_eq!(response.ends_with("fresh"), method == "GET");
            assert_eq!(
                field_values(&response, "x-cache-request"),
                ["no-cache, no-store"]
            );
            assert_eq!(field_values(&response, "x-pragma"), ["no-cache"]);
            assert_eq!(field_values(&response, "cache-control"), ["no-store"]);
            assert_eq!(field_values(&response, "expires"), Vec::<&str>::new());
        } else {
            assert!(response.starts_with("HTTP/1.1 304"));
            assert_eq!(field_values(&response, "x-cache-request"), ["max-age=600"]);
            assert_eq!(field_values(&response, "x-pragma"), ["example"]);
            assert_eq!(
                field_values(&response, "cache-control"),
                ["public, max-age=3600"]
            );
        }
        let record = next_record(&mut proxy).await?;
        assert_eq!(
            captured_values(record.request().headers(), "if-none-match"),
            ["\"v1\""]
        );
        let Outcome::Response(origin) = settled(&record).await? else {
            return Err("missing origin response".into());
        };
        assert_eq!(
            captured_values(origin.headers(), "cache-control"),
            ["public, max-age=3600"]
        );
    }
    server.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn cache_bypass_preserves_write_preconditions_and_range_requests() -> Result<(), TestError> {
    let (address, server) = serve_upstream(|request| async move {
        let headers = request.headers();
        let expected = match *request.method() {
            http::Method::PUT => {
                headers["if-none-match"] == "*" && !headers.contains_key("cache-control")
            }
            http::Method::GET => {
                headers["range"] == "bytes=0-1"
                    && headers["if-range"] == "\"v1\""
                    && !headers.contains_key("if-none-match")
            }
            _ => false,
        };
        Response::builder()
            .status(if expected { 200 } else { 400 })
            .body(Full::new(Bytes::new()).boxed())
    })
    .await?;
    let proxy = ProxyHandle::start(ProxyConfig::loopback(0).with_cache_disabled(true))?;
    for method in ["PUT", "GET"] {
        let request = format!(
            "{method} http://{address}/ HTTP/1.1\r\nHost: {address}\r\nIf-None-Match: *\r\nRange: bytes=0-1\r\nIf-Range: \"v1\"\r\nConnection: close\r\n\r\n"
        );
        let response = exchange_raw(proxy.local_addr(), &request).await?;
        assert!(response.starts_with("HTTP/1.1 200"));
        assert_eq!(
            field_values(&response, "cache-control").is_empty(),
            method == "PUT"
        );
    }
    server.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn preserves_the_order_of_repeated_header_fields() -> Result<(), TestError> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let (request_sender, request_receiver) = tokio::sync::oneshot::channel();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await?;
        let request = read_headers(&mut stream).await?;
        let _send_result = request_sender.send(request);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nX-Multi: one\r\nX-Multi: two\r\nX-Multi: three\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        Ok::<_, std::io::Error>(())
    });

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let response = exchange_raw(
        proxy.local_addr(),
        &format!(
            "GET http://{upstream_addr}/ HTTP/1.1\r\nHost: {upstream_addr}\r\nX-Dup: first\r\nX-Other: o\r\nX-Dup: second\r\nConnection: close\r\n\r\n"
        ),
    )
    .await?;
    // `HeaderMap` groups values by name, so only the order among values of
    // one name is guaranteed to survive forwarding.
    assert_eq!(
        field_values(&response, "x-multi"),
        vec!["one", "two", "three"]
    );
    let upstream_request = String::from_utf8(timeout(TEST_TIMEOUT, request_receiver).await??)?;
    assert_eq!(
        field_values(&upstream_request, "x-dup"),
        vec!["first", "second"]
    );

    let record = next_record(&mut proxy).await?;
    assert_eq!(
        captured_values(record.request().headers(), "x-dup"),
        vec!["first", "second"]
    );
    let Outcome::Response(response) = settled(&record).await? else {
        return Err("expected a response record".into());
    };
    assert_eq!(
        captured_values(response.headers(), "x-multi"),
        vec!["one", "two", "three"]
    );

    timeout(TEST_TIMEOUT, upstream_task).await???;
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn streams_large_chunked_bodies_in_both_directions() -> Result<(), TestError> {
    let (upstream_addr, upstream_task) = serve_upstream(|request: Request<Incoming>| async move {
        let received = request
            .into_body()
            .collect()
            .await
            .map_or(0, |body| body.to_bytes().len());
        Response::builder()
            .header("x-received", received.to_string())
            .body(RepeatBody::new(b'r', CHUNK_BYTES, CHUNK_COUNT).boxed())
    })
    .await?;
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;

    let stream = TcpStream::connect(proxy.local_addr()).await?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    let connection_task = tokio::spawn(connection);
    let request = Request::post(format!("http://{upstream_addr}/upload"))
        .header("host", upstream_addr.to_string())
        .body(RepeatBody::new(b'q', CHUNK_BYTES, CHUNK_COUNT))?;
    let response = timeout(TEST_TIMEOUT, sender.send_request(request)).await??;
    assert_eq!(
        response.headers().get("x-received"),
        Some(&http::HeaderValue::from(LARGE_BODY_BYTES))
    );
    let body = timeout(TEST_TIMEOUT, response.into_body().collect())
        .await??
        .to_bytes();
    assert_eq!(body.len() as u64, LARGE_BODY_BYTES);
    assert!(body.iter().all(|byte| *byte == b'r'));

    let record = next_record(&mut proxy).await?;
    let request_body = wait_for_body_end(
        record
            .request()
            .body()
            .ok_or("request body preview missing")?,
    )
    .await?;
    assert_eq!(request_body.observed_bytes(), LARGE_BODY_BYTES);
    assert_eq!(request_body.lifecycle(), BodyLifecycle::Complete);
    assert_eq!(request_body.retention(), BodyRetention::Truncated);
    let Outcome::Response(response) = settled(&record).await? else {
        return Err("expected a response record".into());
    };
    let response_body = wait_for_body_end(response.body()).await?;
    assert_eq!(response_body.observed_bytes(), LARGE_BODY_BYTES);
    assert_eq!(response_body.lifecycle(), BodyLifecycle::Complete);

    drop(sender);
    timeout(TEST_TIMEOUT, connection_task).await???;
    upstream_task.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn forwards_many_concurrent_requests_independently() -> Result<(), TestError> {
    const CLIENTS: usize = 32;
    let (upstream_addr, upstream_task) = serve_upstream(|request: Request<Incoming>| async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let path = request.uri().path().to_owned();
        Response::builder().body(Full::new(Bytes::from(path)).boxed())
    })
    .await?;
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let proxy_addr = proxy.local_addr();

    let mut clients = Vec::with_capacity(CLIENTS);
    for index in 0..CLIENTS {
        clients.push(tokio::spawn(async move {
            let request = format!(
                "GET http://{upstream_addr}/client-{index} HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
            );
            let response = exchange_raw(proxy_addr, &request).await?;
            Ok::<_, TestError>((index, response))
        }));
    }
    for client in clients {
        let (index, response) = timeout(TEST_TIMEOUT, client).await???;
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.ends_with(&format!("/client-{index}")));
    }

    let mut ids = HashSet::new();
    let mut targets = HashSet::new();
    for _ in 0..CLIENTS {
        let record = next_record(&mut proxy).await?;
        assert!(matches!(
            settled(&record).await?,
            Outcome::Response(response) if response.status() == 200
        ));
        ids.insert(record.id());
        targets.insert(record.request().target().to_owned());
    }
    assert_eq!(ids.len(), CLIENTS);
    assert_eq!(targets.len(), CLIENTS);

    upstream_task.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn records_the_stage_at_which_a_request_failed() -> Result<(), TestError> {
    let refused_addr = unused_addr().await?;
    let malformed = TcpListener::bind("127.0.0.1:0").await?;
    let malformed_addr = malformed.local_addr()?;
    let malformed_task = tokio::spawn(async move {
        let (mut stream, _) = malformed.accept().await?;
        let _request = read_headers(&mut stream).await?;
        stream.write_all(b"this is not HTTP\r\n\r\n").await?;
        Ok::<_, std::io::Error>(())
    });

    let cases = [
        (
            "GET /no-host HTTP/1.0\r\n\r\n".to_owned(),
            "HTTP/1.0 400 Bad Request",
            FailureStage::Request,
        ),
        (
            "GET https://example.invalid/ HTTP/1.1\r\nHost: example.invalid\r\nConnection: close\r\n\r\n".to_owned(),
            "HTTP/1.1 400 Bad Request",
            FailureStage::Request,
        ),
        (
            format!("GET http://{refused_addr}/ HTTP/1.1\r\nHost: {refused_addr}\r\nConnection: close\r\n\r\n"),
            "HTTP/1.1 502 Bad Gateway",
            FailureStage::Connect,
        ),
        (
            format!("GET http://{malformed_addr}/ HTTP/1.1\r\nHost: {malformed_addr}\r\nConnection: close\r\n\r\n"),
            "HTTP/1.1 502 Bad Gateway",
            FailureStage::Response,
        ),
    ];

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    for (request, expected_status, expected_stage) in cases {
        let response = exchange_raw(proxy.local_addr(), &request).await?;
        assert!(
            response.starts_with(expected_status),
            "{request:?} -> {response:?}"
        );
        let record = next_record(&mut proxy).await?;
        let Outcome::Failed { stage, message } = settled(&record).await? else {
            return Err(format!("{request:?} was not recorded as a failure").into());
        };
        assert_eq!(*stage, expected_stage, "{request:?}");
        assert_ne!(message, "");
    }

    timeout(TEST_TIMEOUT, malformed_task).await???;
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn forwards_several_requests_on_one_keep_alive_connection() -> Result<(), TestError> {
    let (upstream_addr, upstream_task) = serve_upstream(|request: Request<Incoming>| async move {
        let path = request.uri().path().to_owned();
        Response::builder().body(Full::new(Bytes::from(path)).boxed())
    })
    .await?;
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = TcpStream::connect(proxy.local_addr()).await?;

    for path in ["/first", "/second"] {
        let request =
            format!("GET http://{upstream_addr}{path} HTTP/1.1\r\nHost: {upstream_addr}\r\n\r\n");
        client.write_all(request.as_bytes()).await?;
        let headers = String::from_utf8(timeout(TEST_TIMEOUT, read_headers(&mut client)).await??)?;
        assert!(headers.starts_with("HTTP/1.1 200 OK"), "{headers:?}");
        let length: usize = field_values(&headers, "content-length")
            .first()
            .ok_or("content-length missing")?
            .parse()?;
        let mut body = vec![0_u8; length];
        timeout(TEST_TIMEOUT, client.read_exact(&mut body)).await??;
        assert_eq!(body, path.as_bytes());
    }

    for path in ["/first", "/second"] {
        let record = next_record(&mut proxy).await?;
        assert!(record.request().target().ends_with(path));
        assert!(matches!(
            settled(&record).await?,
            Outcome::Response(response) if response.status() == 200
        ));
    }

    upstream_task.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn keeps_forwarding_and_counts_records_dropped_from_a_full_queue() -> Result<(), TestError> {
    const REQUESTS: u64 = 4;
    let (upstream_addr, upstream_task) = serve_upstream(|_request: Request<Incoming>| async {
        Response::builder().body(Full::new(Bytes::from_static(b"ok")).boxed())
    })
    .await?;
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0).with_event_capacity(1))?;

    for index in 0..REQUESTS {
        let request = format!(
            "GET http://{upstream_addr}/{index} HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
        );
        let response = exchange_raw(proxy.local_addr(), &request).await?;
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.ends_with("ok"));
    }

    assert_eq!(proxy.dropped_records(), REQUESTS - 1);
    let kept = next_record(&mut proxy).await?;
    assert!(kept.request().target().ends_with("/0"));
    assert!(proxy.try_receive().is_none());

    upstream_task.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn stop_closes_and_marks_pending_exchanges_and_open_tunnels_incomplete()
-> Result<(), TestError> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let (received_sender, received_receiver) = tokio::sync::oneshot::channel();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await?;
        let _request = read_headers(&mut stream).await?;
        let _send_result = received_sender.send(());
        let (_tunnel, _) = upstream.accept().await?;
        tokio::time::sleep(TEST_TIMEOUT).await;
        Ok::<_, std::io::Error>(())
    });

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let proxy_addr = proxy.local_addr();
    let mut pending = TcpStream::connect(proxy_addr).await?;
    let request = format!(
        "GET http://{upstream_addr}/never HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
    );
    pending.write_all(request.as_bytes()).await?;
    timeout(TEST_TIMEOUT, received_receiver).await??;
    let pending_record = next_record(&mut proxy).await?;
    assert!(pending_record.outcome().is_in_flight());

    let mut tunnel = TcpStream::connect(proxy_addr).await?;
    let connect = format!("CONNECT {upstream_addr} HTTP/1.1\r\nHost: {upstream_addr}\r\n\r\n");
    tunnel.write_all(connect.as_bytes()).await?;
    let tunnel_response = timeout(TEST_TIMEOUT, read_headers(&mut tunnel)).await??;
    assert!(tunnel_response.starts_with(b"HTTP/1.1 200 OK"));
    let tunnel_record = next_record(&mut proxy).await?;
    let Outcome::Tunnel(tunnel_preview) = settled(&tunnel_record).await? else {
        return Err("expected a tunnel record".into());
    };

    tokio::task::spawn_blocking(move || proxy.stop()).await??;
    assert!(matches!(pending_record.outcome(), Outcome::Incomplete));
    assert_eq!(tunnel_preview.snapshot().state(), &TunnelState::Incomplete);

    let mut rest = Vec::new();
    let pending_closed = timeout(TEST_TIMEOUT, pending.read_to_end(&mut rest)).await?;
    assert!(
        pending_closed.is_err() || rest.is_empty(),
        "a pending exchange must end without a forwarded response"
    );
    let tunnel_closed = timeout(TEST_TIMEOUT, tunnel.read_to_end(&mut rest)).await?;
    assert!(tunnel_closed.is_err() || rest.is_empty());
    assert!(TcpStream::connect(proxy_addr).await.is_err());

    upstream_task.abort();
    Ok(())
}

/// Response body with a fixed number of equal chunks and no length hint,
/// so HTTP/1.1 sends it with chunked transfer coding.
struct RepeatBody {
    chunk: Bytes,
    remaining: usize,
}

impl RepeatBody {
    fn new(byte: u8, chunk_bytes: usize, chunks: usize) -> Self {
        Self {
            chunk: Bytes::from(vec![byte; chunk_bytes]),
            remaining: chunks,
        }
    }
}

impl Body for RepeatBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        if this.remaining == 0 {
            return Poll::Ready(None);
        }
        this.remaining -= 1;
        Poll::Ready(Some(Ok(Frame::data(this.chunk.clone()))))
    }

    fn is_end_stream(&self) -> bool {
        self.remaining == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::default()
    }
}

async fn serve_upstream<F, Fut>(handler: F) -> Result<(SocketAddr, JoinHandle<()>), TestError>
where
    F: Fn(Request<Incoming>) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = http::Result<Response<TestBody>>> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let handler = handler.clone();
            tokio::spawn(async move {
                let service = service_fn(&handler);
                let _ended = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    Ok((address, task))
}

async fn unused_addr() -> std::io::Result<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    listener.local_addr()
}

async fn exchange_raw(proxy_addr: SocketAddr, request: &str) -> Result<String, TestError> {
    let mut client = TcpStream::connect(proxy_addr).await?;
    client.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    timeout(TEST_TIMEOUT, client.read_to_end(&mut response)).await??;
    Ok(String::from_utf8(response)?)
}

fn field_values<'a>(message: &'a str, name: &str) -> Vec<&'a str> {
    message
        .split("\r\n")
        .filter_map(|line| line.split_once(':'))
        .filter(|(field, _)| field.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
        .collect()
}

fn captured_values<'a>(headers: &'a HeaderPreview, name: &str) -> Vec<&'a str> {
    headers
        .entries()
        .iter()
        .filter(|header| header.name() == name)
        .map(http_inspector_exchange::CapturedHeader::value)
        .collect()
}
