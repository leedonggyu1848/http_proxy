use super::fixtures::{media, partial_capture, source};
use super::*;
use http_inspector_app::content::format::NoticeLevel;

fn notices(update: Option<BodyUpdate>) -> Vec<Notice> {
    match update.map(|update| update.content) {
        Some(PreparedBody::Text { notices, .. } | PreparedBody::Tree { notices, .. }) => notices,
        _ => Vec::new(),
    }
}

#[test]
fn rebuilds_for_view_inputs_and_resets_selection_on_record_or_mode_change()
-> Result<(), http_inspector_app::analysis::search::MatcherError> {
    use http_inspector_app::analysis::search::{MatchOptions, Matcher, SearchScope};

    let mut cache = BodyCache::default();
    let body = source(1, b"abc");
    let query = Query {
        generation: 1,
        terms: http_inspector_app::analysis::search::TextTerms::single(Matcher::new(
            "abc",
            MatchOptions::default(),
        )?),
        scope: SearchScope::All,
    };
    let longer = BodySource {
        bytes: b"abcd",
        ..body
    };
    let partial = BodySource {
        capture: Capture::Streaming,
        ..longer
    };
    let searching = BodySource {
        search: Some(&query),
        ..partial
    };
    let other_record = BodySource {
        record: 2,
        ..searching
    };
    for (source, mode, style, reset) in [
        (&body, ViewMode::Pretty, 1, Some(false)),
        (&body, ViewMode::Pretty, 1, None),
        (&longer, ViewMode::Pretty, 1, Some(false)),
        (&partial, ViewMode::Pretty, 1, Some(false)),
        (&searching, ViewMode::Pretty, 1, Some(false)),
        (&searching, ViewMode::Pretty, 2, Some(false)),
        (&searching, ViewMode::Raw, 2, Some(true)),
        (&other_record, ViewMode::Raw, 2, Some(true)),
    ] {
        assert_eq!(
            cache
                .update(source, mode, &style, Language::English)
                .map(|update| update.reset_selection),
            reset
        );
    }
    Ok(())
}

#[test]
fn complete_compressed_css_uses_decoder_notice_without_incomplete_warning()
-> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;

    let text = format!("{}{}", "a{color:red}".repeat(600), " ".repeat(2000));
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(text.as_bytes())?;
    let compressed = encoder.finish()?;
    let css = BodySource {
        media_type: media("text/css"),
        encodings: &["gzip"],
        ..source(1, &compressed)
    };
    let mut cache = BodyCache::<()>::default();
    let Some(BodyUpdate {
        content: PreparedBody::Text {
            notices, styled, ..
        },
        ..
    }) = cache.update(&css, ViewMode::Pretty, &(), Language::English)
    else {
        return Err("expected prepared CSS content".into());
    };
    assert_eq!(
        notices,
        [Notice::info(
            "Content-Encoding: gzip · first 8 KiB of decoded bytes"
        )]
    );
    assert!(styled.text().contains("color:red"));
    Ok(())
}

#[test]
fn pretty_shows_indented_text_and_raw_the_original() {
    let mut cache = BodyCache::<()>::default();
    let body = br#"{"a":true}"#;
    let shown = |update: Option<BodyUpdate>| match update.map(|update| update.content) {
        Some(PreparedBody::Text { styled, .. }) => styled.text().to_owned(),
        _ => String::new(),
    };
    let body = source(1, body);
    assert_eq!(
        shown(cache.update(&body, ViewMode::Pretty, &(), Language::English)),
        "{\n  \"a\": true\n}"
    );
    assert_eq!(
        shown(cache.update(&body, ViewMode::Raw, &(), Language::English)).as_bytes(),
        body.bytes
    );
}

#[test]
fn tree_mode_builds_an_xml_tree_and_falls_back_for_other_formats() {
    let mut cache = BodyCache::<()>::default();
    let xml = BodySource {
        media_type: media("application/rss+xml"),
        ..source(1, b"<rss><channel><title>A</title></channel></rss>")
    };
    assert!(matches!(
        cache.update(&xml, ViewMode::Tree, &(), Language::English),
        Some(BodyUpdate {
            content: PreparedBody::Tree { .. },
            ..
        })
    ));
    let text = BodySource {
        media_type: media("text/plain"),
        ..source(2, b"plain text")
    };
    let fallback = match cache
        .update(&text, ViewMode::Tree, &(), Language::English)
        .map(|update| update.content)
    {
        Some(PreparedBody::Text {
            notices, styled, ..
        }) => Some((notices, styled.text().to_owned())),
        _ => None,
    };
    assert_eq!(
        fallback,
        Some((
            vec![Notice::warning(
                "Tree view is not available for Text; showing Pretty."
            )],
            "plain text".to_owned()
        ))
    );
}

#[test]
fn every_format_shows_the_same_partial_capture_notice() {
    for (content_type, body) in [
        ("application/json", &br#"{"a":[1,"#[..]),
        ("text/css", b"a{color:red}"),
        ("application/javascript", b"a();"),
        ("text/html", b"<p>a</p>"),
        ("application/xml", b"<a><b>1</b></a>"),
        ("application/x-www-form-urlencoded", b"a=1"),
        ("text/plain", b"plain"),
    ] {
        for mode in ViewMode::ALL {
            let mut cache = BodyCache::<()>::default();
            let partial = BodySource {
                media_type: media(content_type),
                capture: Capture::Truncated,
                ..source(1, body)
            };
            let shown = notices(cache.update(&partial, mode, &(), Language::English));
            assert_eq!(
                shown
                    .iter()
                    .filter(|notice| **notice == partial_capture())
                    .count(),
                1,
                "{content_type} {mode:?}: {shown:?}"
            );
            let whole = BodySource {
                capture: Capture::Whole,
                ..partial
            };
            assert!(
                !notices(cache.update(&whole, mode, &(), Language::English))
                    .contains(&partial_capture()),
                "{content_type} {mode:?}"
            );
        }
    }
}

#[test]
fn lists_notices_in_display_order() {
    let mut cache = BodyCache::<()>::default();
    let script = BodySource {
        media_type: media("application/javascript"),
        capture: Capture::Truncated,
        ..source(1, b"f(\"unfinished")
    };
    let shown = notices(cache.update(&script, ViewMode::Tree, &(), Language::English));
    let levels: Vec<_> = shown.iter().map(|notice| notice.level).collect();
    assert_eq!(levels, [NoticeLevel::Warning; 3], "{shown:?}");
    assert_eq!(shown.first(), Some(&partial_capture()));
    assert_eq!(
        shown.get(1),
        Some(&Notice::warning(
            "Tree view is not available for JavaScript; showing Pretty."
        ))
    );
    assert!(
        shown
            .get(2)
            .is_some_and(|notice| notice.text.contains("unfinished string"))
    );

    let xml = BodySource {
        media_type: media("application/xml"),
        capture: Capture::Truncated,
        ..source(2, b"<a><b>1</b>")
    };
    let update = cache.update(&xml, ViewMode::Tree, &(), Language::English);
    assert!(matches!(
        update.as_ref(),
        Some(BodyUpdate {
            content: PreparedBody::Tree { .. },
            ..
        })
    ));
    let shown = notices(update);
    assert_eq!(shown.first(), Some(&partial_capture()));
    assert!(
        shown
            .get(1)
            .is_some_and(|notice| notice.text.starts_with("XML is incomplete")),
        "{shown:?}"
    );
}

#[test]
fn names_why_the_view_ends_early() {
    let mut cache = BodyCache::<()>::default();
    for (record, capture, expected) in [
        (1, Capture::Whole, None),
        (2, Capture::Truncated, Some(partial_capture())),
        (
            3,
            Capture::Streaming,
            Some(Notice::warning("Still receiving; showing what arrived")),
        ),
        (
            4,
            Capture::Ended,
            Some(Notice::warning("Ended early; showing what arrived")),
        ),
    ] {
        let body = BodySource {
            capture,
            ..source(record, br#"{"a":1}"#)
        };
        assert_eq!(
            notices(cache.update(&body, ViewMode::Pretty, &(), Language::English)),
            expected.into_iter().collect::<Vec<_>>(),
            "{capture:?}"
        );
    }
}

#[test]
fn localizes_tree_fallback_format_errors_in_korean() {
    let mut cache = BodyCache::<()>::default();
    let trailing = source(10, br#"{"a":1} {"b":2}"#);
    let shown = notices(cache.update(&trailing, ViewMode::Tree, &(), Language::Korean));
    assert!(
        shown.iter().any(|notice| {
            notice
                .text
                .contains("서식 보기로 표시: 트리를 읽을 수 없습니다")
                && notice
                    .text
                    .contains("JSON 값 뒤에 예상치 못한 데이터가 있습니다")
        }),
        "{shown:?}"
    );

    let unexpected = source(11, br#"{"a":1} trailing"#);
    let unexpected_shown =
        notices(cache.update(&unexpected, ViewMode::Tree, &(), Language::Korean));
    assert!(
        unexpected_shown.iter().any(|notice| {
            notice
                .text
                .contains("서식 보기로 표시: 트리를 읽을 수 없습니다")
                && notice
                    .text
                    .contains("8바이트에서 예상치 못한 토큰 \"trailing\"")
        }),
        "{unexpected_shown:?}"
    );

    let xml_empty = BodySource {
        media_type: media("application/xml"),
        ..source(12, b"plain text without tags")
    };
    let xml_shown = notices(cache.update(&xml_empty, ViewMode::Tree, &(), Language::Korean));
    assert!(
        xml_shown.iter().any(|notice| {
            notice
                .text
                .contains("서식 보기로 표시: 트리를 읽을 수 없습니다")
                && notice.text.contains("요소를 찾을 수 없습니다")
        }),
        "{xml_shown:?}"
    );
}

#[test]
fn localizes_capture_notices_in_korean() {
    let mut cache = BodyCache::<()>::default();
    for (record, capture, expected) in [
        (20, Capture::Truncated, "캡처된 처음 8 KiB 표시"),
        (
            21,
            Capture::Streaming,
            "수신 중이며 지금까지 도착한 내용 표시",
        ),
        (
            22,
            Capture::Ended,
            "중간에 종료되어 지금까지 도착한 내용 표시",
        ),
    ] {
        let body = BodySource {
            capture,
            ..source(record, br#"{"a":1}"#)
        };
        assert_eq!(
            notices(cache.update(&body, ViewMode::Pretty, &(), Language::Korean)),
            vec![Notice::warning(expected)],
            "{capture:?}"
        );
    }
}

fn as_shared(content: PreparedBody) -> Result<view::BodyView, String> {
    Ok(match content {
        PreparedBody::Unavailable(message) => view::BodyView::Unavailable(message),
        PreparedBody::Text {
            format,
            notices,
            styled,
        } => view::BodyView::Text(view::TextView {
            format,
            notices,
            styled,
        }),
        PreparedBody::Tree {
            format,
            notices,
            model,
        } => view::BodyView::Tree {
            format,
            notices,
            model: Arc::try_unwrap(model).map_err(|_| "the tree is still shared")?,
        },
    })
}

/// The body tab shows the same text and notices as the shared
/// [`view::prepare`] used by the command line.
#[test]
fn body_tab_matches_the_shared_body_view() -> Result<(), String> {
    let fixtures: [(&[u8], &[&str], &str, Capture); 6] = [
        (
            br#"{"items":[{"id":7,"name":"a"}]}"#,
            &[],
            "application/json",
            Capture::Whole,
        ),
        (
            br#"{"items":[1,"#,
            &[],
            "application/json",
            Capture::Streaming,
        ),
        (
            b"<rss><channel><item>x</item></channel></rss>",
            &[],
            "application/xml",
            Capture::Whole,
        ),
        (
            b"a=1&b=two%20words",
            &[],
            "application/x-www-form-urlencoded",
            Capture::Truncated,
        ),
        (b"plain text body", &[], "text/plain", Capture::Ended),
        (b"abc", &["compress"], "text/plain", Capture::Whole),
    ];
    for (record, (bytes, encodings, media_type, capture)) in (1..).zip(fixtures) {
        for mode in ViewMode::ALL {
            let source = BodySource {
                record,
                side: BodySide::Response,
                bytes,
                encodings,
                media_type: media(media_type),
                capture,
                search: None,
            };
            let mut cache = BodyCache::<()>::default();
            let update = cache
                .update(&source, mode, &(), Language::English)
                .ok_or("the first update always builds")?;
            drop(cache);
            let shown = as_shared(update.content)?;
            let shared = view::prepare(&source.input(), mode);
            assert_eq!(
                format!("{shown:?}"),
                format!("{shared:?}"),
                "{media_type} {mode:?}"
            );
        }
    }
    Ok(())
}
