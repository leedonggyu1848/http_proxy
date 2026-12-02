//! End-to-end forwarding from an inspected HTTP/1.1 client to an HTTP/2 upstream.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use http::{Request, Response, Version};
use http_body_util::Full;
use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::Outcome;
use http_inspector_trust::HttpsInspection;
use hyper::body::Incoming;
use hyper::server::conn::http2;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::time::timeout;

pub mod common;
pub mod upstream_pool_support;

use common::{TEST_TIMEOUT, TestError, next_record, settled};
use upstream_pool_support::{connect_inspected, read_one_http_response, test_tls_server_with_alpn};

#[tokio::test]
async fn shares_one_http2_upstream_across_http1_client_connections() -> Result<(), TestError> {
    let temporary = tempfile::tempdir()?;
    let upstream_root_path = temporary.path().join("upstream-root.pem");
    let (acceptor, root) = test_tls_server_with_alpn(vec!["localhost".into()], &[b"h2"])?;
    fs::write(&upstream_root_path, root)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_port = listener.local_addr()?.port();
    let handshakes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&handshakes);
    let server = tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            let counter = Arc::clone(&counter);
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(socket).await else {
                    return;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                let service = service_fn(|request: Request<Incoming>| async move {
                    let valid = request.version() == Version::HTTP_2
                        && request.uri().authority().is_some_and(|authority| {
                            authority.as_str() == format!("LOCALHOST:{upstream_port}")
                        })
                        && !request.headers().contains_key(http::header::HOST);
                    let body = if valid { "h2-ok" } else { "bad-head" };
                    Ok::<_, std::convert::Infallible>(Response::new(Full::new(Bytes::from(body))))
                });
                let _ = http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            });
        }
    });

    let inspection = HttpsInspection::new(temporary.path().join("proxy-ca"))
        .with_additional_upstream_root(upstream_root_path)
        .with_http2(true);
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0).with_https_inspection(inspection))?;

    for path in ["/one", "/two", "/three"] {
        let mut client = connect_inspected(&proxy, "localhost", upstream_port).await?;
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: LOCALHOST:{upstream_port}\r\nConnection: close\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await?;
        let (headers, body) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
        assert!(headers.starts_with(b"HTTP/1.1 200 OK"));
        assert_eq!(body, b"h2-ok");
    }

    let mut ids = Vec::new();
    for index in 0..3 {
        let setup = next_record(&mut proxy).await?;
        assert!(matches!(
            settled(&setup).await?,
            Outcome::InspectionEstablished
        ));
        let record = next_record(&mut proxy).await?;
        assert_eq!(record.request().version(), Version::HTTP_11);
        let Outcome::Response(response) = settled(&record).await? else {
            return Err("upstream request failed".into());
        };
        assert_eq!(response.version(), Version::HTTP_2);
        let connection = record
            .upstream_connection()
            .ok_or("missing upstream connection")?;
        assert_eq!(connection.is_reused(), index != 0);
        ids.push(connection.id());
    }
    assert!(ids.iter().all(|id| Some(id) == ids.first()));
    assert_eq!(handshakes.load(Ordering::SeqCst), 1);
    server.abort();
    proxy.stop()?;
    Ok(())
}
