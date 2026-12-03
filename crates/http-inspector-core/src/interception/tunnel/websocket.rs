//! Incremental, bounded observation of WebSocket wire frames.

use http::HeaderMap;
use http_inspector_exchange::capture::BODY_PREVIEW_BYTES;
use http_inspector_exchange::{FrameDirection, FrameKind, WebSocketFrame};

pub(in crate::interception) fn negotiated_permessage_deflate(headers: &HeaderMap) -> bool {
    headers
        .get_all("sec-websocket-extensions")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|extension| {
            extension
                .split(';')
                .next()
                .is_some_and(|name| name.trim().eq_ignore_ascii_case("permessage-deflate"))
        })
}

struct Payload {
    kind: FrameKind,
    fin: bool,
    compressed: bool,
    length: u64,
    consumed: u64,
    mask: Option<[u8; 4]>,
    preview: Vec<u8>,
}

pub(super) struct FrameParser {
    direction: FrameDirection,
    compression: bool,
    header: [u8; 14],
    have: usize,
    payload: Option<Payload>,
    error: Option<&'static str>,
    closed: bool,
}

impl FrameParser {
    pub(super) const fn new(direction: FrameDirection, compression: bool) -> Self {
        Self {
            direction,
            compression,
            header: [0; 14],
            have: 0,
            payload: None,
            error: None,
            closed: false,
        }
    }

    pub(super) const fn error(&self) -> Option<&'static str> {
        self.error
    }

    pub(super) fn push(&mut self, mut bytes: &[u8], sink: &mut impl FnMut(WebSocketFrame)) {
        while !bytes.is_empty() && self.error.is_none() && !self.closed {
            if let Some(payload) = self.payload.as_mut() {
                let take = bytes
                    .len()
                    .min(usize::try_from(payload.length - payload.consumed).unwrap_or(usize::MAX));
                let keep = take.min(BODY_PREVIEW_BYTES - payload.preview.len());
                for (index, byte) in bytes.iter().take(keep).enumerate() {
                    let decoded = payload.mask.map_or(*byte, |mask| {
                        *byte
                            ^ mask
                                .get(((payload.consumed + index as u64) % 4) as usize)
                                .copied()
                                .unwrap_or_default()
                    });
                    payload.preview.push(decoded);
                }
                payload.consumed += take as u64;
                bytes = bytes.split_at(take).1;
                if payload.consumed == payload.length {
                    self.finish(sink);
                }
                continue;
            }

            let needed = if self.have < 2 { 2 } else { self.header_len() };
            let take = bytes.len().min(needed - self.have);
            let (chunk, rest) = bytes.split_at(take);
            for (destination, source) in self.header.iter_mut().skip(self.have).zip(chunk) {
                *destination = *source;
            }
            self.have += take;
            bytes = rest;
            if self.have == self.header_len() {
                self.start_payload(sink);
            }
        }
    }

    const fn header_len(&self) -> usize {
        let extended = match self.header[1] & 0x7f {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        2 + extended + if self.header[1] & 0x80 == 0 { 0 } else { 4 }
    }

    fn start_payload(&mut self, sink: &mut impl FnMut(WebSocketFrame)) {
        let first = self.header[0];
        let second = self.header[1];
        let kind = FrameKind::from_opcode(first & 0x0f);
        let control = first & 0x08 != 0;
        let fin = first & 0x80 != 0;
        let rsv1 = first & 0x40 != 0;
        if first & 0x30 != 0
            || (rsv1 && (!self.compression || control || kind == FrameKind::Continuation))
        {
            self.error = Some("invalid WebSocket reserved bits");
            return;
        }
        if control && (!fin || second & 0x7f > 125) {
            self.error = Some("invalid WebSocket control frame");
            return;
        }
        let masked = second & 0x80 != 0;
        if self.direction == FrameDirection::ClientToUpstream && !masked {
            self.error = Some("unmasked WebSocket client frame");
            return;
        }
        let length = match second & 0x7f {
            126 => u64::from(u16::from_be_bytes([self.header[2], self.header[3]])),
            127 => {
                let mut octets = [0; 8];
                for (destination, source) in octets.iter_mut().zip(self.header.iter().skip(2)) {
                    *destination = *source;
                }
                let value = u64::from_be_bytes(octets);
                if value & (1 << 63) != 0 {
                    self.error = Some("invalid WebSocket 64-bit length");
                    return;
                }
                value
            }
            value => u64::from(value),
        };
        let mask = (masked && self.direction == FrameDirection::ClientToUpstream).then(|| {
            let start = self.header_len() - 4;
            let mut octets = [0; 4];
            for (destination, source) in octets.iter_mut().zip(self.header.iter().skip(start)) {
                *destination = *source;
            }
            octets
        });
        self.have = 0;
        self.payload = Some(Payload {
            kind,
            fin,
            compressed: rsv1,
            length,
            consumed: 0,
            mask,
            preview: Vec::new(),
        });
        if length == 0 {
            self.finish(sink);
        }
    }

    fn finish(&mut self, sink: &mut impl FnMut(WebSocketFrame)) {
        let Some(payload) = self.payload.take() else {
            return;
        };
        sink(WebSocketFrame::new(
            self.direction,
            payload.kind,
            payload.fin,
            payload.compressed,
            payload.length,
            payload.preview,
        ));
        if payload.kind == FrameKind::Close {
            self.closed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(
        direction: FrameDirection,
        bytes: &[u8],
    ) -> (Vec<WebSocketFrame>, Option<&'static str>) {
        let mut parser = FrameParser::new(direction, false);
        let mut frames = Vec::new();
        parser.push(bytes, &mut |frame| frames.push(frame));
        (frames, parser.error())
    }

    #[test]
    fn parses_masked_and_unmasked_frames_across_arbitrary_chunks() {
        let masked = [
            0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
        ];
        let (whole, error) = parse(FrameDirection::ClientToUpstream, &masked);
        assert_eq!(error, None);
        assert_eq!(
            whole.first().map(WebSocketFrame::payload),
            Some(b"Hello".as_slice())
        );
        let mut parser = FrameParser::new(FrameDirection::ClientToUpstream, false);
        let mut split = Vec::new();
        for byte in masked {
            parser.push(&[byte], &mut |frame| split.push(frame));
        }
        assert_eq!(split, whole);
        let (server, _) = parse(
            FrameDirection::UpstreamToClient,
            b"\x81\x05Hello\x82\x03\x01\x02\x03\x88\x02\x03\xe8",
        );
        assert_eq!(
            server.iter().map(WebSocketFrame::kind).collect::<Vec<_>>(),
            [FrameKind::Text, FrameKind::Binary, FrameKind::Close]
        );
        assert_eq!(
            server.get(2).map(WebSocketFrame::payload),
            Some([3, 232].as_slice())
        );
    }

    #[test]
    fn retains_only_preview_for_extended_lengths() {
        for (marker, size) in [(126, 126), (127, BODY_PREVIEW_BYTES + 1)] {
            let mut bytes = vec![0x82, marker];
            if marker == 126 {
                bytes.extend_from_slice(&u16::try_from(size).unwrap_or_default().to_be_bytes());
            } else {
                bytes.extend_from_slice(&(size as u64).to_be_bytes());
            }
            bytes.extend(std::iter::repeat_n(42, size));
            let (frames, error) = parse(FrameDirection::UpstreamToClient, &bytes);
            assert_eq!(error, None);
            assert_eq!(
                frames.first().map(WebSocketFrame::length),
                Some(size as u64)
            );
            assert_eq!(
                frames.first().map(|frame| frame.payload().len()),
                Some(size.min(BODY_PREVIEW_BYTES))
            );
        }
    }

    #[test]
    fn rejects_malformed_frames_without_panicking_on_later_bytes() {
        for bytes in [
            b"\x88\x7e\x00\x7e".as_slice(),
            b"\x82\x7f\x80\x00\x00\x00\x00\x00\x00\x01",
        ] {
            let mut parser = FrameParser::new(FrameDirection::UpstreamToClient, false);
            parser.push(bytes, &mut |_| {});
            assert!(parser.error().is_some());
            let mut later = Vec::new();
            parser.push(b"\x81\x00", &mut |frame| later.push(frame));
            assert_eq!(later, []);
        }
    }

    #[test]
    fn recognizes_negotiated_compression_token() {
        let mut headers = HeaderMap::new();
        headers.append(
            "sec-websocket-extensions",
            http::HeaderValue::from_static("foo, permessage-deflate; client_max_window_bits"),
        );
        assert!(negotiated_permessage_deflate(&headers));
        let mut parser = FrameParser::new(FrameDirection::UpstreamToClient, true);
        let mut frames = Vec::new();
        parser.push(b"\xc1\x01x", &mut |frame| frames.push(frame));
        assert_eq!(
            frames.first().map(WebSocketFrame::is_compressed),
            Some(true)
        );
        assert_eq!(
            frames.first().map(WebSocketFrame::payload),
            Some(b"x".as_slice())
        );
    }

    #[test]
    fn records_control_frames_and_stops_parsing_after_close() {
        let (frames, error) = parse(
            FrameDirection::UpstreamToClient,
            b"\x89\x01x\x8a\x01y\x88\x02\x03\xe8\x81\x01z",
        );
        assert_eq!(error, None);
        assert_eq!(
            frames.iter().map(WebSocketFrame::kind).collect::<Vec<_>>(),
            [FrameKind::Ping, FrameKind::Pong, FrameKind::Close]
        );
        assert_eq!(
            frames.get(2).map(WebSocketFrame::payload),
            Some([3, 232].as_slice())
        );
    }

    #[test]
    fn keeps_masked_server_payload_on_the_wire() {
        let (frames, error) = parse(
            FrameDirection::UpstreamToClient,
            b"\x81\x81\x01\x02\x03\x04\x69",
        );
        assert_eq!(error, None);
        assert_eq!(
            frames.first().map(WebSocketFrame::payload),
            Some(b"i".as_slice())
        );
    }
}
