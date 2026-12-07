use std::io::Write;

use super::*;
use crate::format::NoticeLevel;

type TestResult = Result<(), String>;

fn gzip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(bytes)
        .and_then(|()| encoder.finish())
        .map_err(|error| error.to_string())
}

fn json() -> Option<MediaType> {
    MediaType::parse("application/json")
}

fn text(view: BodyView) -> Result<TextView, String> {
    match view {
        BodyView::Text(view) => Ok(view),
        other => Err(format!("expected text, got {other:?}")),
    }
}

#[test]
fn pretty_formats_and_reports_partial_captures() -> TestResult {
    let media = json();
    let input = BodyInput {
        bytes: br#"{"a":[1,2]}"#,
        encodings: &[],
        media_type: media.as_ref(),
        capture: BodyCapture::Streaming,
    };
    let view = text(prepare(&input, ViewMode::Pretty))?;
    assert_eq!(view.format, BodyFormat::Json);
    assert!(view.styled.text().contains('\n'));
    assert_eq!(view.notices, vec![Notice::warning(BODY_STREAMING)]);
    Ok(())
}

#[test]
fn tree_falls_back_to_pretty_with_a_reason() -> TestResult {
    let input = BodyInput {
        bytes: b"plain words",
        encodings: &[],
        media_type: None,
        capture: BodyCapture::Whole,
    };
    let view = text(prepare(&input, ViewMode::Tree))?;
    assert!(matches!(
        view.notices.as_slice(),
        [Notice { level: NoticeLevel::Warning, text }] if text.starts_with("Tree view is not available")
    ));
    Ok(())
}

#[test]
fn unsupported_encoding_is_unavailable() {
    let input = BodyInput {
        bytes: b"abc",
        encodings: &["compress"],
        media_type: None,
        capture: BodyCapture::Whole,
    };
    assert!(matches!(
        prepare(&input, ViewMode::Raw),
        BodyView::Unavailable(message) if message.contains("compress")
    ));
}

#[test]
fn checked_preview_sniffs_gzip_after_decompression() -> TestResult {
    let mut body = vec![b'a'; 1023];
    body.push(0);
    let compressed = gzip(&body)?;
    let input = BodyInput {
        bytes: &compressed,
        encodings: &["gzip"],
        media_type: None,
        capture: BodyCapture::Whole,
    };
    assert!(matches!(
        prepare_checked(&input, ViewMode::Tree),
        CheckedBodyView::Binary
    ));

    body.pop();
    body.push(b'a');
    body.push(0);
    let compressed = gzip(&body)?;
    let input = BodyInput {
        bytes: &compressed,
        ..input
    };
    assert!(matches!(
        prepare_checked(&input, ViewMode::Raw),
        CheckedBodyView::View(BodyView::Text(_))
    ));
    Ok(())
}

#[test]
fn checked_preview_keeps_gzip_errors_unavailable() -> TestResult {
    let input = BodyInput {
        bytes: b"not a gzip body",
        encodings: &["gzip"],
        media_type: None,
        capture: BodyCapture::Whole,
    };
    let BodyView::Unavailable(expected) = prepare(&input, ViewMode::Raw) else {
        return Err("expected gzip error".to_owned());
    };
    assert!(matches!(
        prepare_checked(&input, ViewMode::Raw),
        CheckedBodyView::View(BodyView::Unavailable(message)) if message == expected
    ));
    Ok(())
}

#[test]
fn checked_raw_view_uses_byte_boundary_when_utf8_crosses_sniff_limit() -> TestResult {
    let mut body = vec![b'a'; 1023];
    body.extend_from_slice("가".as_bytes());
    body.push(0);
    let input = BodyInput {
        bytes: &body,
        encodings: &[],
        media_type: None,
        capture: BodyCapture::Whole,
    };
    let CheckedBodyView::View(BodyView::Text(view)) = prepare_checked(&input, ViewMode::Raw) else {
        return Err("expected raw text when NUL is outside the first 1024 bytes".to_owned());
    };
    assert_eq!(view.styled.text().as_bytes(), body);

    let mut body = vec![b'a'; 1023];
    body.push(0);
    body.extend_from_slice("가".as_bytes());
    let input = BodyInput {
        bytes: &body,
        ..input
    };
    assert!(matches!(
        prepare_checked(&input, ViewMode::Raw),
        CheckedBodyView::Binary
    ));
    assert!(matches!(prepare(&input, ViewMode::Raw), BodyView::Text(_)));
    Ok(())
}

#[test]
fn json_trees_keep_their_paths() -> TestResult {
    let media = json();
    let input = BodyInput {
        bytes: br#"{"items":[{"id":7}]}"#,
        encodings: &[],
        media_type: media.as_ref(),
        capture: BodyCapture::Whole,
    };
    let BodyView::Tree { model, notices, .. } = prepare(&input, ViewMode::Tree) else {
        return Err("expected a tree".to_owned());
    };
    assert_eq!(notices, []);
    assert!(
        model
            .nodes()
            .iter()
            .any(|node| node.path.as_deref() == Some("$.items[0].id"))
    );
    Ok(())
}

#[test]
fn reads_the_capture_reason_from_the_snapshot() -> Result<(), &'static str> {
    use http_inspector_exchange::BodyLifecycle::{Cancelled, Complete, Interrupted, Streaming};
    for (lifecycle, limit, expected) in [
        (Complete, 3, BodyCapture::Whole),
        (Streaming, 3, BodyCapture::Streaming),
        (Interrupted, 3, BodyCapture::Ended),
        (Cancelled, 3, BodyCapture::Ended),
        (Complete, 2, BodyCapture::Truncated),
        (Streaming, 2, BodyCapture::Truncated),
        (Interrupted, 2, BodyCapture::Truncated),
    ] {
        let body = http_inspector_exchange::BodyPreviewWriter::new(limit);
        body.observe(b"abc");
        match lifecycle {
            Complete => body.complete(),
            Streaming => {}
            Interrupted => body.interrupt(),
            Cancelled => body.cancel(),
        }
        let snapshot = body.preview().snapshot().ok_or("missing snapshot")?;
        assert_eq!(BodyCapture::of(&snapshot), expected, "{snapshot:?}");
    }
    Ok(())
}

#[test]
fn view_body_limit_is_64_mib() {
    assert_eq!(VIEW_BODY_LIMIT_BYTES, 64 * 1024 * 1024);
}

#[test]
fn body_coverage_distinguishes_whole_and_partial_warning_notices() {
    assert!(BodyCoverage::Whole.is_whole());
    assert_eq!(BodyCoverage::Whole.notice(), None);

    assert_eq!(BodyCoverage::from(BodyCapture::Whole), BodyCoverage::Whole);
    assert_eq!(
        BodyCoverage::from(BodyCapture::Truncated),
        BodyCoverage::PreviewOnly
    );
    assert_eq!(
        BodyCoverage::from(BodyCapture::Streaming),
        BodyCoverage::Receiving
    );
    assert_eq!(BodyCoverage::from(BodyCapture::Ended), BodyCoverage::Ended);

    let cases = [
        (
            BodyCoverage::PreviewOnly,
            "Showing the first 8 KiB captured",
        ),
        (
            BodyCoverage::Receiving,
            "Still receiving; showing what arrived",
        ),
        (BodyCoverage::Ended, "Ended early; showing what arrived"),
        (
            BodyCoverage::StorePartial {
                reason: Some("the body store reached its session limit".to_owned()),
            },
            "Showing what the body store kept: the body store reached its session limit",
        ),
        (
            BodyCoverage::StorePartial { reason: None },
            "Showing only what the body store kept",
        ),
        (
            BodyCoverage::DisplayLimit {
                limit: VIEW_BODY_LIMIT_BYTES,
            },
            "Showing the first 64 MiB; the body is larger",
        ),
    ];

    for (coverage, expected) in cases {
        assert!(!coverage.is_whole(), "{coverage:?}");
        assert_eq!(
            coverage.notice(),
            Some(Notice::warning(expected)),
            "{coverage:?}"
        );
    }
}

#[test]
fn decode_body_limited_and_for_view_preserve_default_preview_and_warn_only_when_cut() -> TestResult
{
    let media = json();
    let payload = format!(r#"{{"data":"{}"}}"#, "x".repeat(12 * 1024));

    // Default 8 KiB preview keeps its Info notice unchanged and sets `cut`.
    let preview_input = BodyInput {
        bytes: payload.as_bytes(),
        encodings: &[],
        media_type: media.as_ref(),
        capture: BodyCapture::Whole,
    };
    let preview = decode_body(&preview_input)?;
    assert!(preview.cut);
    assert_eq!(preview.text.len(), 8 * 1024);
    assert_eq!(
        preview.notices,
        vec![Notice::info("first 8 KiB of retained bytes")]
    );

    // Within limit + Whole coverage: full text, `cut == false`, no false notice.
    let full = decode_body_limited(&preview_input, VIEW_BODY_LIMIT_BYTES)?;
    assert!(!full.cut);
    assert_eq!(full.text, payload);
    assert_eq!(full.notices, []);

    let whole_view_input = ViewBodyInput {
        bytes: payload.as_bytes(),
        encodings: &[],
        media_type: media.as_ref(),
        coverage: BodyCoverage::Whole,
        limit: VIEW_BODY_LIMIT_BYTES,
    };
    let whole_view = text(prepare_for_view(&whole_view_input, ViewMode::Raw))?;
    assert_eq!(whole_view.format, BodyFormat::Json);
    assert_eq!(whole_view.styled.text(), payload);
    assert_eq!(whole_view.notices, []);

    // Even if DisplayLimit coverage is passed, a body within the limit is not cut
    // and must not emit a false "the body is larger" warning.
    let not_cut_despite_display_limit = decode_body_for_view(&ViewBodyInput {
        bytes: payload.as_bytes(),
        encodings: &[],
        media_type: media.as_ref(),
        coverage: BodyCoverage::DisplayLimit {
            limit: VIEW_BODY_LIMIT_BYTES,
        },
        limit: VIEW_BODY_LIMIT_BYTES,
    })?;
    assert!(!not_cut_despite_display_limit.cut);
    assert_eq!(not_cut_despite_display_limit.text, payload);
    assert_eq!(not_cut_despite_display_limit.notices, []);

    // Unencoded body exceeding limit: `cut == true` and DisplayLimit Warning (not Info).
    let small_limit = 4 * 1024;
    let cut_unencoded = decode_body_for_view(&ViewBodyInput {
        bytes: payload.as_bytes(),
        encodings: &[],
        media_type: media.as_ref(),
        coverage: BodyCoverage::Whole,
        limit: small_limit,
    })?;
    assert!(cut_unencoded.cut);
    assert_eq!(cut_unencoded.text.len(), small_limit);
    assert_eq!(
        cut_unencoded.notices,
        vec![Notice::warning(
            "Showing the first 4 KiB; the body is larger"
        )]
    );
    Ok(())
}

#[test]
fn decode_body_for_view_warns_when_compressed_body_exceeds_limit() -> TestResult {
    let small_limit = 4 * 1024;
    // Compressed input is smaller than `small_limit`, but decoded output exceeds it.
    let compressed_large = gzip(&vec![b'a'; 256 * 1024])?;
    assert!(compressed_large.len() < small_limit);
    for coverage in [
        BodyCoverage::Whole,
        BodyCoverage::DisplayLimit { limit: small_limit },
    ] {
        let cut_gzip = decode_body_for_view(&ViewBodyInput {
            bytes: &compressed_large,
            encodings: &["gzip"],
            media_type: None,
            coverage,
            limit: small_limit,
        })?;
        assert!(cut_gzip.cut);
        assert_eq!(cut_gzip.text.len(), small_limit);
        assert_eq!(
            cut_gzip.notices,
            vec![
                Notice::info("Content-Encoding: gzip · first 4 KiB of decoded bytes"),
                Notice::warning("Showing the first 4 KiB; the body is larger"),
            ]
        );
    }
    Ok(())
}

#[test]
fn display_limit_coverage_honors_upstream_truncation_only_at_or_above_limit() -> TestResult {
    let limit = 4 * 1024;
    let exact = "a".repeat(limit);
    let below = "a".repeat(limit - 1);

    // Upstream store cut at `limit` (bytes.len() == limit): preserves `cut == true` and warning.
    let at_limit = decode_body_for_view(&ViewBodyInput {
        bytes: exact.as_bytes(),
        encodings: &[],
        media_type: None,
        coverage: BodyCoverage::DisplayLimit { limit },
        limit,
    })?;
    assert!(at_limit.cut);
    assert_eq!(at_limit.text.len(), limit);
    assert_eq!(
        at_limit.notices,
        vec![Notice::warning(
            "Showing the first 4 KiB; the body is larger"
        )]
    );

    // One byte under `limit` (bytes.len() == limit - 1): not cut, no false warning.
    let under_limit = decode_body_for_view(&ViewBodyInput {
        bytes: below.as_bytes(),
        encodings: &[],
        media_type: None,
        coverage: BodyCoverage::DisplayLimit { limit },
        limit,
    })?;
    assert!(!under_limit.cut);
    assert_eq!(under_limit.text.len(), limit - 1);
    assert_eq!(under_limit.notices, []);
    Ok(())
}
