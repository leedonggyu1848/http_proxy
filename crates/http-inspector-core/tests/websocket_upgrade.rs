//! Plain WebSocket upgrades through real client and upstream TCP connections.

use std::time::Duration;

use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::{
    FrameDirection, FrameKind, FrameSnapshot, Outcome, TunnelState, WebSocketFrame,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

pub mod common;

use common::{TEST_TIMEOUT, TestResult, next_record, read_headers, settled};

const SWITCHING: &[u8] = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: test\r\n\r\n";
const FRAME: &[u8] = &[0x81, 0x85, 1, 2, 3, 4, 0x69, 0x67, 0x6f, 0x68, 0x6e];
const BINARY_FRAME: &[u8] = &[0x82, 0x83, 1, 2, 3, 4, 0, 0, 0];
const CLOSE_FRAME: &[u8] = &[0x88, 0x82, 1, 2, 3, 4, 2, 0xea];

async fn send_upgrade(
    proxy: &ProxyHandle,
    upstream: std::net::SocketAddr,
) -> TestResult<TcpStream> {
    let mut client = TcpStream::connect(proxy.local_addr()).await?;
    let request = format!(
        "GET http://{upstream}/chat HTTP/1.1\r\nHost: {upstream}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGVzdA==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    client.write_all(request.as_bytes()).await?;
    Ok(client)
}

async fn echo_upgraded(mut stream: TcpStream) -> TestResult<String> {
    let request = String::from_utf8(read_headers(&mut stream).await?)?;
    stream.write_all(SWITCHING).await?;
    let (mut read, mut write) = stream.into_split();
    tokio::io::copy(&mut read, &mut write).await?;
    Ok(request)
}

fn assert_recorded_frames(frames: &FrameSnapshot) {
    assert_eq!(frames.frames().len(), 8);
    assert_eq!(
        frames.frames().first().map(WebSocketFrame::direction),
        Some(FrameDirection::ClientToUpstream)
    );
    assert_eq!(
        frames.frames().first().map(WebSocketFrame::kind),
        Some(FrameKind::Text)
    );
    assert_eq!(
        frames.frames().first().map(WebSocketFrame::payload),
        Some(b"hello".as_slice())
    );
    assert_eq!(frames.frames().first().map(WebSocketFrame::length), Some(5));
    assert_eq!(
        frames.frames().get(4).map(WebSocketFrame::kind),
        Some(FrameKind::Binary)
    );
    assert_eq!(
        frames.frames().get(6).map(WebSocketFrame::kind),
        Some(FrameKind::Close)
    );
    assert_eq!(
        frames.frames().get(6).and_then(WebSocketFrame::close_code),
        Some(1000)
    );
    assert!(
        frames
            .frames()
            .iter()
            .any(|frame| frame.direction() == FrameDirection::UpstreamToClient)
    );
    assert_eq!(frames.parse_error(), None);
}

#[tokio::test]
async fn relays_websocket_bytes_and_records_the_connection() -> TestResult {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let address = upstream.local_addr()?;
    let server = tokio::spawn(async move {
        let (stream, _) = upstream.accept().await?;
        echo_upgraded(stream).await
    });
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = send_upgrade(&proxy, address).await?;
    let head = timeout(TEST_TIMEOUT, read_headers(&mut client)).await??;
    assert!(head.starts_with(b"HTTP/1.1 101"));
    let response_head = String::from_utf8(head)?.to_ascii_lowercase();
    assert!(response_head.contains("upgrade: websocket\r\n"));
    assert!(response_head.contains("connection: upgrade\r\n"));
    let record = next_record(&mut proxy).await?;
    let Outcome::Response(response) = settled(&record).await? else {
        return Err("expected a response record".into());
    };
    assert_eq!(response.status().as_u16(), 101);
    let upgrade = response.upgrade().ok_or("missing upgrade preview")?.clone();
    for frame in [FRAME, FRAME, BINARY_FRAME, CLOSE_FRAME] {
        for chunk in frame.chunks(3) {
            client.write_all(chunk).await?;
        }
        let mut echoed = vec![0_u8; frame.len()];
        timeout(TEST_TIMEOUT, client.read_exact(&mut echoed)).await??;
        assert_eq!(echoed, frame);
    }
    client.shutdown().await?;
    let request = timeout(TEST_TIMEOUT, server).await???;
    let request = request.to_ascii_lowercase();
    assert!(request.contains("upgrade: websocket\r\n"));
    assert!(request.contains("connection: upgrade\r\n"));
    assert!(request.contains("sec-websocket-key: dgvzda=="));
    let snapshot = timeout(TEST_TIMEOUT, async {
        loop {
            let snapshot = upgrade.snapshot();
            if snapshot.state() == &TunnelState::Closed {
                return snapshot;
            }
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let total = (FRAME.len() * 2 + BINARY_FRAME.len() + CLOSE_FRAME.len()) as u64;
    assert_eq!(snapshot.client_to_upstream(), total);
    assert_eq!(snapshot.upstream_to_client(), total);
    assert_recorded_frames(&upgrade.frames());
    assert!(snapshot.duration() > Duration::ZERO);
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn forwards_rejected_upgrade_as_an_ordinary_response() -> TestResult {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let address = upstream.local_addr()?;
    let server = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await?;
        let request = String::from_utf8(read_headers(&mut stream).await?)?;
        stream
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope",
            )
            .await?;
        Ok::<_, common::TestError>(request)
    });
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = send_upgrade(&proxy, address).await?;
    let head = timeout(TEST_TIMEOUT, read_headers(&mut client)).await??;
    assert!(head.starts_with(b"HTTP/1.1 400"));
    let mut body = [0_u8; 4];
    timeout(TEST_TIMEOUT, client.read_exact(&mut body)).await??;
    assert_eq!(&body, b"nope");
    let record = next_record(&mut proxy).await?;
    let Outcome::Response(response) = settled(&record).await? else {
        return Err("expected a response record".into());
    };
    assert_eq!(response.status().as_u16(), 400);
    assert!(response.upgrade().is_none());
    let request = timeout(TEST_TIMEOUT, server).await???;
    assert!(request.to_ascii_lowercase().contains("upgrade: websocket"));
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn keeps_plain_h2c_fallback_behavior() -> TestResult {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let address = upstream.local_addr()?;
    let server = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await?;
        let request = String::from_utf8(read_headers(&mut stream).await?)?;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        Ok::<_, common::TestError>(request)
    });
    let proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = TcpStream::connect(proxy.local_addr()).await?;
    client.write_all(format!("GET http://{address}/ HTTP/1.1\r\nHost: {address}\r\nConnection: Upgrade, HTTP2-Settings\r\nUpgrade: h2c\r\nHTTP2-Settings: test\r\n\r\n").as_bytes()).await?;
    let head = timeout(TEST_TIMEOUT, read_headers(&mut client)).await??;
    assert!(head.starts_with(b"HTTP/1.1 200"));
    let request = timeout(TEST_TIMEOUT, server).await???.to_ascii_lowercase();
    assert!(!request.contains("upgrade: h2c"));
    assert!(!request.contains("http2-settings:"));
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn stopping_proxy_marks_open_upgrade_incomplete() -> TestResult {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let address = upstream.local_addr()?;
    let server = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await?;
        read_headers(&mut stream).await?;
        stream.write_all(SWITCHING).await?;
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest).await;
        Ok::<_, common::TestError>(())
    });
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = send_upgrade(&proxy, address).await?;
    timeout(TEST_TIMEOUT, read_headers(&mut client)).await??;
    let record = next_record(&mut proxy).await?;
    let Outcome::Response(response) = settled(&record).await? else {
        return Err("expected a response record".into());
    };
    let upgrade = response.upgrade().ok_or("missing upgrade preview")?.clone();
    tokio::task::spawn_blocking(move || proxy.stop()).await??;
    assert_eq!(upgrade.snapshot().state(), &TunnelState::Incomplete);
    timeout(TEST_TIMEOUT, server).await???;
    Ok(())
}

#[tokio::test]
async fn upgraded_connection_holds_the_connection_limit() -> TestResult {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let address = upstream.local_addr()?;
    let (close_first, first_closed) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (mut first, _) = upstream.accept().await?;
        read_headers(&mut first).await?;
        first.write_all(SWITCHING).await?;
        first_closed.await?;
        drop(first);
        let (mut second, _) = upstream.accept().await?;
        read_headers(&mut second).await?;
        second
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .await?;
        Ok::<_, common::TestError>(())
    });
    let proxy = ProxyHandle::start(ProxyConfig::loopback(0).with_max_connections(1))?;
    let mut first = send_upgrade(&proxy, address).await?;
    timeout(TEST_TIMEOUT, read_headers(&mut first)).await??;
    let mut second = TcpStream::connect(proxy.local_addr()).await?;
    second
        .write_all(
            format!("GET http://{address}/second HTTP/1.1\r\nHost: {address}\r\n\r\n").as_bytes(),
        )
        .await?;
    assert!(
        timeout(Duration::from_millis(150), read_headers(&mut second))
            .await
            .is_err()
    );
    first.shutdown().await?;
    drop(first);
    close_first.send(()).map_err(|()| "upstream task stopped")?;
    let head = timeout(TEST_TIMEOUT, read_headers(&mut second)).await??;
    assert!(head.starts_with(b"HTTP/1.1 200"));
    timeout(TEST_TIMEOUT, server).await???;
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn upgrade_skips_idle_pool_and_never_returns_its_connection() -> TestResult {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let address = upstream.local_addr()?;
    let server = tokio::spawn(async move {
        let (mut pooled, _) = upstream.accept().await?;
        read_headers(&mut pooled).await?;
        pooled
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .await?;
        let (mut upgraded, _) = tokio::select! {
            connection = upstream.accept() => connection?,
            request = read_headers(&mut pooled) => {
                return Err(format!("upgrade reused pooled connection: {request:?}").into());
            }
        };
        let request = String::from_utf8(read_headers(&mut upgraded).await?)?;
        assert!(request.to_ascii_lowercase().contains("upgrade: websocket"));
        upgraded.write_all(SWITCHING).await?;
        let (mut read, mut write) = upgraded.into_split();
        tokio::io::copy(&mut read, &mut write).await?;
        let third = tokio::select! {
            request = read_headers(&mut pooled) => request?,
            connection = upstream.accept() => {
                return Err(format!("ordinary request opened another connection: {connection:?}").into());
            }
        };
        pooled
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .await?;
        Ok::<_, common::TestError>(String::from_utf8(third)?)
    });

    let proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut first = TcpStream::connect(proxy.local_addr()).await?;
    first
        .write_all(
            format!("GET http://{address}/first HTTP/1.1\r\nHost: {address}\r\n\r\n").as_bytes(),
        )
        .await?;
    assert!(
        timeout(TEST_TIMEOUT, read_headers(&mut first))
            .await??
            .starts_with(b"HTTP/1.1 200")
    );
    drop(first);
    let mut upgraded = send_upgrade(&proxy, address).await?;
    assert!(
        timeout(TEST_TIMEOUT, read_headers(&mut upgraded))
            .await??
            .starts_with(b"HTTP/1.1 101")
    );
    upgraded.shutdown().await?;
    drop(upgraded);
    let mut third = TcpStream::connect(proxy.local_addr()).await?;
    third
        .write_all(
            format!("GET http://{address}/third HTTP/1.1\r\nHost: {address}\r\n\r\n").as_bytes(),
        )
        .await?;
    assert!(
        timeout(TEST_TIMEOUT, read_headers(&mut third))
            .await??
            .starts_with(b"HTTP/1.1 200")
    );
    let request = timeout(TEST_TIMEOUT, server).await???;
    assert!(request.starts_with("GET /third HTTP/1.1"));
    proxy.stop()?;
    Ok(())
}
