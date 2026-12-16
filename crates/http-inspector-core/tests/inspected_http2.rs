//! HTTP/2 client streams through an inspected CONNECT tunnel.

use std::convert::Infallible;
use std::fs;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};

use bytes::Bytes;
use http::{Request, Response, StatusCode, Version};
use http_body::{Body, Frame};
use http_body_util::{BodyExt, Empty, Full};
use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::{BodyLifecycle, Outcome};
use http_inspector_trust::HttpsInspection;
use hyper::body::Incoming;
use hyper::client::conn::http2 as client_http2;
use hyper::server::conn::{http1 as server_http1, http2 as server_http2};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::net::TcpListener;
use tokio::sync::Barrier;
use tokio::time::timeout;

pub mod common;
pub mod upstream_pool_support;

use common::{TEST_TIMEOUT, TestError, next_record, settled, wait_for_body_end};
use upstream_pool_support::{connect_inspected_with_alpn, test_tls_server_with_alpn};

#[derive(Debug, Default)]
struct FirstFrameThenPending(bool);

impl Body for FirstFrameThenPending {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        if self.0 {
            Poll::Pending
        } else {
            self.0 = true;
            Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(b"first")))))
        }
    }
}

fn inspected_proxy(root: String) -> Result<(ProxyHandle, tempfile::TempDir), TestError> {
    let temporary = tempfile::tempdir()?;
    let root_path = temporary.path().join("upstream-root.pem");
    fs::write(&root_path, root)?;
    let inspection = HttpsInspection::new(temporary.path().join("proxy-ca"))
        .with_additional_upstream_root(root_path)
        .with_http2(true);
    Ok((
        ProxyHandle::start(ProxyConfig::loopback(0).with_https_inspection(inspection))?,
        temporary,
    ))
}

async fn h2_client(
    proxy: &ProxyHandle,
    port: u16,
) -> Result<client_http2::SendRequest<Empty<Bytes>>, TestError> {
    let tls = connect_inspected_with_alpn(proxy, "localhost", port, &[b"h2"]).await?;
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
    let (sender, connection) =
        client_http2::handshake(TokioExecutor::new(), TokioIo::new(tls)).await?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    Ok(sender)
}

async fn get(
    sender: &mut client_http2::SendRequest<Empty<Bytes>>,
    port: u16,
    path: &str,
) -> Result<Response<Incoming>, TestError> {
    let request = Request::builder()
        .uri(format!("https://localhost:{port}{path}"))
        .body(Empty::new())?;
    Ok(timeout(TEST_TIMEOUT, sender.send_request(request)).await??)
}

#[tokio::test]
async fn h2_client_and_upstream_record_each_concurrent_stream() -> Result<(), TestError> {
    let (acceptor, root) = test_tls_server_with_alpn(vec!["localhost".into()], &[b"h2"])?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let handshakes = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(3));
    let count = Arc::clone(&handshakes);
    let upstream = tokio::spawn(async move {
        let Ok((socket, _)) = listener.accept().await else {
            return;
        };
        let Ok(tls) = acceptor.accept(socket).await else {
            return;
        };
        count.fetch_add(1, Ordering::SeqCst);
        let service = service_fn(move |request: Request<Incoming>| {
            let barrier = Arc::clone(&barrier);
            async move {
                assert_eq!(request.version(), Version::HTTP_2);
                if request.uri().path() != "/warm" {
                    barrier.wait().await;
                }
                Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"ok"))))
            }
        });
        let _ = server_http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service)
            .await;
    });
    let (mut proxy, _temporary) = inspected_proxy(root)?;
    let mut sender = h2_client(&proxy, port).await?;
    let warm = get(&mut sender, port, "/warm").await?;
    assert_eq!(warm.into_body().collect().await?.to_bytes(), "ok");
    let paths = ["/a", "/b", "/c"];
    let mut requests = Vec::new();
    for path in paths {
        let mut sender = sender.clone();
        requests.push(tokio::spawn(async move {
            let response = get(&mut sender, port, path).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.into_body().collect().await?.to_bytes(), "ok");
            Ok::<_, TestError>(())
        }));
    }
    for request in requests {
        timeout(TEST_TIMEOUT, request).await???;
    }
    assert_concurrent_records(&mut proxy, port).await?;
    assert_eq!(handshakes.load(Ordering::SeqCst), 1);
    upstream.abort();
    proxy.stop()?;
    Ok(())
}

async fn assert_concurrent_records(proxy: &mut ProxyHandle, port: u16) -> Result<(), TestError> {
    let setup = next_record(proxy).await?;
    assert!(matches!(
        settled(&setup).await?,
        Outcome::InspectionEstablished
    ));
    let warm_record = next_record(proxy).await?;
    assert!(matches!(settled(&warm_record).await?, Outcome::Response(_)));
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    for _ in 0..3 {
        let record = next_record(proxy).await?;
        assert_eq!(record.request().version(), Version::HTTP_2);
        seen.insert(record.request().target().to_owned());
        let Outcome::Response(response) = settled(&record).await? else {
            return Err("missing response".into());
        };
        assert_eq!(response.version(), Version::HTTP_2);
        ids.push(
            record
                .upstream_connection()
                .ok_or("missing upstream connection")?
                .id(),
        );
    }
    assert_eq!(seen.len(), 3);
    let paths = ["/a", "/b", "/c"];
    assert!(
        paths
            .iter()
            .all(|path| seen.contains(&format!("https://localhost:{port}{path}")))
    );
    assert!(
        ids.first()
            .is_some_and(|first| ids.iter().all(|id| id == first))
    );
    Ok(())
}

#[tokio::test]
async fn h2_client_forwards_to_http1_only_upstream() -> Result<(), TestError> {
    let (acceptor, root) = test_tls_server_with_alpn(vec!["localhost".into()], &[b"http/1.1"])?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let upstream = tokio::spawn(async move {
        let Ok((socket, _)) = listener.accept().await else {
            return;
        };
        let Ok(tls) = acceptor.accept(socket).await else {
            return;
        };
        let service = service_fn(|request: Request<Incoming>| async move {
            assert_eq!(request.version(), Version::HTTP_11);
            assert_eq!(
                request
                    .headers()
                    .get(http::header::HOST)
                    .and_then(|host| host.to_str().ok()),
                Some(format!("localhost:{port}").as_str())
            );
            Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"h1-ok"))))
        });
        let _ = server_http1::Builder::new()
            .serve_connection(TokioIo::new(tls), service)
            .await;
    });
    let (mut proxy, _temporary) = inspected_proxy(root)?;
    let mut sender = h2_client(&proxy, port).await?;
    let response = get(&mut sender, port, "/mixed").await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.into_body().collect().await?.to_bytes(), "h1-ok");
    let setup = next_record(&mut proxy).await?;
    assert!(matches!(
        settled(&setup).await?,
        Outcome::InspectionEstablished
    ));
    let record = next_record(&mut proxy).await?;
    assert_eq!(record.request().version(), Version::HTTP_2);
    let Outcome::Response(response) = settled(&record).await? else {
        return Err("missing response".into());
    };
    assert_eq!(response.version(), Version::HTTP_11);
    upstream.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn reset_stream_leaves_sibling_streams_recorded() -> Result<(), TestError> {
    let (acceptor, root) = test_tls_server_with_alpn(vec!["localhost".into()], &[b"h2"])?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let upstream = tokio::spawn(async move {
        let Ok((socket, _)) = listener.accept().await else {
            return;
        };
        let Ok(tls) = acceptor.accept(socket).await else {
            return;
        };
        let service = service_fn(|request: Request<Incoming>| async move {
            if request.uri().path() == "/slow" {
                Ok::<_, Infallible>(Response::new(FirstFrameThenPending::default().boxed()))
            } else {
                Ok::<_, Infallible>(Response::new(
                    Full::new(Bytes::from_static(b"fast")).boxed(),
                ))
            }
        });
        let _ = server_http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service)
            .await;
    });
    let (mut proxy, _temporary) = inspected_proxy(root)?;
    let mut sender = h2_client(&proxy, port).await?;
    let slow = get(&mut sender, port, "/slow").await?;
    let mut body = slow.into_body();
    let first = timeout(TEST_TIMEOUT, body.frame())
        .await?
        .ok_or("missing first frame")??;
    assert_eq!(first.into_data().map_err(|_| "expected data")?, "first");
    let fast = get(&mut sender, port, "/fast").await?;
    assert_eq!(fast.into_body().collect().await?.to_bytes(), "fast");
    drop(body);
    let after = get(&mut sender, port, "/after").await?;
    assert_eq!(after.into_body().collect().await?.to_bytes(), "fast");
    let setup = next_record(&mut proxy).await?;
    assert!(matches!(
        settled(&setup).await?,
        Outcome::InspectionEstablished
    ));
    let mut ids = Vec::new();
    for _ in 0..3 {
        let record = next_record(&mut proxy).await?;
        let path = record.request().target();
        let Outcome::Response(response) = settled(&record).await? else {
            return Err("missing response".into());
        };
        let body = wait_for_body_end(response.body()).await?;
        if path.ends_with("/slow") {
            assert_eq!(body.lifecycle(), BodyLifecycle::Cancelled);
        } else {
            assert_eq!(body.lifecycle(), BodyLifecycle::Complete);
            ids.push(
                record
                    .upstream_connection()
                    .ok_or("missing upstream connection")?
                    .id(),
            );
        }
    }
    assert_eq!(ids.len(), 2);
    assert_eq!(ids.first(), ids.get(1));
    upstream.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn cache_toggle_applies_to_new_streams_in_an_open_https_tunnel() -> Result<(), TestError> {
    let (acceptor, root) = test_tls_server_with_alpn(vec!["localhost".into()], &[b"h2"])?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let upstream = tokio::spawn(async move {
        let (socket, _) = listener.accept().await?;
        let tls = acceptor.accept(socket).await?;
        let service = service_fn(|request: Request<Incoming>| async move {
            let mut response = Response::new(Empty::<Bytes>::new());
            if request.headers().contains_key("if-none-match") {
                *response.status_mut() = StatusCode::NOT_MODIFIED;
            }
            Ok::<_, Infallible>(response)
        });
        server_http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service)
            .await?;
        Ok::<_, TestError>(())
    });
    let (proxy, _temporary) = inspected_proxy(root)?;
    let mut sender = h2_client(&proxy, port).await?;
    for (disabled, status) in [
        (false, StatusCode::NOT_MODIFIED),
        (true, StatusCode::OK),
        (false, StatusCode::NOT_MODIFIED),
    ] {
        proxy.set_cache_disabled(disabled);
        let request = Request::builder()
            .uri(format!("https://localhost:{port}/resource"))
            .header("if-none-match", "\"v1\"")
            .body(Empty::new())?;
        let response = timeout(TEST_TIMEOUT, sender.send_request(request)).await??;
        assert_eq!(response.status(), status);
        assert_eq!(response.headers().contains_key("cache-control"), disabled);
    }
    upstream.abort();
    proxy.stop()?;
    Ok(())
}
