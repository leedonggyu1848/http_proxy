//! View model for the inspector's WebSocket frames tab.

use std::time::Duration;

use http_inspector_app::exchange::{
    Exchange, FrameDirection, FrameKind, Outcome, TunnelState, WebSocketFrame,
};

use crate::i18n::{Language, websocket};
use crate::text;
use crate::tone::Tone;

/// Maximum number of Unicode scalar values shown in a single-line text preview.
pub const MAX_TEXT_PREVIEW_CHARS: usize = 200;

/// Direction of a relayed WebSocket frame relative to the client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Sent,
    Received,
}

impl Direction {
    /// Converts a wire frame direction into its UI direction.
    #[must_use]
    pub const fn from_frame(direction: FrameDirection) -> Self {
        match direction {
            FrameDirection::ClientToUpstream => Self::Sent,
            FrameDirection::UpstreamToClient => Self::Received,
        }
    }

    /// Localized text label (`Sent`/`Received`, `보냄`/`받음`).
    #[must_use]
    pub const fn label(self, lang: Language) -> &'static str {
        let catalog = lang.websocket();
        match self {
            Self::Sent => catalog.sent,
            Self::Received => catalog.received,
        }
    }
}

/// Summary of one frame's payload for table display.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FrameData {
    /// Single-line UTF-8 preview with control characters escaped and length bounded.
    Text(String),
    /// Non-text binary payload; its byte size is shown in the size column.
    BinarySummary,
    /// Payload with the WebSocket compressed flag (RSV1, e.g. `permessage-deflate`).
    Compressed,
    /// Close control frame with optional status code and UTF-8 reason.
    Close {
        code: Option<u16>,
        reason: Option<String>,
    },
    /// Frame with no payload bytes.
    Empty,
}

impl FrameData {
    /// Formats the payload cell text for display in `lang`.
    #[must_use]
    pub fn display_text(&self, lang: Language) -> String {
        match self {
            Self::Text(preview) => preview.clone(),
            Self::BinarySummary => lang.websocket().binary_summary.to_owned(),
            Self::Compressed => lang.websocket().compressed.to_owned(),
            Self::Close { code, reason } => match (code, reason) {
                (Some(code), Some(reason)) => format!("{code} {reason}"),
                (Some(code), None) => code.to_string(),
                (None, Some(reason)) => reason.clone(),
                (None, None) => lang.shared().not_observed.to_owned(),
            },
            Self::Empty => lang.shared().not_observed.to_owned(),
        }
    }
}

/// One row in the WebSocket frames table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrameRow {
    /// Elapsed time since the upgrade tunnel opened, formatted as `"+1.234 s"`.
    pub time: String,
    pub direction: Direction,
    /// Protocol frame type name (`Text`, `Binary`, `Ping`, `Pong`, `Close`, etc.).
    pub kind_label: &'static str,
    /// Wire payload length formatted using the shared [`ByteSize`](http_inspector_app::exchange::ByteSize) rules.
    pub size_text: String,
    pub data: FrameData,
    /// Highlight tone: only abnormal Close status codes receive `Some(Tone::Warning)`.
    pub tone: Option<Tone>,
}

impl FrameRow {
    #[must_use]
    fn from_frame(frame: &WebSocketFrame) -> Self {
        Self {
            time: format_offset(frame.at()),
            direction: Direction::from_frame(frame.direction()),
            kind_label: frame_kind_label(frame.kind()),
            size_text: text::byte_count(frame.length()),
            data: frame_data(frame),
            tone: frame_tone(frame),
        }
    }
}

/// Snapshot of observed WebSocket frames for an upgraded exchange.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WebSocketView {
    pub rows: Vec<FrameRow>,
    pub omitted_frames: u64,
    pub parse_error: Option<String>,
    pub live: bool,
}

impl WebSocketView {
    /// Builds a WebSocket view from `record`, or returns `None` when the
    /// exchange has no upgrade tunnel (so the UI hides the WebSocket tab).
    #[must_use]
    pub fn from_exchange(record: &Exchange, lang: Language) -> Option<Self> {
        let Outcome::Response(response) = record.outcome() else {
            return None;
        };
        let upgrade = response.upgrade()?;
        let live = matches!(upgrade.snapshot().state(), TunnelState::Open);
        let snapshot = upgrade.frames();
        let rows = snapshot.frames().iter().map(FrameRow::from_frame).collect();
        let parse_error = snapshot
            .parse_error()
            .map(|error| websocket::frames_parse_error(lang, error));
        Some(Self {
            rows,
            omitted_frames: snapshot.omitted_frames(),
            parse_error,
            live,
        })
    }

    /// Localized notice when frames past the retention limit were omitted.
    #[must_use]
    pub fn omitted_notice(&self, lang: Language) -> Option<String> {
        (self.omitted_frames > 0).then(|| websocket::frames_omitted(lang, self.omitted_frames))
    }
}

fn format_offset(at: Duration) -> String {
    format!("+{:.3} s", at.as_secs_f64())
}

const fn frame_kind_label(kind: FrameKind) -> &'static str {
    match kind {
        FrameKind::Continuation => "Continuation",
        FrameKind::Text => "Text",
        FrameKind::Binary => "Binary",
        FrameKind::Close => "Close",
        FrameKind::Ping => "Ping",
        FrameKind::Pong => "Pong",
        FrameKind::Reserved(_) => "Reserved",
    }
}

fn frame_tone(frame: &WebSocketFrame) -> Option<Tone> {
    if frame.kind() != FrameKind::Close {
        return None;
    }
    match frame.close_code() {
        None | Some(1000 | 1001) => None,
        Some(_) => Some(Tone::Warning),
    }
}

fn frame_data(frame: &WebSocketFrame) -> FrameData {
    if frame.kind() == FrameKind::Close {
        return FrameData::Close {
            code: frame.close_code(),
            reason: frame.close_reason().map(|reason| {
                format_text_preview(reason.as_bytes(), false, MAX_TEXT_PREVIEW_CHARS)
            }),
        };
    }
    if frame.is_compressed() {
        return FrameData::Compressed;
    }
    if frame.length() == 0 && frame.payload().is_empty() {
        return FrameData::Empty;
    }
    match frame.kind() {
        FrameKind::Text => FrameData::Text(format_text_preview(
            frame.payload(),
            frame.payload_truncated(),
            MAX_TEXT_PREVIEW_CHARS,
        )),
        FrameKind::Ping | FrameKind::Pong => match std::str::from_utf8(frame.payload()) {
            Ok(_) => FrameData::Text(format_text_preview(
                frame.payload(),
                frame.payload_truncated(),
                MAX_TEXT_PREVIEW_CHARS,
            )),
            Err(_) => FrameData::BinarySummary,
        },
        FrameKind::Binary | FrameKind::Continuation | FrameKind::Reserved(_) => {
            FrameData::BinarySummary
        }
        FrameKind::Close => unreachable!("handled above"),
    }
}

fn format_text_preview(bytes: &[u8], payload_truncated: bool, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let decoded = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    let mut count = 0usize;
    let mut truncated = false;

    let mut push = |ch: char| -> bool {
        if count == max_chars {
            truncated = true;
            return false;
        }
        out.push(ch);
        count += 1;
        true
    };

    'outer: for ch in decoded.chars() {
        match ch {
            '\n' => {
                if !push('\\') || !push('n') {
                    break 'outer;
                }
            }
            '\r' => {
                if !push('\\') || !push('r') {
                    break 'outer;
                }
            }
            '\t' => {
                if !push('\\') || !push('t') {
                    break 'outer;
                }
            }
            c if c.is_control() => {
                for escaped in c.escape_default() {
                    if !push(escaped) {
                        break 'outer;
                    }
                }
            }
            c => {
                if !push(c) {
                    break 'outer;
                }
            }
        }
    }

    if truncated || payload_truncated {
        if count == max_chars {
            out.pop();
        }
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use http::{Method, StatusCode};
    use http_inspector_app::exchange::{
        ExchangeBuilder, FrameDirection, FrameKind, MAX_FRAMES, ResponseFixture, WebSocketFrame,
        websocket_exchange_fixture,
    };

    use super::*;

    fn view_or_err(
        record: &Exchange,
        lang: Language,
    ) -> Result<WebSocketView, Box<dyn std::error::Error>> {
        WebSocketView::from_exchange(record, lang)
            .ok_or_else(|| "upgraded exchange must produce a WebSocketView".into())
    }

    #[test]
    fn non_upgraded_exchanges_return_none() -> Result<(), Box<dyn std::error::Error>> {
        let ok = ExchangeBuilder::http(Method::GET, "http://example.test/")?
            .respond(ResponseFixture::new(StatusCode::OK))?;
        assert!(WebSocketView::from_exchange(&ok, Language::English).is_none());

        let in_flight = ExchangeBuilder::http(Method::GET, "http://example.test/")?.in_flight()?;
        assert!(WebSocketView::from_exchange(&in_flight, Language::English).is_none());
        Ok(())
    }

    #[test]
    fn maps_text_and_binary_frames() -> Result<(), Box<dyn std::error::Error>> {
        let record = websocket_exchange_fixture(
            "http://example.test/ws",
            [
                WebSocketFrame::new(
                    FrameDirection::ClientToUpstream,
                    FrameKind::Text,
                    true,
                    false,
                    12,
                    b"hi\nthere\t\x00\xff!".to_vec(),
                ),
                WebSocketFrame::new(
                    FrameDirection::UpstreamToClient,
                    FrameKind::Binary,
                    true,
                    false,
                    2048,
                    vec![0xde, 0xad, 0xbe, 0xef],
                ),
            ],
            None,
            false,
        );

        let view = view_or_err(&record, Language::English)?;
        assert!(view.live);
        assert_eq!(view.omitted_frames, 0);
        assert!(view.omitted_notice(Language::English).is_none());
        assert!(view.parse_error.is_none());
        let [text_row, binary_row] = view.rows.as_slice() else {
            return Err(format!("expected 2 rows, got {}", view.rows.len()).into());
        };

        assert_eq!(text_row.direction, Direction::Sent);
        assert_eq!(text_row.direction.label(Language::English), "Sent");
        assert_eq!(text_row.direction.label(Language::Korean), "보냄");
        assert_eq!(text_row.kind_label, "Text");
        assert_eq!(text_row.size_text, "12 B");
        assert!(text_row.time.starts_with('+'));
        assert!(text_row.time.ends_with(" s"));
        assert_eq!(
            text_row.data,
            FrameData::Text("hi\\nthere\\t\\u{0}\u{fffd}!".to_owned())
        );
        assert_eq!(text_row.tone, None);

        assert_eq!(binary_row.direction, Direction::Received);
        assert_eq!(binary_row.direction.label(Language::English), "Received");
        assert_eq!(binary_row.direction.label(Language::Korean), "받음");
        assert_eq!(binary_row.kind_label, "Binary");
        assert_eq!(binary_row.size_text, "2.0 KiB");
        assert_eq!(binary_row.data, FrameData::BinarySummary);
        assert_eq!(binary_row.tone, None);
        Ok(())
    }

    #[test]
    fn maps_compressed_and_ping_frames() -> Result<(), Box<dyn std::error::Error>> {
        let record = websocket_exchange_fixture(
            "http://example.test/ws",
            [
                WebSocketFrame::new(
                    FrameDirection::UpstreamToClient,
                    FrameKind::Text,
                    true,
                    true,
                    64,
                    vec![0x01, 0x02, 0x03],
                ),
                WebSocketFrame::new(
                    FrameDirection::ClientToUpstream,
                    FrameKind::Ping,
                    true,
                    false,
                    0,
                    Vec::new(),
                ),
            ],
            None,
            false,
        );

        let view = view_or_err(&record, Language::English)?;
        let [compressed_row, ping_row] = view.rows.as_slice() else {
            return Err(format!("expected 2 rows, got {}", view.rows.len()).into());
        };

        assert_eq!(compressed_row.kind_label, "Text");
        assert_eq!(compressed_row.data, FrameData::Compressed);
        assert_eq!(
            compressed_row.data.display_text(Language::English),
            "Compressed"
        );
        assert_eq!(compressed_row.data.display_text(Language::Korean), "압축됨");
        assert_eq!(compressed_row.tone, None);

        assert_eq!(ping_row.kind_label, "Ping");
        assert_eq!(ping_row.data, FrameData::Empty);
        assert_eq!(ping_row.data.display_text(Language::English), "—");
        assert_eq!(ping_row.tone, None);
        Ok(())
    }

    #[test]
    fn maps_close_frames_and_live_state() -> Result<(), Box<dyn std::error::Error>> {
        let mut normal_close = 1000u16.to_be_bytes().to_vec();
        normal_close.extend_from_slice(b"bye\nnow");
        let mut abnormal_close = 1008u16.to_be_bytes().to_vec();
        abnormal_close.extend_from_slice(b"policy");

        let frames = [
            WebSocketFrame::new(
                FrameDirection::ClientToUpstream,
                FrameKind::Close,
                true,
                false,
                u64::try_from(normal_close.len()).unwrap_or(0),
                normal_close,
            ),
            WebSocketFrame::new(
                FrameDirection::UpstreamToClient,
                FrameKind::Close,
                true,
                false,
                u64::try_from(abnormal_close.len()).unwrap_or(0),
                abnormal_close,
            ),
        ];

        let open_record =
            websocket_exchange_fixture("http://example.test/ws", frames.clone(), None, false);
        let view = view_or_err(&open_record, Language::English)?;
        assert!(view.live);
        let [normal_row, abnormal_row] = view.rows.as_slice() else {
            return Err(format!("expected 2 rows, got {}", view.rows.len()).into());
        };

        assert_eq!(normal_row.kind_label, "Close");
        assert_eq!(
            normal_row.data,
            FrameData::Close {
                code: Some(1000),
                reason: Some("bye\\nnow".to_owned()),
            }
        );
        assert_eq!(
            normal_row.data.display_text(Language::English),
            "1000 bye\\nnow"
        );
        assert_eq!(normal_row.tone, None);

        assert_eq!(abnormal_row.kind_label, "Close");
        assert_eq!(
            abnormal_row.data,
            FrameData::Close {
                code: Some(1008),
                reason: Some("policy".to_owned()),
            }
        );
        assert_eq!(abnormal_row.tone, Some(Tone::Warning));

        let closed_record =
            websocket_exchange_fixture("http://example.test/ws", frames, None, true);
        let closed_view = view_or_err(&closed_record, Language::English)?;
        assert!(!closed_view.live);
        Ok(())
    }

    #[test]
    fn truncates_long_text_preview_at_char_limit() -> Result<(), Box<dyn std::error::Error>> {
        let long_text = "가".repeat(MAX_TEXT_PREVIEW_CHARS + 50);
        let record = websocket_exchange_fixture(
            "http://example.test/ws",
            [WebSocketFrame::new(
                FrameDirection::ClientToUpstream,
                FrameKind::Text,
                true,
                false,
                u64::try_from(long_text.len()).unwrap_or(0),
                long_text.into_bytes(),
            )],
            None,
            false,
        );

        let view = view_or_err(&record, Language::English)?;
        let [row] = view.rows.as_slice() else {
            return Err(format!("expected 1 row, got {}", view.rows.len()).into());
        };
        let FrameData::Text(preview) = &row.data else {
            return Err("expected text frame data".into());
        };
        assert_eq!(preview.chars().count(), MAX_TEXT_PREVIEW_CHARS);
        assert!(preview.ends_with('…'));
        Ok(())
    }

    #[test]
    fn reports_omitted_frames_and_parse_error_in_both_languages()
    -> Result<(), Box<dyn std::error::Error>> {
        let empty_ping = || {
            WebSocketFrame::new(
                FrameDirection::ClientToUpstream,
                FrameKind::Ping,
                true,
                false,
                0,
                Vec::new(),
            )
        };

        let one_omitted = websocket_exchange_fixture(
            "http://example.test/ws",
            (0..=MAX_FRAMES).map(|_| empty_ping()),
            Some("unexpected opcode"),
            false,
        );
        let en = view_or_err(&one_omitted, Language::English)?;
        assert_eq!(en.rows.len(), MAX_FRAMES);
        assert_eq!(en.omitted_frames, 1);
        assert_eq!(
            en.omitted_notice(Language::English).as_deref(),
            Some("1 later frame not recorded")
        );
        assert_eq!(
            en.omitted_notice(Language::Korean).as_deref(),
            Some("이후 프레임 1개는 기록되지 않음")
        );
        assert_eq!(
            en.parse_error.as_deref(),
            Some("Frame parsing stopped: unexpected opcode")
        );

        let two_omitted = websocket_exchange_fixture(
            "http://example.test/ws",
            (0..=(MAX_FRAMES + 1)).map(|_| empty_ping()),
            Some("unexpected opcode"),
            false,
        );
        let ko = view_or_err(&two_omitted, Language::Korean)?;
        assert_eq!(ko.omitted_frames, 2);
        assert_eq!(
            ko.omitted_notice(Language::English).as_deref(),
            Some("2 later frames not recorded")
        );
        assert_eq!(
            ko.omitted_notice(Language::Korean).as_deref(),
            Some("이후 프레임 2개는 기록되지 않음")
        );
        assert_eq!(
            ko.parse_error.as_deref(),
            Some("프레임 해석 중단: unexpected opcode")
        );
        Ok(())
    }
}
