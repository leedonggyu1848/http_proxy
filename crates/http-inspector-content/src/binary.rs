//! Whether a body is binary data rather than text.
//!
//! The search, the command line, and the desktop body tab share this rule,
//! so a body searched as text is also shown as text, and a body skipped as
//! binary is shown as hexadecimal.

use http_inspector_exchange::MediaType;

use crate::decode;

/// Bytes at the start of a decoded body that are checked for NUL when the
/// media type does not say whether the body is text.
pub const SNIFF_BYTES: usize = 1024;

/// Media types whose bodies are not text. SVG is an image written as XML,
/// so it counts as text.
#[must_use]
pub fn is_binary_media_type(media_type: &MediaType) -> bool {
    match media_type.kind() {
        "image" => media_type.subtype() != "svg+xml",
        "audio" | "video" | "font" => true,
        "application" => {
            let subtype = media_type.subtype();
            matches!(
                subtype,
                "octet-stream"
                    | "pdf"
                    | "zip"
                    | "gzip"
                    | "x-gzip"
                    | "zstd"
                    | "x-tar"
                    | "x-7z-compressed"
                    | "x-rar-compressed"
                    | "wasm"
                    | "protobuf"
                    | "x-protobuf"
                    | "vnd.google.protobuf"
                    | "msgpack"
                    | "x-msgpack"
                    | "cbor"
                    | "vnd.ms-fontobject"
            ) || subtype.starts_with("grpc")
        }
        _ => false,
    }
}

/// Whether the first [`SNIFF_BYTES`] of decoded body bytes contain NUL,
/// which text does not.
#[must_use]
pub fn has_binary_head(decoded: &[u8]) -> bool {
    decoded.get(..SNIFF_BYTES).unwrap_or(decoded).contains(&0)
}

/// Whether retained body `bytes` are binary.
///
/// The media type says so, or the start of the body with `Content-Encoding`
/// removed contains NUL. A body whose encoding cannot be removed is not
/// called binary, so the text view can say why it cannot be shown.
#[must_use]
pub fn is_binary_body(bytes: &[u8], encodings: &[&str], media_type: Option<&MediaType>) -> bool {
    if media_type.is_some_and(is_binary_media_type) {
        return true;
    }
    decode::decode_prefix(bytes, encodings).is_ok_and(|decoded| has_binary_head(&decoded.bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(value: &str) -> Option<MediaType> {
        MediaType::parse(value)
    }

    #[test]
    fn media_types_name_binary_formats_but_not_svg_or_text() {
        for binary in [
            "audio/mpeg",
            "video/mp4",
            "font/woff2",
            "image/png",
            "application/octet-stream",
            "application/grpc+proto",
        ] {
            assert!(
                media(binary).as_ref().is_some_and(is_binary_media_type),
                "{binary}"
            );
        }
        for text in ["image/svg+xml", "text/plain", "application/json"] {
            assert!(
                !media(text).as_ref().is_some_and(is_binary_media_type),
                "{text}"
            );
        }
    }

    #[test]
    fn sniffs_nul_only_at_the_start_of_the_body() {
        assert!(has_binary_head(b"ID3\x04\x00\x00"));
        assert!(!has_binary_head(b"plain text"));
        let late = [vec![b'a'; SNIFF_BYTES], vec![0]].concat();
        assert!(!has_binary_head(&late));
    }

    #[test]
    fn routes_declared_or_sniffed_binary_bodies_away_from_text() {
        let mp3 = b"ID3\x04\x00\x00\x00\x00\x00\x0f\xff\xfb\x90\x64";
        assert!(is_binary_body(mp3, &[], media("audio/mpeg").as_ref()));
        assert!(is_binary_body(mp3, &[], None));
        assert!(is_binary_body(
            b"\x01\x02",
            &[],
            media("application/octet-stream").as_ref()
        ));
        assert!(!is_binary_body(
            b"{\"a\":1}",
            &[],
            media("application/json").as_ref()
        ));
        assert!(!is_binary_body(b"\x00", &["unknown"], None));
    }
}
