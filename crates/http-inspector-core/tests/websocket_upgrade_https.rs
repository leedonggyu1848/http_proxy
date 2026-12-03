//! WebSocket upgrades through an inspected HTTPS CONNECT tunnel.

use std::fs;

use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::{
    CaptureSource, FailureStage, FrameDirection, FrameKind, Outcome, TunnelState, WebSocketFrame,
};
use http_inspector_trust::HttpsInspection;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

pub mod common;
pub mod upstream_pool_support;

use common::{TEST_TIMEOUT, TestResult, next_record, read_headers, settled};
use upstream_pool_support::{connect_inspected, test_tls_server_with_alpn};

const SWITCHING: &[u8] = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: test\r\n\r\n";
const FRAME: &[u8] = &[0x81, 0x85, 1, 2, 3, 4, 0x69, 0x67, 0x6f, 0x68, 0x6e];

fn inspected_proxy(root: String) -> TestResult<(ProxyHandle, tempfile::TempDir)> {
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

async fn send_upgrade(
    proxy: &ProxyHandle,
    port: u16,
    protocol: &str,
) -> TestResult<tokio_rustls::client::TlsStream<tokio::net::TcpStream>> {
    let mut client = connect_inspected(proxy, "localhost", port).await?;
    client.write_all(format!("GET /chat HTTP/1.1\r\nHost: localhost:{port}\r\nUpgrade: {protocol}\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGVzdA==\r\nSec-WebSocket-Version: 13\r\n\r\n").as_bytes()).await?;
    Ok(client)
}

#[tokio::test]
async fn relays_wss_bytes_with_http1_upstream_and_records_upgrade() -> TestResult {
    let (acceptor, root) =
        test_tls_server_with_alpn(vec!["localhost".into()], &[b"h2", b"http/1.1"])?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await?;
        let mut tls = acceptor.accept(socket).await?;
        assert_eq!(
            tls.get_ref().1.alpn_protocol(),
            Some(b"http/1.1".as_slice())
        );
        let head = String::from_utf8(read_headers(&mut tls).await?)?;
        assert!(head.to_ascii_lowercase().contains("upgrade: websocket"));
        tls.write_all(SWITCHING).await?;
        let mut frame = [0; FRAME.len()];
        tls.read_exact(&mut frame).await?;
        tls.write_all(&frame).await?;
        tls.shutdown().await?;
        Ok::<_, common::TestError>(())
    });
    let (mut proxy, _temporary) = inspected_proxy(root)?;
    let mut client = send_upgrade(&proxy, port, "websocket").await?;
    assert!(
        timeout(TEST_TIMEOUT, read_headers(&mut client))
            .await??
            .starts_with(b"HTTP/1.1 101")
    );
    let _connect = next_record(&mut proxy).await?;
    let record = next_record(&mut proxy).await?;
    assert_eq!(record.source(), CaptureSource::InspectedHttps);
    let Outcome::Response(response) = settled(&record).await? else {
        return Err("expected a response record".into());
    };
    assert_eq!(response.status().as_u16(), 101);
    let upgrade = response.upgrade().ok_or("missing upgrade preview")?.clone();
    client.write_all(FRAME).await?;
    let mut echoed = [0; FRAME.len()];
    timeout(TEST_TIMEOUT, client.read_exact(&mut echoed)).await??;
    assert_eq!(&echoed, FRAME);
    client.shutdown().await?;
    timeout(TEST_TIMEOUT, server).await???;
    drop(client);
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
    assert_eq!(snapshot.client_to_upstream(), FRAME.len() as u64);
    assert_eq!(snapshot.upstream_to_client(), FRAME.len() as u64);
    let frames = upgrade.frames();
    assert_eq!(frames.frames().len(), 2);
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
    assert_eq!(
        frames.frames().get(1).map(WebSocketFrame::direction),
        Some(FrameDirection::UpstreamToClient)
    );
    assert_eq!(frames.parse_error(), None);
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn rejected_wss_upgrade_is_an_ordinary_response() -> TestResult {
    let (acceptor, root) = test_tls_server_with_alpn(vec!["localhost".into()], &[b"http/1.1"])?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await?;
        let mut tls = acceptor.accept(socket).await?;
        read_headers(&mut tls).await?;
        tls.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope",
        )
        .await?;
        Ok::<_, common::TestError>(())
    });
    let (mut proxy, _temporary) = inspected_proxy(root)?;
    let mut client = send_upgrade(&proxy, port, "websocket").await?;
    assert!(
        timeout(TEST_TIMEOUT, read_headers(&mut client))
            .await??
            .starts_with(b"HTTP/1.1 400")
    );
    let mut body = [0; 4];
    timeout(TEST_TIMEOUT, client.read_exact(&mut body)).await??;
    assert_eq!(&body, b"nope");
    let _connect = next_record(&mut proxy).await?;
    let record = next_record(&mut proxy).await?;
    let Outcome::Response(response) = settled(&record).await? else {
        return Err("expected a response record".into());
    };
    assert_eq!(response.status().as_u16(), 400);
    assert!(response.upgrade().is_none());
    timeout(TEST_TIMEOUT, server).await???;
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn stopping_proxy_marks_wss_upgrade_incomplete() -> TestResult {
    let (acceptor, root) = test_tls_server_with_alpn(vec!["localhost".into()], &[b"http/1.1"])?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await?;
        let mut tls = acceptor.accept(socket).await?;
        read_headers(&mut tls).await?;
        tls.write_all(SWITCHING).await?;
        let mut rest = Vec::new();
        let _ = tls.read_to_end(&mut rest).await;
        Ok::<_, common::TestError>(())
    });
    let (mut proxy, _temporary) = inspected_proxy(root)?;
    let mut client = send_upgrade(&proxy, port, "websocket").await?;
    timeout(TEST_TIMEOUT, read_headers(&mut client)).await??;
    let _connect = next_record(&mut proxy).await?;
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
async fn rejects_non_websocket_upgrade_with_protocol_name() -> TestResult {
    let (_acceptor, root) = test_tls_server_with_alpn(vec!["localhost".into()], &[b"http/1.1"])?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (mut proxy, _temporary) = inspected_proxy(root)?;
    let mut client = send_upgrade(&proxy, port, "h2c").await?;
    assert!(
        timeout(TEST_TIMEOUT, read_headers(&mut client))
            .await??
            .starts_with(b"HTTP/1.1 400")
    );
    let mut body = Vec::new();
    let mut chunk = [0; 512];
    let len = timeout(TEST_TIMEOUT, client.read(&mut chunk)).await??;
    body.extend_from_slice(chunk.get(..len).ok_or("invalid read length")?);
    assert!(String::from_utf8_lossy(&body).contains("h2c"));
    let _connect = next_record(&mut proxy).await?;
    let record = next_record(&mut proxy).await?;
    let Outcome::Failed { stage, message } = settled(&record).await? else {
        return Err("expected a failed request record".into());
    };
    assert_eq!(*stage, FailureStage::Request);
    assert!(message.contains("h2c"));
    proxy.stop()?;
    Ok(())
}
