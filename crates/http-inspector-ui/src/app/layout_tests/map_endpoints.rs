//! Rendered-layout tests for the Map detail endpoint table: subtree listing,
//! default and keyboard selection, single-endpoint hiding, Fold IDs,
//! virtualization, Graph host view, and narrow-window column integrity.

use std::time::Duration;

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2};
use http::{Method, StatusCode};
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url::{OriginKey, PathSegmentPattern};
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_app::exchange::{Exchange, ExchangeBuilder, ResponseFixture};
use http_inspector_app::storage::Storage;
use http_inspector_app::test_support::{FIXTURE_HOST, FIXTURE_PORT, endpoint_doc_exchanges};
use tokio::time::timeout;

use super::support::{
    DrawnText, assert_no_text_overlap, press_key, render_settled, run_app_frame, test_app,
};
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

#[tokio::test]
async fn parent_node_shows_endpoint_table_and_leaf_hides_it() -> TestResult {
    let mut app = analyzed_app(endpoint_doc_exchanges()?).await?;
    app.map.panel.selected = Some(literal_key(&["api", "v1"]));

    let tall = [Layout::WINDOW[0], 1_200.0];
    let drawn = render_settled(&mut app, tall);
    let viewport = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(tall[0], tall[1]));
    assert_no_text_overlap(&drawn, viewport, "map-endpoint-table@parent");
    for secret in ["SECRET", "SECRET_TRACE", "SECRET_TOKEN", "SECRET_SKU"] {
        assert!(
            drawn.iter().all(|item| !item.text.contains(secret)),
            "leaked secret {secret:?}"
        );
    }

    let detail = detail_items(&drawn, tall[0]);
    let texts: Vec<&str> = detail.iter().map(|item| item.text.as_str()).collect();
    for expected in [
        "Method",
        "Endpoint",
        "Requests",
        "Errors",
        "/orders",
        "/cart/items",
        "/cart/items/42",
        "GET /api/v1/orders",
        "Show GET in Requests",
    ] {
        assert!(
            texts.contains(&expected),
            "missing {expected:?} in detail texts {texts:?}"
        );
    }

    let out = run_app_frame(&mut app, tall, 1.0, Vec::new());
    let tokens = ThemeTokens::for_theme(app.context.theme());
    let mut rects = Vec::new();
    collect_filled_rects(&out.shapes, &mut rects);
    let orders_item = detail
        .iter()
        .copied()
        .find(|item| item.text == "/orders")
        .ok_or("missing /orders row")?;
    let has_selection_bar = rects.iter().any(|(rect, color)| {
        *color == tokens.accent.primary
            && (rect.width() - Layout::SELECTION_BAR_WIDTH).abs() < 0.5
            && rect.top() <= orders_item.rect.center().y
            && rect.bottom() >= orders_item.rect.center().y
    });
    assert!(has_selection_bar, "first endpoint row lacks selection bar");
    let has_error_tick = rects.iter().any(|(rect, color)| {
        *color == tokens.status.error
            && (rect.width() - Layout::TICK_WIDTH).abs() < 0.5
            && (rect.height() - Layout::TICK_HEIGHT).abs() < 0.5
            && rect.top() <= orders_item.rect.center().y
            && rect.bottom() >= orders_item.rect.center().y
    });
    assert!(has_error_tick, "errored endpoint row lacks error left tick");

    app.map.panel.selected = Some(literal_key(&["api", "v1", "orders"]));
    let leaf_drawn = render_settled(&mut app, tall);
    let leaf_texts: Vec<&str> = detail_items(&leaf_drawn, tall[0])
        .into_iter()
        .map(|item| item.text.as_str())
        .collect();
    assert!(
        !leaf_texts.contains(&"Endpoint") && !leaf_texts.contains(&"Errors"),
        "single-endpoint leaf should hide endpoint table: {leaf_texts:?}"
    );
    assert!(leaf_texts.contains(&"GET /api/v1/orders"));
    assert!(leaf_texts.contains(&"Show GET in Requests"));
    Ok(())
}

#[tokio::test]
async fn arrow_keys_switch_endpoint_doc_and_show_in_requests_scopes_child() -> TestResult {
    let mut app = analyzed_app(endpoint_doc_exchanges()?).await?;
    let api_v1 = literal_key(&["api", "v1"]);
    app.map.panel.selected = Some(api_v1.clone());

    let tall = [Layout::WINDOW[0], 1_200.0];
    let drawn = render_settled(&mut app, tall);
    let orders_item = detail_items(&drawn, tall[0])
        .into_iter()
        .find(|item| item.text == "/orders")
        .ok_or("missing /orders row")?;

    click(&mut app, tall, orders_item.rect.center());
    let mut time = app.context.input(|input| input.time) + 0.05;
    press_key(&mut app, tall, &mut time, egui::Key::ArrowDown);
    let after_down = render_settled(&mut app, tall);
    let after_texts: Vec<&str> = detail_items(&after_down, tall[0])
        .into_iter()
        .map(|item| item.text.as_str())
        .collect();
    assert_eq!(app.map.panel.selected.as_ref(), Some(&api_v1));
    assert!(
        after_texts.contains(&"POST /api/v1/cart/items"),
        "expected POST doc after ArrowDown, got {after_texts:?}"
    );
    assert!(after_texts.contains(&"Show POST in Requests"));

    let show_btn = detail_items(&after_down, tall[0])
        .into_iter()
        .find(|item| item.text == "Show POST in Requests")
        .ok_or("missing Show POST in Requests")?;
    click(&mut app, tall, show_btn.rect.center());
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.filtered_records().len(), 1);
    Ok(())
}

#[tokio::test]
async fn fold_ids_off_updates_endpoint_table_and_min_window_preserves_columns() -> TestResult {
    let mut exchanges = endpoint_doc_exchanges()?;
    exchanges.push(
        ExchangeBuilder::http(
            Method::DELETE,
            format!("http://{FIXTURE_HOST}:{FIXTURE_PORT}/api/v1/cart/items/43"),
        )?
        .respond(ResponseFixture::new(StatusCode::NO_CONTENT))?,
    );
    let mut app = analyzed_app(exchanges).await?;
    app.map.panel.selected = Some(literal_key(&["api", "v1"]));

    // Minimum window width keeps all four column headers intact without detail-pane text overlap.
    let min_drawn = render_settled(&mut app, Layout::MIN_WINDOW);
    let min_viewport = egui::Rect::from_min_size(
        Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );
    let min_detail: Vec<DrawnText> = min_drawn
        .into_iter()
        .filter(|item| item.rect.left() > Layout::MIN_WINDOW[0] * 0.45)
        .collect();
    assert_no_text_overlap(&min_detail, min_viewport, "map-endpoint-table@min-detail");
    let min_texts: Vec<&str> = min_detail.iter().map(|item| item.text.as_str()).collect();
    for header in ["Method", "Endpoint", "Requests", "Errors"] {
        assert!(
            min_texts.contains(&header),
            "column header {header:?} missing or truncated at MIN_WINDOW: {min_texts:?}"
        );
    }

    // Korean locale shows localized column headers without overlap in the detail pane.
    app.layout.language = LanguageSettings::fixed(Language::Korean);
    let ko_drawn = render_settled(&mut app, Layout::MIN_WINDOW);
    let ko_detail: Vec<DrawnText> = ko_drawn
        .into_iter()
        .filter(|item| item.rect.left() > Layout::MIN_WINDOW[0] * 0.45)
        .collect();
    assert_no_text_overlap(&ko_detail, min_viewport, "map-endpoint-table@min-detail-ko");
    let ko_texts: Vec<&str> = ko_detail.iter().map(|item| item.text.as_str()).collect();
    for header in ["메서드", "엔드포인트", "요청", "오류"] {
        assert!(
            ko_texts.contains(&header),
            "Korean header {header:?} missing at MIN_WINDOW: {ko_texts:?}"
        );
    }

    // Fold IDs on folds sibling numeric IDs (42, 43) into `{id}`; turning it off reveals `42`.
    app.layout.language = LanguageSettings::fixed(Language::English);
    let folded = render_settled(&mut app, Layout::WINDOW);
    let folded_texts: Vec<&str> = detail_items(&folded, Layout::WINDOW[0])
        .into_iter()
        .map(|item| item.text.as_str())
        .collect();
    assert!(
        folded_texts.contains(&"/cart/items/{id}"),
        "expected folded /cart/items/{{id}} with Fold IDs on: {folded_texts:?}"
    );

    app.map.panel.filter.fold_ids = false;
    let unfolded = render_settled(&mut app, Layout::WINDOW);
    let unfolded_texts: Vec<&str> = detail_items(&unfolded, Layout::WINDOW[0])
        .into_iter()
        .map(|item| item.text.as_str())
        .collect();
    assert!(
        unfolded_texts.contains(&"/cart/items/42") && unfolded_texts.contains(&"/cart/items/43"),
        "expected literal /cart/items/42 and /cart/items/43 with Fold IDs off: {unfolded_texts:?}"
    );
    assert!(!unfolded_texts.contains(&"/cart/items/{id}"));
    Ok(())
}

#[tokio::test]
async fn endpoint_table_virtualizes_many_endpoints_in_tree_and_graph() -> TestResult {
    let mut exchanges = Vec::with_capacity(50);
    for index in 0..50 {
        let url = format!("http://{FIXTURE_HOST}:{FIXTURE_PORT}/ep/item-{index:02}");
        exchanges.push(
            ExchangeBuilder::http(Method::GET, &url)?
                .respond(ResponseFixture::new(StatusCode::OK))?,
        );
    }
    let mut app = analyzed_app(exchanges).await?;
    app.map.panel.selected = Some(ViewNodeKey {
        origin: fixture_origin(),
        path: Vec::new(),
    });

    for (sub_view, label) in [
        (super::MapSubView::Tree, "tree-50"),
        (super::MapSubView::Graph, "graph-50"),
    ] {
        app.map.panel.sub_view = sub_view;
        let drawn = render_settled(&mut app, Layout::WINDOW);
        let viewport =
            egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(Layout::WINDOW[0], Layout::WINDOW[1]));
        assert_no_text_overlap(&drawn, viewport, label);
        let row_labels: Vec<&str> = detail_items(&drawn, Layout::WINDOW[0])
            .into_iter()
            .map(|item| item.text.as_str())
            .filter(|text| text.starts_with("/ep/item-"))
            .collect();
        assert!(
            !row_labels.is_empty() && row_labels.len() <= Layout::ENDPOINT_TABLE_MAX_ROWS,
            "{label}: expected 1..={} virtualized rows, got {} ({row_labels:?})",
            Layout::ENDPOINT_TABLE_MAX_ROWS,
            row_labels.len()
        );
    }
    Ok(())
}
