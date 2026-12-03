//! Relaying upgraded CONNECT and WebSocket streams while counting bytes.

use std::fmt::Display;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, copy_bidirectional};

use super::capture::{ERROR_BYTES, bounded_text};
use super::capture_context::TunnelCapture;
use http_inspector_exchange::{FailureStage, TunnelWriter};

pub(super) mod websocket;

/// Waits for the client upgrade, then relays bytes until both sides finish.
///
/// The outcome is written to `tunnel`: an upgrade error becomes an `Upgrade`
/// failure unless the proxy is shutting down, a relay error a `Tunnel`
/// failure, and a clean finish `Closed`. Because `tunnel` is already
/// constructed before this future is polled, dropping the future at any point
/// — including before its first poll — marks an unfinished tunnel `Incomplete`
/// and records its final snapshot in the session journal.
pub(super) async fn relay<F, C, E, U>(on_upgrade: F, mut upstream: U, tunnel: TunnelCapture)
where
    F: Future<Output = Result<C, E>>,
    C: AsyncRead + AsyncWrite + Unpin,
    E: Display,
    U: AsyncRead + AsyncWrite + Unpin,
{
    let writer = tunnel.writer();
    let client = match on_upgrade.await {
        Ok(client) => client,
        Err(error) => {
            if !tunnel.is_stopped() {
                writer.fail(FailureStage::Upgrade, failure_text(&error));
            }
            return;
        }
    };
    let mut client = CountingClient {
        inner: client,
        tunnel: writer,
        frames: tunnel.websocket_compression().map(FrameTap::new),
    };
    match copy_bidirectional(&mut client, &mut upstream).await {
        Ok(_) => writer.close(),
        Err(error) => writer.fail(FailureStage::Tunnel, failure_text(&error)),
    }
}

/// Waits for both HTTP upgrades before relaying the WebSocket byte stream.
pub(super) async fn relay_upgrade<CF, C, CE, UF, U, UE>(
    client: CF,
    upstream: UF,
    tunnel: TunnelCapture,
) where
    CF: Future<Output = Result<C, CE>>,
    UF: Future<Output = Result<U, UE>>,
    C: AsyncRead + AsyncWrite + Unpin,
    U: AsyncRead + AsyncWrite + Unpin,
    CE: Display,
    UE: Display,
{
    let upstream = match upstream.await {
        Ok(upstream) => upstream,
        Err(error) => {
            if !tunnel.is_stopped() {
                tunnel
                    .writer()
                    .fail(FailureStage::Upgrade, failure_text(&error));
            }
            return;
        }
    };
    relay(client, upstream, tunnel).await;
}

fn failure_text(error: &impl Display) -> String {
    bounded_text(&error.to_string(), ERROR_BYTES)
}

/// Client side of a tunnel: reads go upstream, writes came from upstream.
struct CountingClient<'tunnel, C> {
    inner: C,
    tunnel: &'tunnel TunnelWriter,
    frames: Option<FrameTap>,
}

struct FrameTap {
    client_to_upstream: websocket::FrameParser,
    upstream_to_client: websocket::FrameParser,
}

impl FrameTap {
    const fn new(compression: bool) -> Self {
        use http_inspector_exchange::FrameDirection;
        Self {
            client_to_upstream: websocket::FrameParser::new(
                FrameDirection::ClientToUpstream,
                compression,
            ),
            upstream_to_client: websocket::FrameParser::new(
                FrameDirection::UpstreamToClient,
                compression,
            ),
        }
    }
}

impl<C: AsyncRead + Unpin> AsyncRead for CountingClient<'_, C> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(context, buffer);
        if matches!(result, Poll::Ready(Ok(()))) {
            let read = buffer.filled().len().saturating_sub(before);
            self.tunnel.add_client_to_upstream(read);
            let tunnel = self.tunnel;
            if let Some(frames) = self.frames.as_mut() {
                let parser = &mut frames.client_to_upstream;
                let had_error = parser.error().is_some();
                parser.push(
                    buffer.filled().get(before..).unwrap_or_default(),
                    &mut |frame| {
                        tunnel.record_frame(frame);
                    },
                );
                if !had_error && let Some(error) = parser.error() {
                    tunnel.record_frame_parse_error(error.to_owned());
                }
            }
        }
        result
    }
}

impl<C: AsyncWrite + Unpin> AsyncWrite for CountingClient<'_, C> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(context, data);
        if let Poll::Ready(Ok(written)) = result {
            self.tunnel.add_upstream_to_client(written);
            let tunnel = self.tunnel;
            if let Some(frames) = self.frames.as_mut() {
                let parser = &mut frames.upstream_to_client;
                let had_error = parser.error().is_some();
                parser.push(data.get(..written).unwrap_or_default(), &mut |frame| {
                    tunnel.record_frame(frame);
                });
                if !had_error && let Some(error) = parser.error() {
                    tunnel.record_frame_parse_error(error.to_owned());
                }
            }
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(context)
    }
}

#[cfg(test)]
mod tests;
