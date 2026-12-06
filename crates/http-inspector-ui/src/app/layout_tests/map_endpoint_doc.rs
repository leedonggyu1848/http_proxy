//! Rendered-layout tests for the Map detail pane's endpoint document:
//! header Ghost button, evidence line, parameter table, request body,
//! response status segments (including 502 click and left ticks), presence
//! omission for 100% fields, deep collapsing, narrow window, and light theme.

use std::time::Duration;

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2};
use http::header::CONTENT_TYPE;
use http::{HeaderValue, Method, StatusCode};
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url::{OriginKey, PathSegmentPattern};
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_app::exchange::{BodyLifecycle, Exchange, ExchangeBuilder, ResponseFixture};
use http_inspector_app::storage::Storage;
use http_inspector_app::test_support::{FIXTURE_HOST, FIXTURE_PORT, endpoint_doc_exchanges};
use tokio::time::timeout;

use super::support::{DrawnText, assert_no_text_overlap, render_settled, run_app_frame, test_app};
use crate::app::{InspectorApp, Layout, MainView};
use crate::i18n::{Language, LanguageSettings};
use crate::style::tokens::ThemeTokens;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn click(app: &mut InspectorApp, size: [f32; 2], pos: Pos2) {
    let mut time = app.context.input(|input| input.time);
    for events in [
        vec![Event::PointerMoved(pos)],
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Vec::new(),
    ] {
        time += 0.05;
        let _ = run_app_frame(app, size, time, events);
    }
}

fn fixture_origin() -> OriginKey {
    OriginKey::new("http", FIXTURE_HOST, Some(FIXTURE_PORT))
}

fn literal_key(segments: &[&str]) -> ViewNodeKey {
    ViewNodeKey {
        origin: fixture_origin(),
        path: segments
            .iter()
            .map(|seg| PathSegmentPattern::Literal((*seg).to_owned()))
            .collect(),
    }
}

#[expect(
    clippy::future_not_send,
    reason = "test helper runs on the current tokio::test task without spawning"
)]
async fn analyzed_app(
    exchanges: Vec<Exchange>,
    language: Language,
) -> Result<InspectorApp, Box<dyn std::error::Error>> {
    let expected = u64::try_from(exchanges.len())?;
    let context = egui::Context::default();
    let mut app = test_app(context.clone());
    let wake_context = context.clone();
    app.session.service.set_analysis(AnalysisPipeline::start(
        Storage::unavailable().body_source(),
        move || {
            wake_context.request_repaint();
        },
    ));
    for exchange in exchanges {
        let _events = app.session.service.push_record(exchange);
    }
    timeout(Duration::from_secs(5), async {
        while app.session.analysis().endpoint_schemas().version() < expected {
            let _events = app.session.service.poll();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    app.layout.main_view = MainView::Map;
    app.layout.language = LanguageSettings::fixed(language);
    app.map.panel.sub_view = super::MapSubView::Tree;
    Ok(app)
}

fn detail_items(drawn: &[DrawnText], window_width: f32) -> Vec<&DrawnText> {
    drawn
        .iter()
        .filter(|item| item.rect.left() > window_width * 0.45)
        .collect()
}

fn collect_filled_rects(
    shapes: &[egui::epaint::ClippedShape],
    out: &mut Vec<(egui::Rect, egui::Color32)>,
) {
    fn visit(shape: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
        match shape {
            egui::Shape::Rect(rect) if rect.fill != egui::Color32::TRANSPARENT => {
                out.push((rect.rect, rect.fill));
            }
            egui::Shape::Vec(items) => {
                for item in items {
                    visit(item, out);
                }
            }
            _ => {}
        }
    }
    for clipped in shapes {
        visit(&clipped.shape, out);
    }
}

fn assert_no_forbidden_copy(drawn: &[DrawnText]) {
    for forbidden in [
        "SECRET_TRACE",
        "SECRET_TOKEN",
        "SECRET_SKU",
        "request(s)",
        "(names only)",
        "(scheme names only)",
        "Evidence:",
        "쿼리 이름",
        "Query names",
    ] {
        assert!(
            drawn.iter().all(|item| !item.text.contains(forbidden)),
            "unexpected text {forbidden:?} in rendered output"
        );
    }
}

fn row_texts<'a>(detail: &[&'a DrawnText], anchor: &DrawnText) -> Vec<&'a str> {
    detail
        .iter()
        .filter(|item| (item.rect.center().y - anchor.rect.center().y).abs() < 4.0)
        .map(|item| item.text.as_str())
        .collect()
}

fn assert_korean_orders_doc(detail: &[&DrawnText]) {
    let texts: Vec<&str> = detail.iter().map(|item| item.text.as_str()).collect();
    for expected in [
        "GET /api/v1/orders",
        "요청 목록에서 보기",
        "요청 3 · 본문 샘플 3 · 값은 표시하지 않음",
        "매개변수",
        "이름",
        "위치",
        "타입",
        "출현",
        "page",
        "x-trace",
        "Authorization",
        "Bearer",
        "요청 본문",
        "없음",
        "응답",
        "200",
        "502",
        "application/json · 2",
        "필드",
        "items",
        "array",
        "[ ]",
        "object",
        "2개",
        "gift",
        "boolean",
        "note",
        "null",
        "1/2 선택 · null",
        "next",
        "string",
    ] {
        assert!(
            texts.contains(&expected),
            "missing {expected:?} in Korean detail texts: {texts:?}"
        );
    }
}

#[tokio::test]
async fn endpoint_doc_korean_presence_rules_and_502_segment_switch() -> TestResult {
    let mut app = analyzed_app(endpoint_doc_exchanges()?, Language::Korean).await?;
    app.map.panel.selected = Some(literal_key(&["api", "v1"]));

    let tall = [Layout::WINDOW[0], 1_400.0];
    let viewport = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(tall[0], tall[1]));
    let drawn = render_settled(&mut app, tall);
    assert_no_text_overlap(&drawn, viewport, "endpoint-doc-ko@parent");
    assert_no_forbidden_copy(&drawn);

    let detail = detail_items(&drawn, tall[0]);
    assert_korean_orders_doc(&detail);

    // 100% present field (`gift`) has an empty presence cell; `note` shows `1/2 선택 · null`.
    let gift_item = detail
        .iter()
        .copied()
        .find(|item| item.text == "gift")
        .ok_or("missing gift field row")?;
    assert_eq!(row_texts(&detail, gift_item), vec!["gift", "boolean"]);
    let note_item = detail
        .iter()
        .copied()
        .find(|item| item.text == "note")
        .ok_or("missing note field row")?;
    assert_eq!(
        row_texts(&detail, note_item),
        vec!["note", "null", "1/2 선택 · null"]
    );

    // 502 segment carries a status.error left tick and switches to the `error` field on click.
    let seg_502 = detail
        .iter()
        .copied()
        .find(|item| item.text == "502")
        .ok_or("missing 502 segment")?;
    let out = run_app_frame(&mut app, tall, 1.0, Vec::new());
    let tokens = ThemeTokens::for_theme(app.context.theme());
    let mut rects = Vec::new();
    collect_filled_rects(&out.shapes, &mut rects);
    assert!(rects.iter().any(|(rect, color)| {
        *color == tokens.status.error
            && (rect.width() - Layout::TICK_WIDTH).abs() < 0.5
            && (rect.height() - Layout::TICK_HEIGHT).abs() < 0.5
            && rect.right() <= seg_502.rect.left()
            && (seg_502.rect.left() - rect.right()) <= 10.0
            && (rect.center().y - seg_502.rect.center().y).abs() < 4.0
    }));

    click(&mut app, tall, seg_502.rect.center());
    let after_502 = render_settled(&mut app, tall);
    assert_no_text_overlap(&after_502, viewport, "endpoint-doc-ko@502");
    let after_texts: Vec<&str> = detail_items(&after_502, tall[0])
        .into_iter()
        .map(|item| item.text.as_str())
        .collect();
    assert!(after_texts.contains(&"error"));
    assert!(!after_texts.contains(&"gift"));
    Ok(())
}

#[tokio::test]
async fn endpoint_doc_english_show_in_requests_min_window_and_light_theme() -> TestResult {
    let mut app = analyzed_app(endpoint_doc_exchanges()?, Language::English).await?;
    app.map.panel.selected = Some(literal_key(&["api", "v1"]));

    let tall = [Layout::WINDOW[0], 1_400.0];
    let drawn = render_settled(&mut app, tall);
    let detail = detail_items(&drawn, tall[0]);
    let texts: Vec<&str> = detail.iter().map(|item| item.text.as_str()).collect();
    for expected in [
        "GET /api/v1/orders",
        "3 requests · 3 body samples · values hidden",
        "Parameters",
        "Request body",
        "None",
        "Responses",
        "1/2 optional · null",
        "2 items",
    ] {
        assert!(
            texts.contains(&expected),
            "missing {expected:?} in English detail texts: {texts:?}"
        );
    }

    // Light theme renders cleanly without text overlap.
    app.context.set_theme(egui::Theme::Light);
    let light_drawn = render_settled(&mut app, tall);
    let tall_viewport = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(tall[0], tall[1]));
    assert_no_text_overlap(&light_drawn, tall_viewport, "endpoint-doc@light");

    // Minimum window width renders cleanly without detail-pane overlap or overflow.
    app.context.set_theme(egui::Theme::Dark);
    let min_drawn = render_settled(&mut app, Layout::MIN_WINDOW);
    let min_viewport = egui::Rect::from_min_size(
        Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );
    let min_detail: Vec<DrawnText> = min_drawn
        .into_iter()
        .filter(|item| item.rect.left() > Layout::MIN_WINDOW[0] * 0.45)
        .collect();
    assert_no_text_overlap(&min_detail, min_viewport, "endpoint-doc@min-window");

    // Clicking the endpoint document's Show in Requests button scopes to GET /api/v1/orders (3 records).
    let heading = detail
        .iter()
        .copied()
        .find(|item| item.text == "GET /api/v1/orders")
        .ok_or("missing GET heading")?;
    let doc_show_btn = detail
        .iter()
        .copied()
        .find(|item| {
            item.text == "Show in Requests"
                && (item.rect.center().y - heading.rect.center().y).abs() < 8.0
        })
        .ok_or("missing doc Show in Requests button")?;
    click(&mut app, tall, doc_show_btn.rect.center());
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.filtered_records().len(), 3);
    Ok(())
}

#[tokio::test]
async fn endpoint_doc_collapses_below_depth_two_and_handles_multiple_content_types() -> TestResult {
    let url = format!("http://{FIXTURE_HOST}:{FIXTURE_PORT}/api/v1/deep");
    let json = HeaderValue::from_static("application/json");
    let form = HeaderValue::from_static("application/x-www-form-urlencoded");
    let deep_json = ExchangeBuilder::http(Method::POST, &url)?
        .header(CONTENT_TYPE, json.clone())
        .request_body(
            r#"{"outer":{"mid":{"inner":{"deep_leaf":"val"}}}}"#,
            BodyLifecycle::Complete,
        )
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, json)
                .body(r#"{"a":{"b":{"c":1}}}"#, BodyLifecycle::Complete),
        )?;
    let form_resp = ExchangeBuilder::http(Method::POST, &url)?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, form)
            .body("code=42", BodyLifecycle::Complete),
    )?;

    let mut app = analyzed_app(vec![deep_json, form_resp], Language::English).await?;
    app.map.panel.selected = Some(literal_key(&["api", "v1", "deep"]));

    let tall = [Layout::WINDOW[0], 1_400.0];
    let viewport = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(tall[0], tall[1]));
    let drawn = render_settled(&mut app, tall);
    assert_no_text_overlap(&drawn, viewport, "endpoint-doc@deep-multi-ct");

    let detail = detail_items(&drawn, tall[0]);
    let texts: Vec<&str> = detail.iter().map(|item| item.text.as_str()).collect();
    // Depth 0 (`outer`) and depth 1 (`mid`) start open; depth 2 (`inner`) starts collapsed.
    assert!(texts.contains(&"outer"));
    assert!(texts.contains(&"mid"));
    assert!(texts.contains(&"inner"));
    assert!(
        !texts.contains(&"deep_leaf"),
        "depth-3 field should start collapsed under depth-2 row: {texts:?}"
    );
    // Clicking `inner` expands it to reveal `deep_leaf`.
    let inner_pos = detail
        .iter()
        .copied()
        .find(|item| item.text == "inner")
        .ok_or("missing inner field row")?
        .rect
        .center();
    click(&mut app, tall, inner_pos);
    let expanded = render_settled(&mut app, tall);
    let expanded_texts: Vec<&str> = detail_items(&expanded, tall[0])
        .into_iter()
        .map(|item| item.text.as_str())
        .collect();
    assert!(
        expanded_texts.contains(&"deep_leaf"),
        "expected deep_leaf after expanding depth-2 row: {expanded_texts:?}"
    );
    // Multiple content types under status 200 show the content-type dropdown menu indicator.
    assert!(
        expanded_texts.iter().any(|text| text.contains("▾")),
        "expected content-type menu button for multi-CT 200 response: {expanded_texts:?}"
    );
    Ok(())
}
