//! Integration tests for upstream pool isolation, idle limits and the cases that
//! must not be pooled.

use std::fs;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use http_inspector_core::https::HttpsInspection;
use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::Outcome;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Barrier, Notify};
use tokio::time::timeout;

pub mod common;
pub mod upstream_pool_support;

use common::{TEST_TIMEOUT, TestError, next_record, read_headers, settled};
use upstream_pool_support::*;

#[tokio::test]
async fn does_not_share_connections_across_different_hosts() -> Result<(), TestError> {
    let upstream_a = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_b = TcpListener::bind("127.0.0.1:0").await?;
    let addr_a = upstream_a.local_addr()?;
    let addr_b = upstream_b.local_addr()?;

    let spawn_keep_alive = |listener: TcpListener| {
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    while read_optional_headers(&mut stream)
                        .await
                        .ok()
                        .flatten()
                        .is_some()
                    {
                        if stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            }
        })
    };
    let server_a = spawn_keep_alive(upstream_a);
    let server_b = spawn_keep_alive(upstream_b);

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = TcpStream::connect(proxy.local_addr()).await?;

    for target in [
        format!("{addr_a}"),
        format!("{addr_b}"),
        format!("localhost:{}", addr_a.port()),
    ] {
        let req = format!("GET http://{target}/ HTTP/1.1\r\nHost: {target}\r\n\r\n");
        client.write_all(req.as_bytes()).await?;
        let (head, body) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
        assert!(head.starts_with(b"HTTP/1.1 200 OK"));
        assert_eq!(body, b"ok");
    }

    let r_a = next_record(&mut proxy).await?;
    let r_b = next_record(&mut proxy).await?;
    let r_localhost = next_record(&mut proxy).await?;
    let c_a = r_a.upstream_connection().ok_or("missing c_a")?;
    let c_b = r_b.upstream_connection().ok_or("missing c_b")?;
    let c_localhost = r_localhost
        .upstream_connection()
        .ok_or("missing c_localhost")?;
    assert!(!c_a.is_reused());
    assert!(!c_b.is_reused());
    assert!(!c_localhost.is_reused());
    assert_ne!(c_a.id(), c_b.id());
    assert_ne!(c_a.id(), c_localhost.id());
    assert_ne!(c_b.id(), c_localhost.id());

    server_a.abort();
    server_b.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn enforces_max_idle_per_host_and_closes_on_stop() -> Result<(), TestError> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let both_arrived = Arc::new(Barrier::new(2));
    let closed_count = Arc::new(AtomicUsize::new(0));
    let closed_notify = Arc::new(Notify::new());
    let server_closed = Arc::clone(&closed_count);
    let server_notify = Arc::clone(&closed_notify);
    let server_barrier = Arc::clone(&both_arrived);

    let server = tokio::spawn(async move {
        let mut index = 0_usize;
        loop {
            let Ok((mut stream, _)) = upstream.accept().await else {
                break;
            };
            index += 1;
            let current = index;
            let barrier = Arc::clone(&server_barrier);
            let closed = Arc::clone(&server_closed);
            let notify = Arc::clone(&server_notify);
            tokio::spawn(async move {
                while read_optional_headers(&mut stream)
                    .await
                    .ok()
                    .flatten()
                    .is_some()
                {
                    if current <= 2 {
                        barrier.wait().await;
                    }
                    if stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                closed.fetch_add(1, Ordering::SeqCst);
                notify.notify_waiters();
            });
        }
    });

    let mut proxy = ProxyHandle::start(
        ProxyConfig::loopback(0)
            .with_max_idle_per_host(1)
            .with_idle_timeout(Duration::from_secs(30)),
    )?;
    let proxy_addr = proxy.local_addr();
    let send_one = |path: &'static str| async move {
        let mut client = TcpStream::connect(proxy_addr).await?;
        let req = format!(
            "GET http://{upstream_addr}{path} HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
        );
        client.write_all(req.as_bytes()).await?;
        let (head, body) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
        assert!(head.starts_with(b"HTTP/1.1 200 OK"));
        assert_eq!(body, b"ok");
        Ok::<_, TestError>(())
    };
    tokio::try_join!(send_one("/a"), send_one("/b"))?;
    let _r1 = next_record(&mut proxy).await?;
    let _r2 = next_record(&mut proxy).await?;

    // One of the two connections must be evicted immediately because max_idle_per_host == 1.
    timeout(Duration::from_secs(2), async {
        while closed_count.load(Ordering::SeqCst) < 1 {
            closed_notify.notified().await;
        }
    })
    .await?;
    assert_eq!(closed_count.load(Ordering::SeqCst), 1);

    // Stopping the proxy must close the remaining pooled idle connection.
    proxy.stop()?;
    timeout(Duration::from_secs(2), async {
        while closed_count.load(Ordering::SeqCst) < 2 {
            closed_notify.notified().await;
        }
    })
    .await?;
    assert_eq!(closed_count.load(Ordering::SeqCst), 2);
    server.abort();
    Ok(())
}

#[tokio::test]
async fn evicts_idle_connection_after_idle_timeout() -> Result<(), TestError> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let expired_closed = Arc::new(AtomicUsize::new(0));
    let expired_notify = Arc::new(Notify::new());
    let expired_closed_ref = Arc::clone(&expired_closed);
    let expired_notify_ref = Arc::clone(&expired_notify);
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = upstream.accept().await else {
                break;
            };
            let closed = Arc::clone(&expired_closed_ref);
            let notify = Arc::clone(&expired_notify_ref);
            tokio::spawn(async move {
                while read_optional_headers(&mut stream)
                    .await
                    .ok()
                    .flatten()
                    .is_some()
                {
                    if stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                closed.fetch_add(1, Ordering::SeqCst);
                notify.notify_waiters();
            });
        }
    });

    let mut proxy =
        ProxyHandle::start(ProxyConfig::loopback(0).with_idle_timeout(Duration::from_millis(80)))?;
    let mut client = TcpStream::connect(proxy.local_addr()).await?;
    client
        .write_all(
            format!("GET http://{upstream_addr}/1 HTTP/1.1\r\nHost: {upstream_addr}\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    let _ = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    let first = next_record(&mut proxy).await?;
    let first_conn = first.upstream_connection().ok_or("missing first conn")?;

    // Wait for the idle reaper to close the expired connection without sending another request.
    timeout(Duration::from_secs(2), async {
        while expired_closed.load(Ordering::SeqCst) < 1 {
            expired_notify.notified().await;
        }
    })
    .await?;

    // Sending another request opens a fresh connection.
    client
        .write_all(
            format!(
                "GET http://{upstream_addr}/2 HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await?;
    let _ = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    let second = next_record(&mut proxy).await?;
    let second_conn = second.upstream_connection().ok_or("missing second conn")?;
    assert!(!second_conn.is_reused());
    assert_ne!(first_conn.id(), second_conn.id());
    assert!(second.timing().connect().is_some());

    server.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn does_not_share_inspected_https_across_different_connect_destinations()
-> Result<(), TestError> {
    let temporary = tempfile::tempdir()?;
    let upstream_root_path = temporary.path().join("upstream-root.pem");
    let (upstream_acceptor, upstream_root) =
        test_tls_server(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])?;
    fs::write(&upstream_root_path, upstream_root)?;

    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let port = upstream.local_addr()?.port();
    let handshakes = Arc::new(AtomicUsize::new(0));
    let handshake_counter = Arc::clone(&handshakes);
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
                while read_optional_headers(&mut tls)
                    .await
                    .ok()
                    .flatten()
                    .is_some()
                {
                    if tls
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
    });

    let inspection = HttpsInspection::new(temporary.path().join("proxy-ca"))
        .with_additional_upstream_root(upstream_root_path);
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0).with_https_inspection(inspection))?;

    for host in ["localhost", "127.0.0.1"] {
        let mut tls = connect_inspected(&proxy, host, port).await?;
        let req = format!("GET / HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
        tls.write_all(req.as_bytes()).await?;
        let (head, body) = timeout(TEST_TIMEOUT, read_one_http_response(&mut tls)).await??;
        assert!(head.starts_with(b"HTTP/1.1 200 OK"));
        assert_eq!(body, b"ok");
    }

    let _setup1 = next_record(&mut proxy).await?;
    let r1 = next_record(&mut proxy).await?;
    let _setup2 = next_record(&mut proxy).await?;
    let r2 = next_record(&mut proxy).await?;
    let c1 = r1.upstream_connection().ok_or("missing c1")?;
    let c2 = r2.upstream_connection().ok_or("missing c2")?;
    assert!(!c1.is_reused());
    assert!(!c2.is_reused());
    assert_ne!(c1.id(), c2.id());
    assert_eq!(handshakes.load(Ordering::SeqCst), 2);

    server.abort();
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn discards_already_closed_idle_connection_before_sending_post() -> Result<(), TestError> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let post_count = Arc::new(AtomicUsize::new(0));
    let post_counter = Arc::clone(&post_count);

    let server = tokio::spawn(async move {
        // Connection #1 serves warmup GET, then closes immediately while idle.
        let (mut first, _) = upstream.accept().await?;
        let _warmup = read_optional_request_with_body(&mut first).await?;
        first
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .await?;
        first.shutdown().await?;
        drop(first);

        // Connection #2 serves the POST once.
        let (mut second, _) = upstream.accept().await?;
        let Some((head, body)) = read_optional_request_with_body(&mut second).await? else {
            return Err(io::Error::other("missing POST"));
        };
        assert!(head.starts_with(b"POST /once "));
        assert_eq!(body, b"data");
        post_counter.fetch_add(1, Ordering::SeqCst);
        second
            .write_all(
                b"HTTP/1.1 201 Created\r\nContent-Length: 7\r\nConnection: close\r\n\r\ncreated",
            )
            .await?;
        Ok::<_, io::Error>(())
    });

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = TcpStream::connect(proxy.local_addr()).await?;
    client
        .write_all(
            format!("GET http://{upstream_addr}/warm HTTP/1.1\r\nHost: {upstream_addr}\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    let _ = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    // Allow TCP FIN from Connection #1 to be processed while idle.
    tokio::time::sleep(Duration::from_millis(30)).await;

    client
        .write_all(
            format!(
                "POST http://{upstream_addr}/once HTTP/1.1\r\nHost: {upstream_addr}\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndata"
            )
            .as_bytes(),
        )
        .await?;
    let (head, body) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client)).await??;
    assert!(head.starts_with(b"HTTP/1.1 201 Created"));
    assert_eq!(body, b"created");

    let r1 = next_record(&mut proxy).await?;
    let r2 = next_record(&mut proxy).await?;
    assert!(matches!(settled(&r1).await?, Outcome::Response(_)));
    assert!(matches!(settled(&r2).await?, Outcome::Response(_)));
    let c1 = r1.upstream_connection().ok_or("missing c1")?;
    let c2 = r2.upstream_connection().ok_or("missing c2")?;
    assert!(!c2.is_reused());
    assert_ne!(c1.id(), c2.id());
    assert_eq!(post_count.load(Ordering::SeqCst), 1);

    timeout(TEST_TIMEOUT, server).await???;
    proxy.stop()?;
    Ok(())
}

fn spawn_non_pooled_server(
    upstream: TcpListener,
    accepted: Arc<AtomicUsize>,
    first_reply: &'static [u8],
    close_after_first: bool,
) -> tokio::task::JoinHandle<io::Result<()>> {
    tokio::spawn(async move {
        let (mut first, _) = upstream.accept().await?;
        accepted.fetch_add(1, Ordering::SeqCst);
        let _ = read_optional_headers(&mut first).await?;
        first.write_all(first_reply).await?;
        if close_after_first {
            first.shutdown().await?;
            drop(first);
        } else {
            tokio::spawn(async move {
                let _ = read_optional_headers(&mut first).await;
            });
        }

        let (mut second, _) = upstream.accept().await?;
        accepted.fetch_add(1, Ordering::SeqCst);
        let _ = read_optional_headers(&mut second).await?;
        second
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await?;
        Ok(())
    })
}

async fn send_non_pooled_first(
    proxy_addr: std::net::SocketAddr,
    upstream_addr: std::net::SocketAddr,
    label: &'static str,
) -> Result<(), TestError> {
    let mut client = TcpStream::connect(proxy_addr).await?;
    let req = format!(
        "GET http://{upstream_addr}/{label} HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await?;
    if label == "switching-protocols" {
        let head = timeout(TEST_TIMEOUT, read_headers(&mut client)).await??;
        assert!(head.starts_with(b"HTTP/1.1 101"), "{label}");
    } else {
        let mut raw = Vec::new();
        timeout(TEST_TIMEOUT, client.read_to_end(&mut raw)).await??;
        assert!(raw.starts_with(b"HTTP/1.1 200 OK"), "{label}");
    }
    Ok(())
}

async fn assert_non_pooled_case(
    label: &'static str,
    first_reply: &'static [u8],
    close_after_first: bool,
) -> Result<(), TestError> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let accepted = Arc::new(AtomicUsize::new(0));
    let server = spawn_non_pooled_server(
        upstream,
        Arc::clone(&accepted),
        first_reply,
        close_after_first,
    );

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    send_non_pooled_first(proxy.local_addr(), upstream_addr, label).await?;

    let mut client2 = TcpStream::connect(proxy.local_addr()).await?;
    let req2 = format!(
        "GET http://{upstream_addr}/next HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
    );
    client2.write_all(req2.as_bytes()).await?;
    let (head2, body2) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client2)).await??;
    assert!(head2.starts_with(b"HTTP/1.1 200 OK"), "{label}");
    assert_eq!(body2, b"ok", "{label}");

    let r1 = next_record(&mut proxy).await?;
    let r2 = next_record(&mut proxy).await?;
    let _ = settled(&r1).await?;
    let _ = settled(&r2).await?;
    let c1 = r1.upstream_connection().ok_or("missing c1")?;
    let c2 = r2.upstream_connection().ok_or("missing c2")?;
    assert!(!c2.is_reused(), "{label} must not reuse connection");
    assert_ne!(c1.id(), c2.id(), "{label} must open a new connection");
    assert!(r2.timing().connect().is_some(), "{label}");
    timeout(TEST_TIMEOUT, server).await???;
    assert_eq!(accepted.load(Ordering::SeqCst), 2, "{label}");
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn does_not_pool_connection_close_upgrade_or_close_delimited_responses()
-> Result<(), TestError> {
    let cases: [(&'static str, &'static [u8], bool); 3] = [
        (
            "connection-close",
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            false,
        ),
        (
            "switching-protocols",
            b"HTTP/1.1 101 Switching Protocols\r\nConnection: upgrade\r\nUpgrade: custom\r\n\r\n",
            false,
        ),
        ("close-delimited", b"HTTP/1.1 200 OK\r\n\r\nhello", true),
    ];
    for (label, first_reply, close_after_first) in cases {
        assert_non_pooled_case(label, first_reply, close_after_first).await?;
    }
    Ok(())
}

#[tokio::test]
async fn closes_and_does_not_pool_upstream_when_client_drops_response_early()
-> Result<(), TestError> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_addr = upstream.local_addr()?;
    let first_closed = Arc::new(Notify::new());
    let first_closed_signal = Arc::clone(&first_closed);
    let accepted = Arc::new(AtomicUsize::new(0));
    let accepted_counter = Arc::clone(&accepted);

    let server = tokio::spawn(async move {
        // Connection #1 starts streaming a large body, then watches for EOF/reset
        // caused by the proxy discarding the half-read upstream connection.
        let (mut first, _) = upstream.accept().await?;
        accepted_counter.fetch_add(1, Ordering::SeqCst);
        let _ = read_optional_headers(&mut first).await?;
        first
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\n\r\npartial")
            .await?;
        tokio::spawn(async move {
            let mut buf = [0_u8; 16];
            let _ = first.read(&mut buf).await;
            first_closed_signal.notify_waiters();
        });

        // Connection #2 serves the follow-up request cleanly.
        let (mut second, _) = upstream.accept().await?;
        accepted_counter.fetch_add(1, Ordering::SeqCst);
        let _ = read_optional_headers(&mut second).await?;
        second
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await?;
        Ok::<_, io::Error>(())
    });

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client1 = TcpStream::connect(proxy.local_addr()).await?;
    client1
        .write_all(
            format!("GET http://{upstream_addr}/stream HTTP/1.1\r\nHost: {upstream_addr}\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    let head = timeout(TEST_TIMEOUT, read_headers(&mut client1)).await??;
    assert!(head.starts_with(b"HTTP/1.1 200 OK"));
    let mut partial = [0_u8; 7];
    timeout(TEST_TIMEOUT, client1.read_exact(&mut partial)).await??;
    assert_eq!(&partial, b"partial");
    // Client abandons the response body before EOF.
    drop(client1);

    timeout(Duration::from_secs(2), first_closed.notified()).await?;

    let mut client2 = TcpStream::connect(proxy.local_addr()).await?;
    client2
        .write_all(
            format!(
                "GET http://{upstream_addr}/fresh HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await?;
    let (head2, body2) = timeout(TEST_TIMEOUT, read_one_http_response(&mut client2)).await??;
    assert!(head2.starts_with(b"HTTP/1.1 200 OK"));
    assert_eq!(body2, b"ok");

    let r1 = next_record(&mut proxy).await?;
    let r2 = next_record(&mut proxy).await?;
    assert!(matches!(settled(&r1).await?, Outcome::Response(_)));
    assert!(matches!(settled(&r2).await?, Outcome::Response(_)));
    let c1 = r1.upstream_connection().ok_or("missing c1")?;
    let c2 = r2.upstream_connection().ok_or("missing c2")?;
    assert!(!c2.is_reused());
    assert_ne!(c1.id(), c2.id());
    assert!(r2.timing().connect().is_some());

    timeout(TEST_TIMEOUT, server).await???;
    assert_eq!(accepted.load(Ordering::SeqCst), 2);
    proxy.stop()?;
    Ok(())
}
