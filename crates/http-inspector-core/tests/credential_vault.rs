//! Original credential values reach the shared vault only while it is enabled,
//! and the captured exchange keeps them redacted either way.

use std::net::SocketAddr;

use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::credentials::{CredentialSide, CredentialVault};
use http_inspector_exchange::http_semantics::REDACTED_VALUE;
use http_inspector_exchange::{Exchange, Outcome};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

pub mod common;

use common::{TEST_TIMEOUT, TestError, TestResult, next_record, read_headers, settled};

const RESPONSE: &[u8] =
    b"HTTP/1.1 200 OK\r\nSet-Cookie: session=abc\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

async fn upstream() -> TestResult<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let _task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let _request = read_headers(&mut stream).await?;
            stream.write_all(RESPONSE).await?;
        }
        Ok::<_, std::io::Error>(())
    });
    Ok(addr)
}

async fn send(proxy: &mut ProxyHandle, upstream: SocketAddr) -> TestResult<Exchange> {
    let mut client = TcpStream::connect(proxy.local_addr()).await?;
    let request = format!(
        "GET http://{upstream}/ HTTP/1.1\r\nHost: {upstream}\r\nAuthorization: Bearer secret\r\nCookie: id=7\r\nConnection: close\r\n\r\n"
    );
    client.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    let _read = timeout(TEST_TIMEOUT, client.read_to_end(&mut response)).await?;
    let exchange = next_record(proxy).await?;
    let _outcome = settled(&exchange).await?;
    Ok(exchange)
}

fn value<'a>(headers: &'a http_inspector_exchange::HeaderPreview, name: &str) -> Option<&'a str> {
    headers.get(name).next()
}

#[tokio::test]
async fn enabled_vault_reveals_request_and_response_credentials() -> Result<(), TestError> {
    let upstream = upstream().await?;
    let vault = CredentialVault::new();
    let mut proxy =
        ProxyHandle::start(ProxyConfig::loopback(0).with_credential_vault(vault.clone()))?;

    let hidden = send(&mut proxy, upstream).await?;
    assert!(vault.is_empty());

    vault.set_enabled(true);
    let shown = send(&mut proxy, upstream).await?;
    let request = shown.request().headers();
    assert_eq!(value(request, "authorization"), Some(REDACTED_VALUE));
    let revealed = vault
        .reveal(shown.id(), CredentialSide::Request, request)
        .ok_or("request credentials not kept")?;
    assert_eq!(value(&revealed, "authorization"), Some("Bearer secret"));
    assert_eq!(value(&revealed, "cookie"), Some("id=7"));

    let Outcome::Response(response) = shown.outcome() else {
        return Err("expected a response".into());
    };
    assert_eq!(
        value(response.headers(), "set-cookie"),
        Some(REDACTED_VALUE)
    );
    let revealed = vault
        .reveal(shown.id(), CredentialSide::Response, response.headers())
        .ok_or("response credentials not kept")?;
    assert_eq!(value(&revealed, "set-cookie"), Some("session=abc"));
    assert!(
        vault
            .reveal(
                hidden.id(),
                CredentialSide::Request,
                hidden.request().headers()
            )
            .is_none()
    );

    vault.set_enabled(false);
    assert!(vault.is_empty());
    proxy.stop()?;
    Ok(())
}
