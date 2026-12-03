//! Bounded, in-memory observations of WebSocket frames in an upgraded tunnel.

use std::time::Duration;

use crate::capture::{BODY_PREVIEW_BYTES, ERROR_BYTES, bounded_text};

/// Maximum number of frames retained per connection.
pub const MAX_FRAMES: usize = 10_000;
/// Maximum combined payload bytes retained per connection.
pub const MAX_FRAME_PAYLOAD_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameDirection {
    ClientToUpstream,
    UpstreamToClient,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameKind {
    Continuation,
    Text,
    Binary,
    Close,
    Ping,
    Pong,
    Reserved(u8),
}

impl FrameKind {
    #[must_use]
    pub const fn from_opcode(opcode: u8) -> Self {
        match opcode {
            0x0 => Self::Continuation,
            0x1 => Self::Text,
            0x2 => Self::Binary,
            0x8 => Self::Close,
            0x9 => Self::Ping,
            0xa => Self::Pong,
            other => Self::Reserved(other),
        }
    }

    #[must_use]
    pub const fn opcode(self) -> u8 {
        match self {
            Self::Continuation => 0x0,
            Self::Text => 0x1,
            Self::Binary => 0x2,
            Self::Close => 0x8,
            Self::Ping => 0x9,
            Self::Pong => 0xa,
            Self::Reserved(opcode) => opcode,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CloseFrame {
    code: Option<u16>,
    reason: Option<String>,
}

/// One wire frame. `payload` contains unmasked bytes, without message reassembly.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WebSocketFrame {
    direction: FrameDirection,
    kind: FrameKind,
    fin: bool,
    compressed: bool,
    length: u64,
    payload: Vec<u8>,
    payload_truncated: bool,
    at: Duration,
    close: Option<CloseFrame>,
}

impl WebSocketFrame {
    #[must_use]
    pub const fn new(
        direction: FrameDirection,
        kind: FrameKind,
        fin: bool,
        compressed: bool,
        length: u64,
        payload: Vec<u8>,
    ) -> Self {
        Self {
            direction,
            kind,
            fin,
            compressed,
            length,
            payload,
            payload_truncated: false,
            at: Duration::ZERO,
            close: None,
        }
    }

    #[must_use]
    pub const fn direction(&self) -> FrameDirection {
        self.direction
    }
    #[must_use]
    pub const fn kind(&self) -> FrameKind {
        self.kind
    }
    #[must_use]
    pub const fn fin(&self) -> bool {
        self.fin
    }
    #[must_use]
    pub const fn is_compressed(&self) -> bool {
        self.compressed
    }
    #[must_use]
    pub const fn length(&self) -> u64 {
        self.length
    }
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
    #[must_use]
    pub const fn payload_truncated(&self) -> bool {
        self.payload_truncated
    }
    #[must_use]
    pub const fn at(&self) -> Duration {
        self.at
    }
    #[must_use]
    pub fn close_code(&self) -> Option<u16> {
        self.close.as_ref().and_then(|close| close.code)
    }
    #[must_use]
    pub fn close_reason(&self) -> Option<&str> {
        self.close
            .as_ref()
            .and_then(|close| close.reason.as_deref())
    }

    fn prepare(&mut self, at: Duration, remaining: usize) -> usize {
        self.at = at;
        if self.kind == FrameKind::Close {
            let code = self.payload.get(..2).and_then(|bytes| {
                let bytes: [u8; 2] = bytes.try_into().ok()?;
                Some(u16::from_be_bytes(bytes))
            });
            let reason = self
                .payload
                .get(2..)
                .filter(|bytes| !bytes.is_empty())
                .map(|bytes| bounded_text(&String::from_utf8_lossy(bytes), ERROR_BYTES));
            self.close = Some(CloseFrame { code, reason });
        }
        let retained = self.payload.len().min(BODY_PREVIEW_BYTES).min(remaining);
        self.payload.truncate(retained);
        self.payload_truncated = u64::try_from(retained).unwrap_or(u64::MAX) < self.length;
        retained
    }
}

/// A stable copy of the frames observed so far.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrameSnapshot {
    frames: Vec<WebSocketFrame>,
    omitted_frames: u64,
    parse_error: Option<String>,
}

impl FrameSnapshot {
    #[must_use]
    pub fn frames(&self) -> &[WebSocketFrame] {
        &self.frames
    }
    #[must_use]
    pub const fn omitted_frames(&self) -> u64 {
        self.omitted_frames
    }
    #[must_use]
    pub fn parse_error(&self) -> Option<&str> {
        self.parse_error.as_deref()
    }
}

#[derive(Debug, Default)]
pub(super) struct FrameLog {
    frames: Vec<WebSocketFrame>,
    payload_bytes: usize,
    omitted_frames: u64,
    parse_error: Option<String>,
}

impl FrameLog {
    pub(super) fn record(&mut self, mut frame: WebSocketFrame, at: Duration) {
        if self.frames.len() == MAX_FRAMES {
            self.omitted_frames = self.omitted_frames.saturating_add(1);
            return;
        }
        self.payload_bytes += frame.prepare(at, MAX_FRAME_PAYLOAD_BYTES - self.payload_bytes);
        self.frames.push(frame);
    }

    pub(super) fn record_parse_error(&mut self, message: &str) {
        if self.parse_error.is_none() {
            self.parse_error = Some(bounded_text(message, ERROR_BYTES));
        }
    }

    pub(super) fn snapshot(&self) -> FrameSnapshot {
        FrameSnapshot {
            frames: self.frames.clone(),
            omitted_frames: self.omitted_frames,
            parse_error: self.parse_error.clone(),
        }
    }

    pub(super) fn count(&self) -> u64 {
        u64::try_from(self.frames.len())
            .unwrap_or(u64::MAX)
            .saturating_add(self.omitted_frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_opcode_round_trips() {
        for opcode in 0..=15 {
            assert_eq!(FrameKind::from_opcode(opcode).opcode(), opcode);
        }
    }
}
