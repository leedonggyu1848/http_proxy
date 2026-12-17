//! Helpers shared by the integration tests in `tests/`.
//!
//! Each integration test is its own crate and declares this module as
//! `pub mod common;`. Because the module and its items are `pub`, a helper
//! that one test crate does not call is not reported as dead code there, and
//! no lint has to be silenced.

use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

#[path = "proxy.rs"]
mod proxy;
#[path = "tls.rs"]
mod tls;

pub use proxy::{
    HEADER_LIMIT, TEST_TIMEOUT, TestError, TestResult, exchange_through, next_record, read_headers,
    read_headers_within, settled, settled_within, wait_for_body_end,
};
pub use tls::loopback_tls_acceptor;

/// The largest request head [`read_request`] accepts.
const REQUEST_HEAD_LIMIT: usize = 64 * 1024;

/// What a test upstream received for one request.
#[derive(Debug, Eq, PartialEq)]
pub struct ReceivedRequest {
    pub method: String,
    pub target: String,
    /// Lowercase names with values, sorted, so header order does not matter.
    pub headers: Vec<(String, Vec<u8>)>,
    pub body: Vec<u8>,
}

/// Reads one HTTP/1.1 request with an optional `Content-Length` body.
pub async fn read_request(stream: &mut TcpStream) -> std::io::Result<ReceivedRequest> {
    let invalid = |message: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
    let head = read_headers_within(stream, REQUEST_HEAD_LIMIT).await?;
    let mut lines = head
        .split(|&byte| byte == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|line| !line.is_empty());
    let request_line = String::from_utf8_lossy(lines.next().ok_or_else(|| invalid("empty"))?);
    let mut parts = request_line.split(' ');
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or_default().to_owned();
    let mut headers = Vec::new();
    let mut length = 0;
    for line in lines {
        let colon = line
            .iter()
            .position(|&byte| byte == b':')
            .ok_or_else(|| invalid("header without colon"))?;
        let (name, value) = line.split_at(colon);
        let name = String::from_utf8_lossy(name).to_ascii_lowercase();
        let value = value.get(1..).unwrap_or_default().trim_ascii().to_vec();
        if name == "content-length" {
            length = String::from_utf8_lossy(&value)
                .parse()
                .map_err(|_| invalid("bad length"))?;
        }
        headers.push((name, value));
    }
    headers.sort();
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await?;
    Ok(ReceivedRequest {
        method,
        target,
        headers,
        body,
    })
}
