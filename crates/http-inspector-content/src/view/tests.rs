use super::*;
use crate::format::NoticeLevel;

type TestResult = Result<(), String>;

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
fn decode_body_limited_and_for_view_preserve_default_preview_and_support_large_bodies() -> TestResult
{
    let media = json();
    let payload = format!(r#"{{"data":"{}"}}"#, "x".repeat(12 * 1024));

    let preview_input = BodyInput {
        bytes: payload.as_bytes(),
        encodings: &[],
        media_type: media.as_ref(),
        capture: BodyCapture::Whole,
    };
    let preview = decode_body(&preview_input)?;
    assert_eq!(preview.text.len(), 8 * 1024);
    assert_eq!(
        preview.notices,
        vec![Notice::info("first 8 KiB of retained bytes")]
    );

    let full = decode_body_limited(&preview_input, VIEW_BODY_LIMIT_BYTES)?;
    assert_eq!(full.text, payload);
    assert_eq!(full.notices, []);

    let view_input = ViewBodyInput {
        bytes: payload.as_bytes(),
        encodings: &[],
        media_type: media.as_ref(),
        coverage: BodyCoverage::DisplayLimit {
            limit: VIEW_BODY_LIMIT_BYTES,
        },
        limit: VIEW_BODY_LIMIT_BYTES,
    };
    let rendered = text(prepare_for_view(&view_input, ViewMode::Raw))?;
    assert_eq!(rendered.format, BodyFormat::Json);
    assert_eq!(rendered.styled.text(), payload);
    assert_eq!(
        rendered.notices,
        vec![Notice::warning(
            "Showing the first 64 MiB; the body is larger"
        )]
    );
    Ok(())
}
