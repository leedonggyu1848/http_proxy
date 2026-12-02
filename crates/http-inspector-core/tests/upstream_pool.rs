//! Integration tests for upstream HTTP/1 connection reuse and retry across plain
//! HTTP and inspected HTTPS paths.

use std::fs;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::{FailureStage, Outcome};
use http_inspector_trust::HttpsInspection;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

pub mod common;
pub mod upstream_pool_support;

use common::{TEST_TIMEOUT, TestError, next_record, settled, wait_for_body_end};
use upstream_pool_support::*;

#[tokio::test]
async fn reuses_upstream_connection_for_plain_http_requests() -> Result<(), TestError> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let accepted = Arc::new(AtomicUsize::new(0));
    let accepted_counter = Arc::clone(&accepted);
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = upstream.accept().await else {
                break;
            };
            accepted_counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut count = 0_usize;
                while read_optional_headers(&mut stream)
                    .await
                    .ok()
                    .flatten()
                    .is_some()
                {
                    count += 1;
                    let body = format!("reply-{count}");
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if stream.write_all(reply.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = TcpStream::connect(proxy.local_addr()).await?;

    // Send two sequential requests over a keep-alive client connection.
    let first_req =
        format!("GET http://{upstream_addr}/one HTTP/1.1\r\nHost: {upstream_addr}\r\n\r\n");
    client.write_all(first_req.as_bytes()).await?;
    let (h1, b1) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    assert!(h1.starts_with(b"HTTP/1.1 200 OK"));
    assert_eq!(b1, b"reply-1");

    let second_req = format!(
        "GET http://{upstream_addr}/two HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
    );
    client.write_all(second_req.as_bytes()).await?;
    let (h2, b2) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    assert!(h2.starts_with(b"HTTP/1.1 200 OK"));
    assert_eq!(b2, b"reply-2");

    let r1 = next_record(&mut proxy).await?;
    let r2 = next_record(&mut proxy).await?;
    assert!(matches!(settled(&r1).await?, Outcome::Response(_)));
    assert!(matches!(settled(&r2).await?, Outcome::Response(_)));

    let c1 = r1.upstream_connection().ok_or("missing connection on r1")?;
    let c2 = r2.upstream_connection().ok_or("missing connection on r2")?;
    assert!(!c1.is_reused());
    assert!(c2.is_reused());
    assert_eq!(c1.id(), c2.id());
    assert!(r1.timing().connect().is_some());
    assert_eq!(r2.timing().connect(), None);
    assert_eq!(r2.timing().connect_span(), None);
    assert_eq!(accepted.load(Ordering::SeqCst), 1);

    server.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn reuses_upstream_connection_for_inspected_https_requests() -> Result<(), TestError> {
    let temporary = tempfile::tempdir()?;
    let upstream_root_path = temporary.path().join("upstream-root.pem");
    let (upstream_acceptor, upstream_root) = test_tls_server(vec!["localhost".to_owned()])?;
    fs::write(&upstream_root_path, upstream_root)?;

    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let tls_handshakes = Arc::new(AtomicUsize::new(0));
    let handshake_counter = Arc::clone(&tls_handshakes);
    let server = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = upstream.accept().await else {
                break;
            };
            let acceptor = upstream_acceptor.clone();
            let counter = Arc::clone(&handshake_counter);
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                let mut count = 0_usize;
                while read_optional_headers(&mut tls)
                    .await
                    .ok()
                    .flatten()
                    .is_some()
                {
                    count += 1;
                    let body = format!("tls-{count}");
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if tls.write_all(reply.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    let inspection = HttpsInspection::new(temporary.path().join("proxy-ca"))
        .with_additional_upstream_root(upstream_root_path)
        .with_http2(true);
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0).with_https_inspection(inspection))?;

    let mut tls = connect_inspected(&proxy, "localhost", upstream_addr.port()).await?;
    let req1 = format!(
        "GET /first HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
        upstream_addr.port()
    );
    tls.write_all(req1.as_bytes()).await?;
    let (_, b1) = timeout(TEST_TIMEOUT, read_one_http_response(&mut tls)).await??;
    assert_eq!(b1, b"tls-1");

    let req2 = format!(
        "GET /second HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
        upstream_addr.port()
    );
    tls.write_all(req2.as_bytes()).await?;
    let (_, b2) = timeout(TEST_TIMEOUT, read_one_http_response(&mut tls)).await??;
    assert_eq!(b2, b"tls-2");

    let setup = next_record(&mut proxy).await?;
    assert!(matches!(
        settled(&setup).await?,
        Outcome::InspectionEstablished
    ));
    let r1 = next_record(&mut proxy).await?;
    let r2 = next_record(&mut proxy).await?;
    assert!(matches!(settled(&r1).await?, Outcome::Response(_)));
    assert!(matches!(settled(&r2).await?, Outcome::Response(_)));

    let c1 = r1.upstream_connection().ok_or("missing connection on r1")?;
    let c2 = r2.upstream_connection().ok_or("missing connection on r2")?;
    assert!(!c1.is_reused());
    assert!(c2.is_reused());
    assert_eq!(c1.id(), c2.id());
    assert!(r1.timing().connect().is_some());
    assert_eq!(r2.timing().connect(), None);
    assert_eq!(r2.timing().connect_span(), None);
    assert_eq!(tls_handshakes.load(Ordering::SeqCst), 1);

    server.abort();
    proxy.stop()?;
    Ok(())
}

fn spawn_flaky_idempotent_server(
    upstream: TcpListener,
    accepted: Arc<AtomicUsize>,
) -> tokio::task::JoinHandle<io::Result<()>> {
    tokio::spawn(async move {
        // Connection #1: serves warmup GET, then closes without replying as soon as
        // a second request starts arriving (simulating an idle keep-alive close race).
        let (mut first, _) = upstream.accept().await?;
        accepted.fetch_add(1, Ordering::SeqCst);
        let _warmup = read_optional_request_with_body(&mut first).await?;
        first
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nwarm")
            .await?;
        let _dropped = read_optional_request_with_body(&mut first).await?;
        drop(first);

        // Connection #2: serves retried GET, then drops on the next request (PUT).
        let (mut second, _) = upstream.accept().await?;
        accepted.fetch_add(1, Ordering::SeqCst);
        let _retried_get = read_optional_request_with_body(&mut second).await?;
        second
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\nretried")
            .await?;
        let _dropped_put = read_optional_request_with_body(&mut second).await?;
        drop(second);

        // Connection #3: serves retried PUT and echoes its body back.
        let (mut third, _) = upstream.accept().await?;
        accepted.fetch_add(1, Ordering::SeqCst);
        let Some((_, put_body)) = read_optional_request_with_body(&mut third).await? else {
            return Err(io::Error::other("missing retried PUT"));
        };
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            put_body.len()
        );
        third.write_all(reply.as_bytes()).await?;
        third.write_all(&put_body).await?;
        Ok(())
    })
}

#[tokio::test]
async fn retries_idempotent_requests_when_upstream_closes_idle_connection() -> Result<(), TestError>
{
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let accepted = Arc::new(AtomicUsize::new(0));
    let server = spawn_flaky_idempotent_server(upstream, Arc::clone(&accepted));

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = TcpStream::connect(proxy.local_addr()).await?;

    // 1. Warmup GET puts Connection #1 into the pool.
    client
        .write_all(
            format!("GET http://{upstream_addr}/warm HTTP/1.1\r\nHost: {upstream_addr}\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    let (_, b1) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    assert_eq!(b1, b"warm");

    // 2. GET hits Connection #1 which closes without answering -> retried on Connection #2.
    client
        .write_all(
            format!("GET http://{upstream_addr}/retry HTTP/1.1\r\nHost: {upstream_addr}\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    let (h2, b2) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    assert!(h2.starts_with(b"HTTP/1.1 200 OK"));
    assert_eq!(b2, b"retried");

    // 3. PUT with a small body hits Connection #2 which closes -> retried on Connection #3.
    client
        .write_all(
            format!(
                "PUT http://{upstream_addr}/item HTTP/1.1\r\nHost: {upstream_addr}\r\nContent-Length: 7\r\nConnection: close\r\n\r\npayload"
            )
            .as_bytes(),
        )
        .await?;
    let (h3, b3) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    assert!(h3.starts_with(b"HTTP/1.1 200 OK"));
    assert_eq!(b3, b"payload");

    let r1 = next_record(&mut proxy).await?;
    let r2 = next_record(&mut proxy).await?;
    let r3 = next_record(&mut proxy).await?;
    assert!(matches!(settled(&r1).await?, Outcome::Response(_)));
    assert!(matches!(settled(&r2).await?, Outcome::Response(_)));
    assert!(matches!(settled(&r3).await?, Outcome::Response(_)));

    let c1 = r1.upstream_connection().ok_or("missing c1")?;
    let c2 = r2.upstream_connection().ok_or("missing c2")?;
    let c3 = r3.upstream_connection().ok_or("missing c3")?;
    assert!(!c1.is_reused());
    assert!(
        !c2.is_reused(),
        "retried GET completed on a fresh connection"
    );
    assert_ne!(c1.id(), c2.id());
    assert_sequential_retry_timing(&r2)?;
    assert!(
        !c3.is_reused(),
        "retried PUT completed on a fresh connection"
    );
    assert_ne!(c2.id(), c3.id());
    assert_sequential_retry_timing(&r3)?;

    // The retried PUT body must be observed exactly once (7 bytes, not 14).
    let put_body = wait_for_body_end(r3.request().body().ok_or("missing PUT body")?).await?;
    assert_eq!(put_body.observed_bytes(), 7);
    assert_eq!(put_body.bytes(), b"payload");

    timeout(TEST_TIMEOUT, server).await???;
    assert_eq!(accepted.load(Ordering::SeqCst), 3);
    proxy.stop()?;
    Ok(())
}

fn assert_sequential_retry_timing(
    record: &http_inspector_exchange::Exchange,
) -> Result<(), TestError> {
    let timing = record.timing();
    let connect = timing
        .connect_span()
        .ok_or("missing connect span on retry")?;
    let send = timing.send_span().ok_or("missing send span on retry")?;
    let wait = timing.wait_span().ok_or("missing wait span on retry")?;
    assert!(
        connect.end() <= send.start(),
        "connect {connect:?} overlapped send {send:?}"
    );
    assert!(
        send.end() <= wait.start(),
        "send {send:?} overlapped wait {wait:?}"
    );
    assert_eq!(Some(wait.end()), timing.settled());
    Ok(())
}

#[tokio::test]
async fn does_not_retry_non_idempotent_post_when_idle_connection_closes() -> Result<(), TestError> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let accepted = Arc::new(AtomicUsize::new(0));
    let post_attempts = Arc::new(AtomicUsize::new(0));
    let accepted_counter = Arc::clone(&accepted);
    let post_counter = Arc::clone(&post_attempts);

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = upstream.accept().await else {
                break;
            };
            let conn_num = accepted_counter.fetch_add(1, Ordering::SeqCst) + 1;
            let posts = Arc::clone(&post_counter);
            tokio::spawn(async move {
                if conn_num == 1 {
                    let _warmup = read_optional_request_with_body(&mut stream).await;
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                        .await;
                    // When the next request (POST) arrives on the pooled socket,
                    // close without replying. A retry would open connection #2.
                    if let Ok(Some((head, _))) = read_optional_request_with_body(&mut stream).await
                        && head.starts_with(b"POST ")
                    {
                        posts.fetch_add(1, Ordering::SeqCst);
                    }
                    drop(stream);
                } else {
                    if let Ok(Some((head, _))) = read_optional_request_with_body(&mut stream).await
                        && head.starts_with(b"POST ")
                    {
                        posts.fetch_add(1, Ordering::SeqCst);
                    }
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nduplicate")
                        .await;
                }
            });
        }
    });

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = TcpStream::connect(proxy.local_addr()).await?;

    // 1. Warmup GET establishes Connection #1 in the pool.
    client
        .write_all(
            format!("GET http://{upstream_addr}/warm HTTP/1.1\r\nHost: {upstream_addr}\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    let (_, b1) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    assert_eq!(b1, b"ok");

    // 2. Non-idempotent POST over the pooled connection must NOT be retried when it closes.
    client
        .write_all(
            format!(
                "POST http://{upstream_addr}/charge HTTP/1.1\r\nHost: {upstream_addr}\r\nContent-Length: 10\r\nConnection: close\r\n\r\namount=100"
            )
            .as_bytes(),
        )
        .await?;
    let mut response = Vec::new();
    timeout(TEST_TIMEOUT, client.read_to_end(&mut response)).await??;
    assert!(
        response.starts_with(b"HTTP/1.1 502 Bad Gateway"),
        "{}",
        String::from_utf8_lossy(&response)
    );

    let r1 = next_record(&mut proxy).await?;
    let r2 = next_record(&mut proxy).await?;
    assert!(matches!(settled(&r1).await?, Outcome::Response(_)));
    assert!(matches!(
        settled(&r2).await?,
        Outcome::Failed {
            stage: FailureStage::Response,
            ..
        }
    ));
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    assert_eq!(post_attempts.load(Ordering::SeqCst), 1);

    server.abort();
    proxy.stop()?;
    Ok(())
}
