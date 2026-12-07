use std::error::Error;

use eframe::egui;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_TYPE};
use http_inspector_app::content::hex::{self, HEX_BYTES_PER_LINE};
use http_inspector_app::content::view::{BodyCapture, BodyCoverage, VIEW_BODY_LIMIT_BYTES};
use http_inspector_app::exchange::{
    BodyLifecycle, BodySide, ExchangeBuilder, MediaType, RecordId, ResponseFixture,
    body_preview_fixture,
};
use http_inspector_app::storage::{Storage, StoreGap, ViewCoverage};

use super::loader::{HexBody, HexLoader, HexViewData, row_count_for};
use super::{BinaryBodies, BodyBytes, render_rows};
use crate::detail::body_cache::coverage_from_view;
use crate::i18n::Language;

fn body<'a>(
    side: BodySide,
    bytes: &'a [u8],
    media_type: Option<&'a MediaType>,
    capture: BodyCapture,
) -> BodyBytes<'a> {
    BodyBytes {
        record: RecordId::new(7),
        side,
        bytes,
        encodings: &[],
        media_type,
        capture,
    }
}

fn collect_drawn_text(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
    fn walk(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => {
                let raw = text.galley.text().trim();
                if raw.is_empty() {
                    return;
                }
                let rect = text.visual_bounding_rect().intersect(clip);
                if rect.width() > 1.0 && rect.height() > 1.0 {
                    out.push(raw.to_owned());
                }
            }
            egui::Shape::Vec(items) => {
                for item in items {
                    walk(item, clip, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        if clipped.clip_rect.is_positive() {
            walk(&clipped.shape, clipped.clip_rect, &mut out);
        }
    }
    out
}

#[test]
fn known_bytes_dump_as_two_hex_digits_each() {
    let bytes: Vec<u8> = (0..=0x11).collect();
    assert_eq!(
        hex::dump(&bytes),
        "00000000  00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f  |................|\n\
         00000010  10 11                                            |..|\n"
    );
}

#[test]
fn dump_line_matches_dump_for_multi_line_and_short_tail() {
    let bytes: Vec<u8> = (0_u8..=255).cycle().take(20 * 1024 + 5).collect();
    let mut joined = String::new();
    for (row, chunk) in bytes.chunks(HEX_BYTES_PER_LINE).enumerate() {
        joined.push_str(&hex::dump_line(row * HEX_BYTES_PER_LINE, chunk));
        joined.push('\n');
    }
    assert_eq!(joined, hex::dump(&bytes));
    assert_eq!(row_count_for(bytes.len()), 1281);
}

#[test]
fn classifies_mp3_and_sniffed_bodies_once_per_retained_length() {
    let mp3 = MediaType::parse("audio/mpeg");
    let json = MediaType::parse("application/json");
    let mut bodies = BinaryBodies::default();
    let frame = b"\xff\xfb\x90\x64\x00\x00";
    assert!(bodies.is_binary(&body(
        BodySide::Response,
        frame,
        mp3.as_ref(),
        BodyCapture::Whole
    )));
    assert!(!bodies.is_binary(&body(
        BodySide::Request,
        b"{}",
        json.as_ref(),
        BodyCapture::Whole
    )));
    assert!(bodies.is_binary(&body(
        BodySide::Response,
        frame,
        mp3.as_ref(),
        BodyCapture::Whole
    )));
    assert_eq!(bodies.sniffs, 2);
    assert!(bodies.is_binary(&body(
        BodySide::Response,
        b"ID3\x04\x00",
        None,
        BodyCapture::Streaming
    )));
    assert_eq!(bodies.sniffs, 3);
}

#[test]
fn coverage_notices_match_text_view_in_english_and_korean() {
    let cases = [
        (ViewCoverage::Whole, None, None),
        (
            ViewCoverage::Receiving,
            Some("Still receiving; showing what arrived"),
            Some("수신 중이며 지금까지 도착한 내용 표시"),
        ),
        (
            ViewCoverage::Ended,
            Some("Ended early; showing what arrived"),
            Some("중간에 종료되어 지금까지 도착한 내용 표시"),
        ),
        (
            ViewCoverage::Gap(StoreGap::SessionLimit),
            Some("Showing what the body store kept: the body store reached its session limit"),
            Some("본문 저장소에 보관된 부분만 표시: 본문 저장소가 세션 한도에 도달했습니다"),
        ),
        (
            ViewCoverage::TooLarge,
            Some("Showing the first 64 MiB; the body is larger"),
            Some("표시 상한으로 처음 64 MiB만 표시"),
        ),
        (
            ViewCoverage::PreviewOnly,
            Some("Showing the first 8 KiB captured"),
            Some("캡처된 처음 8 KiB 표시"),
        ),
    ];

    for (raw, expected_en, expected_ko) in cases {
        let view = HexViewData {
            bytes: b"\x00\x01",
            loading: false,
            coverage: coverage_from_view(raw, VIEW_BODY_LIMIT_BYTES),
            encoded: false,
        };
        assert_eq!(view.notice(Language::English).as_deref(), expected_en);
        assert_eq!(view.notice(Language::Korean).as_deref(), expected_ko);
    }
}

#[test]
fn truncated_interrupted_and_cancelled_previews_use_the_text_view_notice()
-> Result<(), Box<dyn Error>> {
    for lifecycle in [BodyLifecycle::Interrupted, BodyLifecycle::Cancelled] {
        let preview = body_preview_fixture(&[0xaa; 32], Some(8), lifecycle);
        let snapshot = preview.snapshot().ok_or("fixture has no retained bytes")?;
        let coverage = super::loader::fallback_coverage(&snapshot);
        assert_eq!(coverage, BodyCoverage::PreviewOnly);
        let view = HexViewData {
            bytes: snapshot.bytes(),
            loading: false,
            coverage,
            encoded: false,
        };
        assert_eq!(
            view.notice(Language::English).as_deref(),
            Some("Showing the first 8 KiB captured")
        );
        assert_eq!(
            view.notice(Language::Korean).as_deref(),
            Some("캡처된 처음 8 KiB 표시")
        );
    }
    Ok(())
}

#[test]
#[allow(clippy::too_many_lines, reason = "one scenario per lifecycle")]
fn loader_uses_preview_without_background_io_for_streaming_small_and_unavailable_store()
-> Result<(), Box<dyn Error>> {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir()?;
    let store = Storage::at(dir.path(), 16, 0);
    let unavailable = Storage::unavailable();
    let mut loader = HexLoader::default();

    let small = ExchangeBuilder::http(Method::GET, "http://fixture.test/small.bin")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(
                CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            )
            .body(vec![0_u8, 1, 2, 3], BodyLifecycle::Complete),
    )?;
    let small_snap = match small.outcome() {
        http_inspector_app::exchange::Outcome::Response(resp) => {
            resp.body().snapshot().ok_or("missing small snapshot")?
        }
        _ => return Err("expected response".into()),
    };
    let body = HexBody {
        record: &small,
        side: BodySide::Response,
        snapshot: &small_snap,
        storage: &store,
        encoded: false,
    };
    let view = loader.resolve(&ctx, &body);
    assert!(!view.loading);
    assert_eq!(view.bytes, &[0, 1, 2, 3]);
    assert_eq!(view.coverage, BodyCoverage::Whole);
    assert_eq!(view.row_count(), 1);
    assert_eq!(loader.loads_started, 0);

    let streaming = ExchangeBuilder::http(Method::GET, "http://fixture.test/stream.bin")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(
                CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            )
            .body(vec![0_u8; 10 * 1024], BodyLifecycle::Streaming),
    )?;
    let streaming_snap = match streaming.outcome() {
        http_inspector_app::exchange::Outcome::Response(resp) => {
            resp.body().snapshot().ok_or("missing streaming snapshot")?
        }
        _ => return Err("expected response".into()),
    };
    let body = HexBody {
        record: &streaming,
        side: BodySide::Response,
        snapshot: &streaming_snap,
        storage: &store,
        encoded: false,
    };
    let view = loader.resolve(&ctx, &body);
    assert!(!view.loading);
    assert_eq!(view.coverage, BodyCoverage::PreviewOnly);
    assert_eq!(loader.loads_started, 0);

    let large_no_store = ExchangeBuilder::http(Method::GET, "http://fixture.test/no-store.bin")?
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(
                    CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                )
                .body(vec![0xaa_u8; 16 * 1024], BodyLifecycle::Complete),
        )?;
    let large_snap = match large_no_store.outcome() {
        http_inspector_app::exchange::Outcome::Response(resp) => {
            resp.body().snapshot().ok_or("missing large snapshot")?
        }
        _ => return Err("expected response".into()),
    };
    let body = HexBody {
        record: &large_no_store,
        side: BodySide::Response,
        snapshot: &large_snap,
        storage: &unavailable,
        encoded: true,
    };
    let view = loader.resolve(&ctx, &body);
    assert!(!view.loading);
    assert_eq!(view.coverage, BodyCoverage::PreviewOnly);
    assert!(view.encoded);
    assert_eq!(loader.loads_started, 0);

    // Override limit clips even an in-memory complete snapshot and marks DisplayLimit.
    loader.limit = 2;
    let body = HexBody {
        record: &small,
        side: BodySide::Response,
        snapshot: &small_snap,
        storage: &store,
        encoded: false,
    };
    let view = loader.resolve(&ctx, &body);
    assert_eq!(view.bytes, &[0, 1]);
    assert_eq!(view.coverage, BodyCoverage::DisplayLimit { limit: 2 });
    assert!(!loader.holds_loaded_bytes());
    Ok(())
}

#[test]
fn virtualized_rows_draw_last_row_offset_for_20kib_and_64mib() {
    let run_scroll_check = |bytes: &[u8], expected_last_offset: &str| {
        let ctx = egui::Context::default();
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(720.0, 560.0));
        let mut rendered_top = 0;
        let mut top_out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    rendered_top = render_rows(ui, bytes, "test-hex-rows");
                });
            },
        );
        let top_text = collect_drawn_text(&top_out.shapes);
        top_out.textures_delta.clear();
        assert!(
            top_text.iter().any(|line| line.starts_with("00000000")),
            "first row offset missing at top: {top_text:?}"
        );
        assert!(
            rendered_top < 45,
            "expected virtualized row count at top, rendered {rendered_top}"
        );

        let mut rendered_bottom = 0;
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -100_000_000.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        };
        let mut bottom_text = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(viewport),
                    events: vec![
                        egui::Event::PointerMoved(egui::pos2(200.0, 200.0)),
                        wheel.clone(),
                    ],
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        rendered_bottom = render_rows(ui, bytes, "test-hex-rows");
                    });
                },
            );
            bottom_text = collect_drawn_text(&out.shapes);
            out.textures_delta.clear();
        }
        assert!(
            bottom_text
                .iter()
                .any(|line| line.starts_with(expected_last_offset)),
            "expected last row offset {expected_last_offset} at bottom, got: {bottom_text:?}"
        );
        assert!(
            rendered_bottom < 45,
            "expected virtualized row count at bottom, rendered {rendered_bottom}"
        );
    };

    let mut twenty_kib = vec![0x5a_u8; 20 * 1024];
    if let Some(tail) = twenty_kib.get_mut(20 * 1024 - 16..) {
        tail.copy_from_slice(b"HEX_END_20KIB!\0\x7f");
    }
    run_scroll_check(&twenty_kib, "00004ff0");

    let sixty_four_mib = vec![0x00_u8; VIEW_BODY_LIMIT_BYTES];
    run_scroll_check(&sixty_four_mib, "03fffff0");
}
