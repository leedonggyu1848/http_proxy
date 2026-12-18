use super::connection::UpstreamSender;
use super::*;
mod cancellation;
use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::header::{CONNECTION, CONTENT_LENGTH, TRANSFER_ENCODING, UPGRADE};
use http::uri::Authority;
use http::{HeaderMap, Method, StatusCode, Version};
use http_body::{Body, Frame, SizeHint};
use http_inspector_exchange::ConnectionId;
use hyper::client::conn::http1 as client_http1;

use http::{HeaderValue, Request};
use http_body_util::{BodyExt, Empty};
use http_inspector_trust::{Destination, UpstreamTlsKey};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn open_pair() -> io::Result<(PooledConnection, TcpStream)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (client, server) = tokio::try_join!(TcpStream::connect(addr), async {
        let (stream, _) = listener.accept().await?;
        Ok(stream)
    })?;
    let (sender, connection) = client_http1::handshake(TokioIo::new(client))
        .await
        .map_err(io::Error::other)?;
    let driver = tokio::spawn(async move {
        let _ = connection.await;
    })
    .abort_handle();
    Ok((
        PooledConnection::fresh(ConnectionId::next(), sender, driver),
        server,
    ))
}

fn put_http1(pool: &UpstreamPool, key: PoolKey, conn: PooledConnection) -> io::Result<()> {
    let UpstreamSender::Http1(sender) = conn.sender else {
        return Err(io::Error::other("expected HTTP/1 sender"));
    };
    let driver = conn
        .driver
        .ok_or_else(|| io::Error::other("missing HTTP/1 driver"))?;
    pool.put(key, conn.id, sender, driver);
    Ok(())
}

#[test]
fn pool_keys_partition_scheme_host_port_and_tls_verification()
-> Result<(), Box<dyn std::error::Error>> {
    let lower = PoolKey::plain(&Authority::from_static("example.com"), 80);
    let upper = PoolKey::plain(&Authority::from_static("EXAMPLE.COM:80"), 80);
    assert_eq!(lower, upper);

    let ipv6 = PoolKey::plain(&Authority::from_static("[::1]:8080"), 80);
    assert_eq!(
        ipv6,
        PoolKey::Plain {
            host: "::1".to_owned(),
            port: 8080,
        }
    );

    let dest_a = Destination::from_authority(&Authority::from_static("example.com:443"))?;
    let dest_b = Destination::from_authority(&Authority::from_static("other.example:443"))?;
    let https_sys = PoolKey::https(&dest_a, UpstreamTlsKey::SystemRoots);
    let https_root_a = PoolKey::https(&dest_a, UpstreamTlsKey::SystemPlusAdditionalRoots([1; 32]));
    let https_root_b = PoolKey::https(&dest_a, UpstreamTlsKey::SystemPlusAdditionalRoots([2; 32]));
    let https_other_host = PoolKey::https(&dest_b, UpstreamTlsKey::SystemRoots);
    let plain_443 = PoolKey::plain(&Authority::from_static("example.com:443"), 80);

    assert_ne!(https_sys, plain_443);
    assert_ne!(https_sys, https_root_a);
    assert_ne!(https_root_a, https_root_b);
    assert_ne!(https_sys, https_other_host);
    Ok(())
}

#[test]
fn classifies_idempotent_methods() {
    for method in [
        Method::GET,
        Method::HEAD,
        Method::PUT,
        Method::DELETE,
        Method::OPTIONS,
        Method::TRACE,
    ] {
        assert!(is_idempotent_method(&method), "{method}");
    }
    for method in [Method::POST, Method::PATCH, Method::CONNECT] {
        assert!(!is_idempotent_method(&method), "{method}");
    }
}

fn headers_with(pairs: &[(http::header::HeaderName, &'static str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.append(name.clone(), HeaderValue::from_static(value));
    }
    map
}

#[test]
fn classifies_keep_alive_framing_and_upgrades() {
    let h11 = Version::HTTP_11;
    let ok = StatusCode::OK;
    let sw = StatusCode::SWITCHING_PROTOCOLS;
    let framed = headers_with(&[(CONTENT_LENGTH, "5")]);
    let chunked = headers_with(&[(TRANSFER_ENCODING, "chunked")]);
    let empty = HeaderMap::new();
    let upgrade = headers_with(&[(CONNECTION, "upgrade"), (UPGRADE, "websocket")]);

    let allows =
        |m: Method, s: StatusCode, h: &HeaderMap| response_allows_keep_alive(&m, h11, s, h11, h);
    assert!(allows(Method::GET, ok, &framed));
    assert!(allows(Method::GET, ok, &chunked));
    assert!(allows(Method::HEAD, ok, &empty));
    assert!(allows(Method::GET, StatusCode::NO_CONTENT, &empty));
    assert!(allows(Method::GET, StatusCode::NOT_MODIFIED, &empty));
    assert!(!allows(Method::GET, ok, &empty));
    assert!(!allows(Method::GET, sw, &upgrade));
    assert!(!allows(Method::GET, sw, &empty));
    assert!(!allows(Method::GET, ok, &upgrade));
}

#[test]
fn classifies_keep_alive_versions_and_connection_tokens() {
    let h11 = Version::HTTP_11;
    let h10 = Version::HTTP_10;
    let ok = StatusCode::OK;
    let framed = headers_with(&[(CONTENT_LENGTH, "5")]);
    let close = headers_with(&[(CONTENT_LENGTH, "5"), (CONNECTION, "keep-alive, Close")]);
    let keep = headers_with(&[(CONTENT_LENGTH, "5"), (CONNECTION, "Keep-Alive")]);

    let allows = |req_v: Version, resp_v: Version, h: &HeaderMap| {
        response_allows_keep_alive(&Method::GET, req_v, ok, resp_v, h)
    };
    assert!(!allows(h11, h11, &close));
    assert!(!allows(h11, h10, &close));
    assert!(!allows(h10, h11, &framed));
    assert!(!allows(h11, h10, &framed));
    assert!(allows(h11, h10, &keep));
}

#[tokio::test]
async fn enforces_max_idle_per_host_and_closes_oldest_socket() -> io::Result<()> {
    let pool = UpstreamPool::new(2, Duration::from_secs(30));
    let key = PoolKey::Plain {
        host: "example.test".to_owned(),
        port: 80,
    };
    let (c1, mut s1) = open_pair().await?;
    let (c2, _s2) = open_pair().await?;
    let (c3, _s3) = open_pair().await?;
    let id2 = c2.id;
    let id3 = c3.id;

    put_http1(&pool, key.clone(), c1)?;
    put_http1(&pool, key.clone(), c2)?;
    assert_eq!(pool.idle_count(&key), 2);

    // Adding a third idle connection evicts and closes the oldest (c1).
    put_http1(&pool, key.clone(), c3)?;
    assert_eq!(pool.idle_count(&key), 2);
    let mut buf = [0_u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(2), s1.read(&mut buf))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "oldest socket stayed open"))??;
    assert_eq!(n, 0, "evicted idle connection must close its socket");

    // LIFO checkout returns c3 first, then c2.
    let out_first = pool
        .checkout(&key)
        .await
        .ok_or_else(|| io::Error::other("missing c3"))?;
    assert_eq!(out_first.id, id3);
    assert!(out_first.is_reused());
    let out_second = pool
        .checkout(&key)
        .await
        .ok_or_else(|| io::Error::other("missing c2"))?;
    assert_eq!(out_second.id, id2);
    assert!(out_second.is_reused());
    assert_eq!(pool.idle_count(&key), 0);

    out_first.close();
    out_second.close();
    Ok(())
}

#[tokio::test]
async fn evicts_expired_idle_connections_and_closes_all_on_shutdown() -> io::Result<()> {
    let pool = UpstreamPool::new(4, Duration::from_millis(40));
    let key = PoolKey::Plain {
        host: "example.test".to_owned(),
        port: 80,
    };
    let (c1, mut s1) = open_pair().await?;
    put_http1(&pool, key.clone(), c1)?;
    assert_eq!(pool.total_idle(), 1);

    tokio::time::sleep(Duration::from_millis(60)).await;
    pool.evict_expired();
    assert_eq!(pool.total_idle(), 0);
    let mut buf = [0_u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(2), s1.read(&mut buf))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "expired socket stayed open"))??;
    assert_eq!(n, 0);

    let (c2, mut s2) = open_pair().await?;
    put_http1(&pool, key.clone(), c2)?;
    assert_eq!(pool.total_idle(), 1);
    pool.close_all();
    assert_eq!(pool.total_idle(), 0);
    let n = tokio::time::timeout(Duration::from_secs(2), s2.read(&mut buf))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "closed pool left socket open"))??;
    assert_eq!(n, 0);

    // Once closed, new returns are immediately discarded.
    let (c3, mut s3) = open_pair().await?;
    put_http1(&pool, key, c3)?;
    assert_eq!(pool.total_idle(), 0);
    let n = tokio::time::timeout(Duration::from_secs(2), s3.read(&mut buf))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "post-close socket stayed open"))??;
    assert_eq!(n, 0);
    Ok(())
}

#[tokio::test]
async fn does_not_share_connections_across_different_tls_keys() -> io::Result<()> {
    let pool = UpstreamPool::new(4, Duration::from_secs(30));
    let dest = Destination::from_authority(&Authority::from_static("localhost:8443"))
        .map_err(io::Error::other)?;
    let key_a = PoolKey::https(&dest, UpstreamTlsKey::SystemPlusAdditionalRoots([0xAA; 32]));
    let key_b = PoolKey::https(&dest, UpstreamTlsKey::SystemPlusAdditionalRoots([0xBB; 32]));

    let (c1, _s1) = open_pair().await?;
    put_http1(&pool, key_a.clone(), c1)?;
    assert!(pool.checkout(&key_b).await.is_none());
    assert_eq!(pool.idle_count(&key_a), 1);

    let checked_out = pool
        .checkout(&key_a)
        .await
        .ok_or_else(|| io::Error::other("expected pooled connection under key_a"))?;
    checked_out.close();
    Ok(())
}

#[tokio::test]
async fn checkout_skips_connections_closed_by_peer() -> io::Result<()> {
    let pool = UpstreamPool::new(4, Duration::from_secs(30));
    let key = PoolKey::Plain {
        host: "example.test".to_owned(),
        port: 80,
    };
    let (c1, mut s1) = open_pair().await?;
    put_http1(&pool, key.clone(), c1)?;
    s1.shutdown().await?;
    drop(s1);

    // Wait briefly for the TCP FIN to reach the driver task.
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(pool.checkout(&key).await.is_none());
    assert_eq!(pool.idle_count(&key), 0);
    Ok(())
}

struct ChunkedTestBody {
    chunks: VecDeque<Bytes>,
    known_upper: bool,
}

impl Body for ChunkedTestBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Poll::Ready(self.chunks.pop_front().map(|chunk| Ok(Frame::data(chunk))))
    }

    fn is_end_stream(&self) -> bool {
        self.chunks.is_empty()
    }

    fn size_hint(&self) -> SizeHint {
        let remaining = self.chunks.iter().fold(0_u64, |total, chunk| {
            total.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX))
        });
        let mut hint = SizeHint::new();
        hint.set_lower(remaining);
        if self.known_upper {
            hint.set_upper(remaining);
        }
        hint
    }
}

#[tokio::test]
async fn replayed_body_emits_captured_chunks_once() -> Result<(), Box<dyn std::error::Error>> {
    let (first, handle) = replayable_body(
        http_body_util::Full::new(Bytes::from_static(b"hello")),
        MAX_RETRY_BODY_BYTES,
    );
    let first_bytes = first.collect().await?.to_bytes();
    assert_eq!(&first_bytes[..], b"hello");

    let replayed = handle
        .take_retry_body()
        .ok_or("expected small body to be replayable")?;
    assert_eq!(replayed.size_hint().exact(), Some(5));
    let retry_bytes = replayed.collect().await?.to_bytes();
    assert_eq!(&retry_bytes[..], b"hello");

    // Overflowing the retry buffer disables replay cleanly.
    let (big, big_handle) =
        replayable_body(http_body_util::Full::new(Bytes::from(vec![b'x'; 32])), 16);
    let _ = big.collect().await?;
    assert!(big_handle.take_retry_body().is_none());

    // Empty bodies are trivially replayable with exact size hint 0.
    let (empty, empty_handle) = replayable_body(Empty::<Bytes>::new(), MAX_RETRY_BODY_BYTES);
    assert!(empty.is_end_stream());
    let req = Request::builder().uri("/").body(empty)?;
    assert!(req.body().is_end_stream());
    let retry_empty = empty_handle
        .take_retry_body()
        .ok_or("empty body must be replayable")?;
    assert!(retry_empty.is_end_stream());
    assert_eq!(retry_empty.size_hint().exact(), Some(0));
    Ok(())
}

#[tokio::test]
async fn replay_limit_is_cumulative_and_does_not_interrupt_the_upload()
-> Result<(), Box<dyn std::error::Error>> {
    for limit in [4, 5] {
        let body = ChunkedTestBody {
            chunks: VecDeque::from([
                Bytes::from_static(b"ab"),
                Bytes::from_static(b"cd"),
                Bytes::from_static(b"e"),
            ]),
            known_upper: false,
        };
        let (first, handle) = replayable_body(body, limit);
        let sent = first.collect().await?.to_bytes();
        assert_eq!(&sent[..], b"abcde");
        let retry = handle.take_retry_body();
        if limit == 4 {
            assert!(retry.is_none());
        } else {
            let replayed = retry.ok_or("body at the limit should be replayable")?;
            assert_eq!(replayed.collect().await?.to_bytes(), sent);
        }
    }
    Ok(())
}

#[tokio::test]
async fn replayed_body_preserves_size_hint_across_buffered_and_remaining_frames()
-> Result<(), Box<dyn std::error::Error>> {
    // Partially polled body with known upper bound: 3 buffered + 4 remaining = exact 7.
    let bounded = ChunkedTestBody {
        chunks: VecDeque::from([Bytes::from_static(b"abc"), Bytes::from_static(b"defg")]),
        known_upper: true,
    };
    let (mut attempt, handle) = replayable_body(bounded, MAX_RETRY_BODY_BYTES);
    let first_frame = attempt.frame().await.ok_or("missing first frame")??;
    assert_eq!(first_frame.into_data().ok().as_deref(), Some(&b"abc"[..]));
    drop(attempt);

    let mut replayed = handle
        .take_retry_body()
        .ok_or("expected partially polled body to be replayable")?;
    assert_eq!(replayed.size_hint().exact(), Some(7));
    let replayed_first = replayed.frame().await.ok_or("missing replayed first")??;
    assert_eq!(
        replayed_first.into_data().ok().as_deref(),
        Some(&b"abc"[..])
    );
    assert_eq!(replayed.size_hint().exact(), Some(4));
    let rest = replayed.collect().await?.to_bytes();
    assert_eq!(&rest[..], b"defg");

    // Unbounded remaining body preserves lower bound and leaves upper None.
    let unbounded = ChunkedTestBody {
        chunks: VecDeque::from([Bytes::from_static(b"xy"), Bytes::from_static(b"123")]),
        known_upper: false,
    };
    let (mut attempt, handle) = replayable_body(unbounded, MAX_RETRY_BODY_BYTES);
    let _ = attempt.frame().await;
    drop(attempt);

    let replayed = handle
        .take_retry_body()
        .ok_or("expected unbounded body to be replayable")?;
    let hint = replayed.size_hint();
    assert_eq!(hint.lower(), 5);
    assert_eq!(hint.upper(), None);
    assert_eq!(&replayed.collect().await?.to_bytes()[..], b"xy123");
    Ok(())
}

async fn open_http2_pair()
-> Result<(PooledConnection, tokio::task::JoinHandle<()>), Box<dyn std::error::Error>> {
    use http_body_util::Full;
    use hyper::client::conn::http2 as client_http2;
    use hyper::server::conn::http2 as server_http2;
    use hyper::service::service_fn;
    use hyper_util::rt::TokioExecutor;

    struct ResetBody;
    impl Body for ResetBody {
        type Data = Bytes;
        type Error = io::Error;
        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
            Poll::Ready(Some(Err(io::Error::other("reset stream"))))
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (client, server) = tokio::try_join!(TcpStream::connect(addr), async {
        let (stream, _) = listener.accept().await?;
        Ok::<_, io::Error>(stream)
    })?;
    let server_task = tokio::spawn(async move {
        let service = service_fn(|request: Request<hyper::body::Incoming>| async move {
            let body = if request.uri().path() == "/reset" {
                ResetBody.boxed()
            } else {
                Full::new(Bytes::from_static(b"alive"))
                    .map_err(|never| match never {})
                    .boxed()
            };
            Ok::<_, std::convert::Infallible>(http::Response::new(body))
        });
        let _ = server_http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(server), service)
            .await;
    });
    let (sender, connection) =
        client_http2::handshake(TokioExecutor::new(), TokioIo::new(client)).await?;
    let driver = tokio::spawn(async move {
        let _ = connection.await;
    })
    .abort_handle();
    let fresh = PooledConnection::fresh_http2(ConnectionId::next(), sender, driver);
    Ok((fresh, server_task))
}

#[tokio::test]
async fn http2_checkout_shares_driver_and_one_stream_close_preserves_other()
-> Result<(), Box<dyn std::error::Error>> {
    let (fresh, server_task) = open_http2_pair().await?;
    let key = PoolKey::plain(&Authority::from_static("localhost"), 80);
    let pool = UpstreamPool::new(1, Duration::from_millis(20));
    pool.register_shared(key.clone(), &fresh);
    let first = pool.checkout(&key).await.ok_or("first checkout")?;
    let mut second = pool.checkout(&key).await.ok_or("second checkout")?;
    assert_eq!(fresh.id(), first.id());
    assert_eq!(first.id(), second.id());
    assert!(first.is_reused() && second.is_reused());
    first.close();
    let reset_body = http_body_util::Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed();
    let reset_request = Request::builder()
        .uri("http://localhost/reset")
        .body(reset_body)?;
    assert!(
        second
            .sender_mut()
            .send_request(reset_request)
            .await
            .is_err()
    );
    let mut third = pool.checkout(&key).await.ok_or("third checkout")?;
    assert_eq!(second.id(), third.id());
    let body = http_body_util::Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed();
    let request = Request::builder().uri("http://localhost/").body(body)?;
    let other_body = http_body_util::Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed();
    let other_request = Request::builder()
        .uri("http://localhost/other")
        .body(other_body)?;
    let (response, other_response) = tokio::join!(
        second.sender_mut().send_request(request),
        third.sender_mut().send_request(other_request),
    );
    assert_eq!(response?.into_body().collect().await?.to_bytes(), "alive");
    assert_eq!(
        other_response?.into_body().collect().await?.to_bytes(),
        "alive"
    );
    second.close();
    third.close();
    fresh.close();
    tokio::time::sleep(Duration::from_millis(25)).await;
    pool.evict_expired();
    assert!(pool.checkout(&key).await.is_none());
    server_task.abort();
    Ok(())
}
