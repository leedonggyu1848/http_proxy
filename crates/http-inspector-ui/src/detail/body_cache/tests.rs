use super::fixtures::{media, partial_capture, source};
use super::*;
use http_inspector_app::content::format::NoticeLevel;
use http_inspector_app::content::view::VIEW_BODY_LIMIT_BYTES;
use http_inspector_app::storage::StoreGap;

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
        ..source(1, b"abc")
    };
    let partial = BodySource {
        coverage: BodyCoverage::Receiving,
        ..BodySource {
            bytes: b"abcd",
            ..source(1, b"abc")
        }
    };
    let searching = BodySource {
        search: Some(&query),
        coverage: BodyCoverage::Receiving,
        ..BodySource {
            bytes: b"abcd",
            ..source(1, b"abc")
        }
    };
    let other_record = BodySource {
        record: 2,
        search: Some(&query),
        coverage: BodyCoverage::Receiving,
        ..BodySource {
            bytes: b"abcd",
            ..source(1, b"abc")
        }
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
fn complete_compressed_css_decodes_past_8kib_and_warns_only_when_cut()
-> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;

    let tail = ".tail-marker { color: blue; }";
    let text = format!("{}{}{tail}", "a{color:red}".repeat(600), " ".repeat(2000));
    assert!(text.len() > 8 * 1024);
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
            "Content-Encoding: gzip · complete decoded preview"
        )]
    );
    assert!(styled.text().contains(".tail-marker"));

    let limited = BodySource {
        media_type: media("text/css"),
        encodings: &["gzip"],
        limit: 8 * 1024,
        ..source(2, &compressed)
    };
    let Some(BodyUpdate {
        content: PreparedBody::Text { notices, .. },
        ..
    }) = cache.update(&limited, ViewMode::Pretty, &(), Language::English)
    else {
        return Err("expected limited CSS content".into());
    };
    assert_eq!(
        notices,
        [
            Notice::info("Content-Encoding: gzip · first 8 KiB of decoded bytes"),
            Notice::warning("Showing the first 8 KiB; the body is larger"),
        ]
    );
    Ok(())
}

#[test]
fn body_larger_than_8kib_is_not_truncated_under_view_limit()
-> Result<(), Box<dyn std::error::Error>> {
    let tail = "TAIL_TOKEN_BEYOND_8KIB";
    let payload = format!(r#"{{"pad":"{}","tail":"{tail}"}}"#, "x".repeat(12 * 1024));
    assert!(payload.len() > 8 * 1024);
    let mut cache = BodyCache::<()>::default();
    let Some(BodyUpdate {
        content: PreparedBody::Text {
            notices, styled, ..
        },
        ..
    }) = cache.update(
        &source(1, payload.as_bytes()),
        ViewMode::Pretty,
        &(),
        Language::English,
    )
    else {
        return Err("expected prepared JSON content".into());
    };
    assert!(notices.is_empty(), "{notices:?}");
    assert!(styled.text().contains(tail));
    Ok(())
}

#[test]
fn skips_pretty_and_tree_above_format_limit_with_localized_notice()
-> Result<(), Box<dyn std::error::Error>> {
    let payload = format!(
        r#"{{"pad":"{}"}}"#,
        "x".repeat(FORMAT_BODY_LIMIT_BYTES + 1024)
    );
    let mut cache = BodyCache::<()>::default();

    for mode in [ViewMode::Pretty, ViewMode::Tree] {
        let Some(BodyUpdate {
            content: PreparedBody::Text {
                notices, styled, ..
            },
            ..
        }) = cache.update(&source(1, payload.as_bytes()), mode, &(), Language::English)
        else {
            return Err(format!("expected Raw fallback for {mode:?}").into());
        };
        assert_eq!(styled.text(), payload);
        assert_eq!(
            notices,
            [Notice::info(
                "Showing raw text: body is larger than 1024 KiB."
            )]
        );
    }

    let Some(BodyUpdate {
        content: PreparedBody::Text {
            notices: ko_notices,
            ..
        },
        ..
    }) = cache.update(
        &source(1, payload.as_bytes()),
        ViewMode::Pretty,
        &(),
        Language::Korean,
    )
    else {
        return Err("expected Korean Raw fallback".into());
    };
    assert_eq!(
        ko_notices,
        [Notice::info("원문으로 표시: 본문이 1024 KiB보다 큽니다.")]
    );

    // Plain text has no Pretty formatting, so it does not emit a redundant Raw fallback notice.
    let plain = "a".repeat(FORMAT_BODY_LIMIT_BYTES + 1024);
    let text_source = BodySource {
        media_type: media("text/plain"),
        ..source(2, plain.as_bytes())
    };
    assert_eq!(
        notices(cache.update(&text_source, ViewMode::Pretty, &(), Language::English)),
        Vec::<Notice>::new()
    );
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
                coverage: BodyCoverage::PreviewOnly,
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
                media_type: media(content_type),
                coverage: BodyCoverage::Whole,
                ..source(1, body)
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
        coverage: BodyCoverage::PreviewOnly,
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
        coverage: BodyCoverage::PreviewOnly,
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
fn maps_view_coverage_variants_to_body_coverage() {
    let limit = VIEW_BODY_LIMIT_BYTES;
    assert_eq!(
        coverage_from_view(ViewCoverage::Whole, limit),
        BodyCoverage::Whole
    );
    assert_eq!(
        coverage_from_view(ViewCoverage::Receiving, limit),
        BodyCoverage::Receiving
    );
    assert_eq!(
        coverage_from_view(ViewCoverage::Ended, limit),
        BodyCoverage::Ended
    );
    assert_eq!(
        coverage_from_view(ViewCoverage::PreviewOnly, limit),
        BodyCoverage::PreviewOnly
    );
    assert_eq!(
        coverage_from_view(ViewCoverage::TooLarge, limit),
        BodyCoverage::DisplayLimit { limit }
    );
    assert_eq!(
        coverage_from_view(ViewCoverage::Gap(StoreGap::SessionLimit), limit),
        BodyCoverage::StorePartial {
            reason: Some("the body store reached its session limit".to_owned()),
        }
    );
}

#[test]
fn names_why_the_view_ends_early() {
    let mut cache = BodyCache::<()>::default();
    let small_limit = 8;
    let gap_coverage = coverage_from_view(
        ViewCoverage::Gap(StoreGap::SessionLimit),
        VIEW_BODY_LIMIT_BYTES,
    );
    for (record, bytes, coverage, limit, expected) in [
        (
            1,
            &br#"{"a":1}"#[..],
            BodyCoverage::Whole,
            VIEW_BODY_LIMIT_BYTES,
            None,
        ),
        (
            2,
            &br#"{"a":1}"#[..],
            BodyCoverage::PreviewOnly,
            VIEW_BODY_LIMIT_BYTES,
            Some(partial_capture()),
        ),
        (
            3,
            &br#"{"a":1}"#[..],
            BodyCoverage::Receiving,
            VIEW_BODY_LIMIT_BYTES,
            Some(Notice::warning("Still receiving; showing what arrived")),
        ),
        (
            4,
            &br#"{"a":1}"#[..],
            BodyCoverage::Ended,
            VIEW_BODY_LIMIT_BYTES,
            Some(Notice::warning("Ended early; showing what arrived")),
        ),
        (
            5,
            &br#"{"a":1}"#[..],
            gap_coverage,
            VIEW_BODY_LIMIT_BYTES,
            Some(Notice::warning(
                "Showing what the body store kept: the body store reached its session limit",
            )),
        ),
        (
            6,
            &br#"{"a":1}"#[..],
            BodyCoverage::StorePartial { reason: None },
            VIEW_BODY_LIMIT_BYTES,
            Some(Notice::warning("Showing only what the body store kept")),
        ),
        (
            7,
            b"12345678",
            BodyCoverage::DisplayLimit { limit: small_limit },
            small_limit,
            Some(Notice::warning("Showing the first 8 B; the body is larger")),
        ),
    ] {
        let body = BodySource {
            coverage: coverage.clone(),
            limit,
            ..source(record, bytes)
        };
        assert_eq!(
            notices(cache.update(&body, ViewMode::Raw, &(), Language::English)),
            expected.into_iter().collect::<Vec<_>>(),
            "{coverage:?}"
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
fn localizes_capture_and_store_partial_notices_in_korean() {
    let mut cache = BodyCache::<()>::default();
    let cases = [
        (20, BodyCoverage::PreviewOnly, "캡처된 처음 8 KiB 표시"),
        (
            21,
            BodyCoverage::Receiving,
            "수신 중이며 지금까지 도착한 내용 표시",
        ),
        (
            22,
            BodyCoverage::Ended,
            "중간에 종료되어 지금까지 도착한 내용 표시",
        ),
        (
            23,
            BodyCoverage::StorePartial { reason: None },
            "본문 저장소에 보관된 부분만 표시",
        ),
        (
            24,
            coverage_from_view(
                ViewCoverage::Gap(StoreGap::QueueFull),
                VIEW_BODY_LIMIT_BYTES,
            ),
            "본문 저장소에 보관된 부분만 표시: 본문 저장소 대기열이 가득 찼습니다",
        ),
        (
            25,
            coverage_from_view(
                ViewCoverage::Gap(StoreGap::SessionLimit),
                VIEW_BODY_LIMIT_BYTES,
            ),
            "본문 저장소에 보관된 부분만 표시: 본문 저장소가 세션 한도에 도달했습니다",
        ),
        (
            26,
            coverage_from_view(
                ViewCoverage::Gap(StoreGap::LowDiskSpace),
                VIEW_BODY_LIMIT_BYTES,
            ),
            "본문 저장소에 보관된 부분만 표시: 디스크 여유 공간이 최소 기준 미만입니다",
        ),
        (
            27,
            coverage_from_view(
                ViewCoverage::Gap(StoreGap::WriteFailed),
                VIEW_BODY_LIMIT_BYTES,
            ),
            "본문 저장소에 보관된 부분만 표시: 본문 저장소 쓰기에 실패했습니다",
        ),
        (
            28,
            coverage_from_view(
                ViewCoverage::Gap(StoreGap::StoreClosed),
                VIEW_BODY_LIMIT_BYTES,
            ),
            "본문 저장소에 보관된 부분만 표시: 본문 저장소가 닫혔습니다",
        ),
    ];
    for (record, coverage, expected) in cases {
        let body = BodySource {
            coverage: coverage.clone(),
            ..source(record, br#"{"a":1}"#)
        };
        assert_eq!(
            notices(cache.update(&body, ViewMode::Raw, &(), Language::Korean)),
            vec![Notice::warning(expected)],
            "{coverage:?}"
        );
    }
}

#[test]
fn localizes_display_limit_and_byte_limit_notices_in_korean() {
    assert_eq!(
        domain::localize_content_notice(
            Language::Korean,
            &view::body_view_limited(VIEW_BODY_LIMIT_BYTES),
        ),
        "표시 상한으로 처음 64 MiB만 표시"
    );
    assert_eq!(
        domain::localize_content_notice(Language::Korean, &view::body_view_limited(4 * 1024)),
        "표시 상한으로 처음 4 KiB만 표시"
    );
    assert_eq!(
        domain::localize_content_notice(Language::Korean, "first 16 KiB of retained bytes"),
        "보관된 바이트의 처음 16 KiB"
    );
    assert_eq!(
        domain::localize_content_notice(
            Language::Korean,
            "Content-Encoding: gzip · first 16 KiB of decoded bytes",
        ),
        "Content-Encoding: gzip · 디코딩된 바이트의 처음 16 KiB"
    );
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
            styled: styled.styled().clone(),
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
/// [`view::prepare_for_view`] used by the content crate.
#[test]
fn body_tab_matches_the_shared_body_view() -> Result<(), String> {
    let fixtures: [(&[u8], &[&str], &str, BodyCoverage); 7] = [
        (
            br#"{"items":[{"id":7,"name":"a"}]}"#,
            &[],
            "application/json",
            BodyCoverage::Whole,
        ),
        (
            br#"{"items":[1,"#,
            &[],
            "application/json",
            BodyCoverage::Receiving,
        ),
        (
            b"<rss><channel><item>x</item></channel></rss>",
            &[],
            "application/xml",
            BodyCoverage::Whole,
        ),
        (
            b"a=1&b=two%20words",
            &[],
            "application/x-www-form-urlencoded",
            BodyCoverage::PreviewOnly,
        ),
        (b"plain text body", &[], "text/plain", BodyCoverage::Ended),
        (
            b"stored prefix",
            &[],
            "text/plain",
            BodyCoverage::StorePartial {
                reason: Some("the body store reached its session limit".to_owned()),
            },
        ),
        (b"abc", &["compress"], "text/plain", BodyCoverage::Whole),
    ];
    for (record, (bytes, encodings, media_type, coverage)) in (1..).zip(fixtures) {
        for mode in ViewMode::ALL {
            let source = BodySource {
                record,
                side: BodySide::Response,
                bytes,
                encodings,
                media_type: media(media_type),
                coverage: coverage.clone(),
                limit: VIEW_BODY_LIMIT_BYTES,
                search: None,
            };
            let mut cache = BodyCache::<()>::default();
            let update = cache
                .update(&source, mode, &(), Language::English)
                .ok_or("the first update always builds")?;
            drop(cache);
            let shown = as_shared(update.content)?;
            let shared = view::prepare_for_view(&source.view_input(), mode);
            assert_eq!(
                format!("{shown:?}"),
                format!("{shared:?}"),
                "{media_type} {mode:?}"
            );
        }
    }
    Ok(())
}
