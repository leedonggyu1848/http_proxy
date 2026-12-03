//! Live observation of a CONNECT tunnel that the proxy relays without decrypting.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::websocket::{FrameLog, FrameSnapshot, WebSocketFrame};
use super::{FailureStage, lock_recovering};

#[derive(Debug)]
struct TunnelInner {
    opened: Instant,
    client_to_upstream: AtomicU64,
    upstream_to_client: AtomicU64,
    end: Mutex<Option<TunnelEnd>>,
    frames: Mutex<FrameLog>,
}

#[derive(Clone, Debug)]
struct TunnelEnd {
    at: Instant,
    state: TunnelState,
}

/// Shared, updating view of one CONNECT tunnel.
///
/// This is a read handle: only the relay that owns the tunnel writer
/// counts bytes and ends the tunnel.
///
/// ```compile_fail,E0599
/// fn close(tunnel: &http_inspector_exchange::TunnelPreview) {
///     tunnel.close();
/// }
/// ```
#[derive(Clone, Debug)]
pub struct TunnelPreview {
    inner: Arc<TunnelInner>,
}

/// Write side of one [`TunnelPreview`], owned by the relay.
#[derive(Debug)]
pub struct TunnelWriter {
    preview: TunnelPreview,
}

impl TunnelWriter {
    /// Creates a new open tunnel writer.
    #[must_use]
    pub fn new() -> Self {
        Self {
            preview: TunnelPreview {
                inner: Arc::new(TunnelInner {
                    opened: Instant::now(),
                    client_to_upstream: AtomicU64::new(0),
                    upstream_to_client: AtomicU64::new(0),
                    end: Mutex::new(None),
                    frames: Mutex::new(FrameLog::default()),
                }),
            },
        }
    }

    /// Returns a read handle that follows this writer.
    #[must_use]
    pub fn preview(&self) -> TunnelPreview {
        self.preview.clone()
    }

    /// Adds relayed client-to-upstream byte count.
    pub fn add_client_to_upstream(&self, bytes: usize) {
        add(&self.preview.inner.client_to_upstream, bytes);
    }

    /// Adds relayed upstream-to-client byte count.
    pub fn add_upstream_to_client(&self, bytes: usize) {
        add(&self.preview.inner.upstream_to_client, bytes);
    }

    /// Retains a bounded observation of a relayed WebSocket frame.
    pub fn record_frame(&self, frame: WebSocketFrame) {
        let at = self.preview.inner.opened.elapsed();
        lock_recovering(&self.preview.inner.frames).record(frame, at);
    }

    /// Stores the first frame parse error without interrupting the relay.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "parser passes an owned error message"
    )]
    pub fn record_frame_parse_error(&self, message: String) {
        lock_recovering(&self.preview.inner.frames).record_parse_error(&message);
    }

    /// Marks the tunnel cleanly closed.
    pub fn close(&self) {
        self.finish(TunnelState::Closed);
    }

    /// Marks the tunnel failed at `stage`.
    pub fn fail(&self, stage: FailureStage, message: String) {
        self.finish(TunnelState::Failed { stage, message });
    }

    /// Ends a tunnel that the proxy stopped relaying before either side finished.
    pub fn abandon(&self) {
        self.finish(TunnelState::Incomplete);
    }

    fn finish(&self, state: TunnelState) {
        let mut end = lock_recovering(&self.preview.inner.end);
        if end.is_none() {
            *end = Some(TunnelEnd {
                at: Instant::now(),
                state,
            });
        }
    }
}

impl Default for TunnelWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl TunnelPreview {
    /// Returns a bounded copy of the observed WebSocket frames.
    #[must_use]
    pub fn frames(&self) -> FrameSnapshot {
        lock_recovering(&self.inner.frames).snapshot()
    }

    /// Returns the number of observed frames, including those omitted by the limit.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        lock_recovering(&self.inner.frames).count()
    }

    /// Returns the transfer totals and state at this instant.
    #[must_use]
    pub fn snapshot(&self) -> TunnelSnapshot {
        let end = lock_recovering(&self.inner.end).clone();
        let (state, until) = end.map_or_else(
            || (TunnelState::Open, Instant::now()),
            |end| (end.state, end.at),
        );
        TunnelSnapshot {
            client_to_upstream: self.inner.client_to_upstream.load(Ordering::Relaxed),
            upstream_to_client: self.inner.upstream_to_client.load(Ordering::Relaxed),
            duration: until.saturating_duration_since(self.inner.opened),
            state,
        }
    }
}

fn add(counter: &AtomicU64, bytes: usize) {
    let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
    let _previous = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_add(bytes))
    });
}

/// Lifecycle of a CONNECT tunnel after the proxy answered `200`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TunnelState {
    /// Bytes may still flow.
    Open,
    /// Both sides finished without an error.
    Closed,
    /// The tunnel could not start or ended with an error.
    Failed {
        stage: FailureStage,
        message: String,
    },
    /// The proxy stopped while the tunnel was open.
    Incomplete,
}

impl std::fmt::Display for TunnelState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open => f.write_str("Open"),
            Self::Closed => f.write_str("Closed"),
            Self::Failed { stage, message } => write!(f, "Failed at {stage}: {message}"),
            Self::Incomplete => f.write_str("Incomplete: the proxy stopped while it was open"),
        }
    }
}

/// Immutable view of a tunnel at one instant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TunnelSnapshot {
    client_to_upstream: u64,
    upstream_to_client: u64,
    duration: Duration,
    state: TunnelState,
}

impl TunnelSnapshot {
    /// Returns bytes relayed from the client to the upstream server.
    #[must_use]
    pub const fn client_to_upstream(&self) -> u64 {
        self.client_to_upstream
    }

    /// Returns bytes relayed from the upstream server to the client.
    #[must_use]
    pub const fn upstream_to_client(&self) -> u64 {
        self.upstream_to_client
    }

    /// Returns the time since the tunnel was accepted, up to its end when it ended.
    #[must_use]
    pub const fn duration(&self) -> Duration {
        self.duration
    }

    #[must_use]
    pub const fn state(&self) -> &TunnelState {
        &self.state
    }
}

#[cfg(test)]
#[expect(
    clippy::assert_is_empty,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test fixtures assert known frame positions and required values"
)]
mod tests {
    use super::*;
    use crate::{FrameDirection, FrameKind, MAX_FRAME_PAYLOAD_BYTES, MAX_FRAMES};

    fn frame(direction: FrameDirection, kind: FrameKind, payload: Vec<u8>) -> WebSocketFrame {
        WebSocketFrame::new(direction, kind, true, false, payload.len() as u64, payload)
    }

    #[test]
    fn keeps_the_first_end_and_freezes_duration() {
        let tunnel = TunnelWriter::new();
        let view = tunnel.preview();
        tunnel.add_client_to_upstream(3);
        tunnel.add_upstream_to_client(5);
        assert_eq!(view.snapshot().state(), &TunnelState::Open);

        tunnel.close();
        tunnel.fail(FailureStage::Tunnel, "late".to_owned());
        tunnel.abandon();
        let first = view.snapshot();
        assert_eq!(first.state(), &TunnelState::Closed);
        assert_eq!(first.client_to_upstream(), 3);
        assert_eq!(first.upstream_to_client(), 5);
        assert_eq!(view.snapshot().duration(), first.duration());
    }

    #[test]
    fn formats_every_tunnel_state() {
        assert_eq!(TunnelState::Open.to_string(), "Open");
        assert_eq!(TunnelState::Closed.to_string(), "Closed");
        assert_eq!(
            TunnelState::Failed {
                stage: FailureStage::Tunnel,
                message: "reset".to_owned(),
            }
            .to_string(),
            "Failed at Tunnel relay: reset"
        );
        assert_eq!(
            TunnelState::Incomplete.to_string(),
            "Incomplete: the proxy stopped while it was open"
        );
    }

    #[test]
    fn preserves_frame_order_and_metadata() {
        let writer = TunnelWriter::new();
        let view = writer.preview();
        assert!(view.frames().frames().is_empty());
        writer.record_frame(WebSocketFrame::new(
            FrameDirection::ClientToUpstream,
            FrameKind::Text,
            false,
            true,
            5,
            b"hello".to_vec(),
        ));
        writer.record_frame(frame(
            FrameDirection::UpstreamToClient,
            FrameKind::Continuation,
            b"world".to_vec(),
        ));
        let snapshot = view.frames();
        assert_eq!(view.frame_count(), 2);
        assert_eq!(
            snapshot.frames()[0].direction(),
            FrameDirection::ClientToUpstream
        );
        assert_eq!(snapshot.frames()[0].kind(), FrameKind::Text);
        assert!(!snapshot.frames()[0].fin());
        assert!(snapshot.frames()[0].is_compressed());
        assert_eq!(snapshot.frames()[0].payload(), b"hello");
        assert_eq!(
            snapshot.frames()[1].direction(),
            FrameDirection::UpstreamToClient
        );
        assert_eq!(snapshot.frames()[1].kind(), FrameKind::Continuation);
        assert!(snapshot.frames()[1].at() >= snapshot.frames()[0].at());
    }

    #[test]
    fn retains_only_the_first_ten_thousand_frames() {
        let writer = TunnelWriter::new();
        for _ in 0..MAX_FRAMES + 2 {
            writer.record_frame(frame(
                FrameDirection::ClientToUpstream,
                FrameKind::Ping,
                vec![],
            ));
        }
        let snapshot = writer.preview().frames();
        assert_eq!(snapshot.frames().len(), MAX_FRAMES);
        assert_eq!(snapshot.omitted_frames(), 2);
        assert_eq!(writer.preview().frame_count(), MAX_FRAMES as u64 + 2);
    }

    #[test]
    fn bounds_each_payload_and_total_retained_payload() {
        let writer = TunnelWriter::new();
        for _ in 0..MAX_FRAME_PAYLOAD_BYTES / 8192 {
            writer.record_frame(frame(
                FrameDirection::ClientToUpstream,
                FrameKind::Binary,
                vec![1; 8192],
            ));
        }
        writer.record_frame(frame(
            FrameDirection::ClientToUpstream,
            FrameKind::Binary,
            vec![2; 10],
        ));
        let snapshot = writer.preview().frames();
        let last = snapshot.frames().last().unwrap();
        assert!(last.payload().is_empty());
        assert_eq!(last.length(), 10);
        assert!(last.payload_truncated());

        let writer = TunnelWriter::new();
        writer.record_frame(frame(
            FrameDirection::ClientToUpstream,
            FrameKind::Binary,
            vec![3; 8193],
        ));
        let frame = &writer.preview().frames().frames()[0].clone();
        assert_eq!(frame.payload().len(), 8192);
        assert!(frame.payload_truncated());
    }

    #[test]
    fn parses_close_code_and_reason_from_unmasked_payload() {
        let writer = TunnelWriter::new();
        for payload in [vec![], vec![0x03], vec![0x03, 0xe8, b'b', b'y', b'e']] {
            writer.record_frame(frame(
                FrameDirection::UpstreamToClient,
                FrameKind::Close,
                payload,
            ));
        }
        let snapshot = writer.preview().frames();
        assert_eq!(snapshot.frames()[0].close_code(), None);
        assert_eq!(snapshot.frames()[1].close_code(), None);
        assert_eq!(snapshot.frames()[2].close_code(), Some(1000));
        assert_eq!(snapshot.frames()[2].close_reason(), Some("bye"));
    }

    #[test]
    fn keeps_first_bounded_parse_error() {
        let writer = TunnelWriter::new();
        writer.record_frame_parse_error("x".repeat(10_000));
        writer.record_frame_parse_error("late".to_owned());
        let snapshot = writer.preview().frames();
        assert!(snapshot.parse_error().unwrap().len() <= crate::capture::ERROR_BYTES + 3);
        assert!(!snapshot.parse_error().unwrap().contains("late"));
    }
}
