use std::error::Error;
use std::io::{Read, Write};

use super::{
    BodyText, INTERMEDIATE_BYTES, PREVIEW_BYTES, decode, decode_complete, decode_limited,
    decode_prefix, preview_encodings, read_decoded,
};

const EXPECTED: &[u8] = include_bytes!("../../../../tests/fixtures/body-preview.json");
const BROTLI: &[u8] = include_bytes!("../../../../tests/fixtures/body-preview.json.br");
const GZIP: &[u8] = include_bytes!("../../../../tests/fixtures/body-preview.json.gz");

fn ready(result: BodyText) -> Result<(String, Option<String>), String> {
    match result {
        BodyText::Ready { text, notice, .. } => Ok((text, notice)),
        BodyText::Unavailable(message) => Err(message),
    }
}

fn gzip(bytes: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes)?;
    encoder.finish()
}

#[test]
fn displays_brotli_body_as_readable_json() -> Result<(), Box<dyn Error>> {
    let (text, _) = ready(decode(BROTLI, &["br"], true))?;
    assert_eq!(text.as_bytes(), EXPECTED);
    Ok(())
}

#[test]
fn decodes_supported_browser_encodings() -> Result<(), Box<dyn Error>> {
    for (encoding, compressed) in [
        ("gzip", GZIP),
        (
            "deflate",
            include_bytes!("../../../../tests/fixtures/body-preview.json.deflate").as_slice(),
        ),
        (
            "zstd",
            include_bytes!("../../../../tests/fixtures/body-preview.json.zst").as_slice(),
        ),
    ] {
        let (text, notice) = ready(decode(compressed, &[encoding], true))?;
        assert_eq!(text.as_bytes(), EXPECTED, "{encoding}");
        assert!(notice.is_some_and(|value| value.contains("complete decoded preview")));
    }
    Ok(())
}

#[test]
fn preserves_unencoded_text_and_reverses_encoding_layers() -> Result<(), Box<dyn Error>> {
    let (text, notice) = ready(decode(EXPECTED, &[], true))?;
    assert_eq!(text.as_bytes(), EXPECTED);
    assert!(notice.is_none());
    let nested = gzip(BROTLI)?;
    for encodings in [
        &[" BR, GZip "][..],
        &["br", "gzip"][..],
        &["identity, br", "gzip"][..],
    ] {
        let (text, _) = ready(decode(&nested, encodings, true))?;
        assert_eq!(text.as_bytes(), EXPECTED);
    }
    Ok(())
}

#[test]
fn limits_expansion_and_preserves_utf8_boundaries() -> Result<(), Box<dyn Error>> {
    let original = "가".repeat(1_000_000);
    let compressed = gzip(original.as_bytes())?;
    assert!(compressed.len() < PREVIEW_BYTES);
    let (text, notice) = ready(decode(&compressed, &["gzip"], true))?;
    assert!(text.len() <= PREVIEW_BYTES);
    assert!(text.len() >= PREVIEW_BYTES - 3);
    assert!(original.starts_with(&text));
    assert!(notice.is_some_and(|value| value.contains("first 8 KiB")));
    Ok(())
}

#[test]
fn limits_intermediate_expansion_in_stacked_encodings() -> Result<(), Box<dyn Error>> {
    let mut inner = 0x184D_2A50_u32.to_le_bytes().to_vec();
    inner.extend_from_slice(&1_000_000_u32.to_le_bytes());
    inner.resize(inner.len() + 1_000_000, 0);
    inner.extend_from_slice(include_bytes!(
        "../../../../tests/fixtures/body-preview.json.zst"
    ));
    let compressed = gzip(&inner)?;
    let result = decode(&compressed, &["zstd, gzip"], true);
    assert!(matches!(result, BodyText::Unavailable(_)), "{result:?}");
    Ok(())
}

#[test]
fn rejects_zstd_windows_larger_than_http_limit() {
    let frame = [0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x88, 0x01, 0x00, 0x00];
    assert!(matches!(
        decode(&frame, &["zstd"], true),
        BodyText::Unavailable(_)
    ));
}

#[test]
fn distinguishes_partial_capture_from_invalid_complete_data() -> Result<(), Box<dyn Error>> {
    let prefix = GZIP.split_at(GZIP.len() - 4).0;
    let (text, notice) = ready(decode(prefix, &["gzip"], false))?;
    assert_eq!(text.as_bytes(), EXPECTED);
    assert!(notice.is_some_and(|value| value.contains("incomplete")));
    assert!(matches!(
        decode(prefix, &["gzip"], true),
        BodyText::Unavailable(_)
    ));
    assert!(matches!(
        decode(b"invalid gzip", &["gzip"], true),
        BodyText::Unavailable(_)
    ));
    assert!(matches!(
        decode(EXPECTED, &["unknown"], true),
        BodyText::Unavailable(_)
    ));
    assert!(matches!(
        decode(GZIP, &["gzip,gzip,gzip,gzip,gzip"], true),
        BodyText::Unavailable(_)
    ));
    Ok(())
}

#[test]
fn decode_prefix_displays_the_decoder_error_verbatim() {
    let bytes = b"invalid gzip";
    let decoder_error = flate2::read::MultiGzDecoder::new(bytes.as_slice())
        .read_to_end(&mut Vec::new())
        .err();
    assert!(decoder_error.is_some(), "invalid gzip should fail");
    let error = decode_prefix(bytes, &["gzip"]).err();
    assert_eq!(
        error.map(|error| error.to_string()),
        decoder_error.map(|error| error.to_string())
    );
}

#[test]
fn decodes_complete_bodies_within_a_limit() -> Result<(), Box<dyn Error>> {
    assert_eq!(decode_complete(GZIP, &["gzip"], EXPECTED.len())?, EXPECTED);
    assert_eq!(decode_complete(EXPECTED, &["identity"], 1)?, EXPECTED);
    assert!(matches!(
        decode_complete(GZIP, &["gzip"], EXPECTED.len() - 1),
        Err(super::DecodeError::LimitExceeded { limit }) if limit == EXPECTED.len() - 1
    ));
    assert!(matches!(
        decode_complete(GZIP.split_at(20).0, &["gzip"], 1 << 20),
        Err(super::DecodeError::Decompress { ref encodings, .. }) if encodings == &["gzip"]
    ));
    assert!(matches!(
        decode_complete(GZIP, &["compress"], 1 << 20),
        Err(super::DecodeError::UnsupportedEncoding { ref encoding }) if encoding == "compress"
    ));
    assert!(matches!(
        decode_complete(GZIP, &["gzip,gzip,gzip,gzip,gzip"], 1 << 20),
        Err(super::DecodeError::TooManyLayers)
    ));
    Ok(())
}

#[test]
fn decode_limited_allows_bodies_larger_than_preview() -> Result<(), Box<dyn Error>> {
    let body = "a".repeat(20 * 1024);
    let (text, notice) = ready(decode_limited(body.as_bytes(), &[], true, 1 << 20))?;
    assert_eq!(text.len(), body.len());
    assert!(notice.is_none());

    let (preview_text, preview_notice) = ready(decode(body.as_bytes(), &[], true))?;
    assert_eq!(preview_text.len(), PREVIEW_BYTES);
    assert_eq!(
        preview_notice.as_deref(),
        Some("first 8 KiB of retained bytes")
    );
    Ok(())
}

#[test]
fn decode_limited_cuts_gzip_at_caller_limit_and_reports_size() -> Result<(), Box<dyn Error>> {
    let original = "b".repeat(20 * 1024);
    let compressed = gzip(original.as_bytes())?;
    let limit = 16 * 1024;
    let (text, notice) = ready(decode_limited(&compressed, &["gzip"], true, limit))?;
    assert_eq!(text.len(), limit);
    assert_eq!(
        notice.as_deref(),
        Some("Content-Encoding: gzip · first 16 KiB of decoded bytes")
    );

    let (full_text, full_notice) = ready(decode_limited(&compressed, &["gzip"], true, 1 << 20))?;
    assert_eq!(full_text.len(), original.len());
    assert_eq!(
        full_notice.as_deref(),
        Some("Content-Encoding: gzip · complete decoded preview")
    );
    Ok(())
}

#[test]
fn decode_limited_scales_intermediate_bound_for_stacked_encodings() -> Result<(), Box<dyn Error>> {
    let original = "c".repeat(80 * 1024);
    let inner = gzip(original.as_bytes())?;
    let stacked = gzip(&inner)?;
    let (text, notice) = ready(decode_limited(&stacked, &["gzip, gzip"], true, 128 * 1024))?;
    assert_eq!(text.len(), original.len());
    assert!(notice.is_some_and(|value| value.contains("complete decoded preview")));
    Ok(())
}

#[test]
fn decode_limited_stops_high_compression_gzip_at_limit_plus_one() -> Result<(), Box<dyn Error>> {
    // 2 MiB of repeated ASCII compresses to a few KiB.
    let original = "z".repeat(2 * 1024 * 1024);
    let compressed = gzip(original.as_bytes())?;
    assert!(compressed.len() < 4 * 1024);

    let limit = 4 * 1024;
    let encodings = preview_encodings(&["gzip"])?;
    let (raw_decoded, error) = read_decoded(&compressed, &encodings, limit, INTERMEDIATE_BYTES)?;
    assert!(error.is_none());
    assert_eq!(raw_decoded.len(), limit + 1);

    match decode_limited(&compressed, &["gzip"], true, limit) {
        BodyText::Ready { text, notice, cut } => {
            assert!(cut);
            assert_eq!(text.len(), limit);
            assert_eq!(
                notice.as_deref(),
                Some("Content-Encoding: gzip · first 4 KiB of decoded bytes")
            );
        }
        BodyText::Unavailable(message) => return Err(message.into()),
    }
    Ok(())
}
