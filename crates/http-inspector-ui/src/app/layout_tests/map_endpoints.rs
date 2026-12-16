//! Rendered-layout tests for the Map detail endpoint table: subtree listing,
//! default and keyboard selection, single-endpoint hiding, Fold IDs,
//! virtualization, Graph host view, and narrow-window column integrity.

use eframe::egui::{self, Pos2};
use http::{Method, StatusCode};
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};
use http_inspector_app::test_support::{FIXTURE_HOST, FIXTURE_PORT, endpoint_doc_exchanges};

use super::support::{
    DrawnText, analyzed_app, assert_no_text_overlap, click, detail_items, fixture_origin,
    literal_key, press_key, render_settled, run_app_frame,
};
use crate::app::{Layout, MainView};
use crate::i18n::{Language, LanguageSettings};
use crate::style::tokens::ThemeTokens;

type TestResult = Result<(), Box<dyn std::error::Error>>;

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
    let mut app = analyzed_app(endpoint_doc_exchanges()?, Language::English).await?;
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
        "Show in Requests",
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
    assert!(leaf_texts.contains(&"Show in Requests"));
    Ok(())
}

#[tokio::test]
async fn arrow_keys_switch_endpoint_doc_and_show_in_requests_scopes_child() -> TestResult {
    let mut app = analyzed_app(endpoint_doc_exchanges()?, Language::English).await?;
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
    assert_eq!(app.map.panel.selected.as_ref(), Some(&api_v1));
    let post_heading = detail_items(&after_down, tall[0])
        .into_iter()
        .find(|item| item.text == "POST /api/v1/cart/items")
        .ok_or("expected POST doc after ArrowDown")?;
    let show_btn = detail_items(&after_down, tall[0])
        .into_iter()
        .find(|item| {
            item.text == "Show in Requests"
                && (item.rect.center().y - post_heading.rect.center().y).abs() < 8.0
        })
        .ok_or("missing endpoint document Show in Requests button")?;
    click(&mut app, tall, show_btn.rect.center());
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.filtered_records().len(), 1);
    // Visit another node so the endpoint cache no longer holds the POST row.
    app.switch_view(MainView::Map);
    app.map.panel.selected = Some(literal_key(&["api", "v1", "orders"]));
    let other = render_settled(&mut app, tall);
    assert!(other.iter().any(|item| item.text == "GET /api/v1/orders"));
    app.go_back();
    let requests = render_settled(&mut app, tall);
    let back = requests
        .iter()
        .find(|item| item.text == "← Back")
        .ok_or("missing Back button")?;
    click(&mut app, tall, back.rect.center());
    assert_eq!(app.layout.main_view, MainView::Map);
    assert_eq!(app.map.panel.selected.as_ref(), Some(&api_v1));
    let restored = render_settled(&mut app, tall);
    assert!(
        restored
            .iter()
            .any(|item| item.text == "POST /api/v1/cart/items")
    );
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
    let mut app = analyzed_app(exchanges, Language::English).await?;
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

    click(
        &mut app,
        Layout::WINDOW,
        locate(&folded, "/cart/items/{id}")?,
    );
    let doc = render_settled(&mut app, Layout::WINDOW);
    assert!(doc.iter().any(|item| item.text.contains("2 paths")));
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
    assert!(unfolded_texts.iter().all(|text| !text.contains("2 paths")));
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
    let mut app = analyzed_app(exchanges, Language::English).await?;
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

/// Include several busy paths ahead of the small error sample, and two
/// distinct methods at the same path.
fn overview_traffic()
-> Result<Vec<http_inspector_app::exchange::Exchange>, Box<dyn std::error::Error>> {
    let mut exchanges = Vec::new();
    let mut add = |method: Method, path: &str, status: StatusCode| -> TestResult {
        let url = format!("http://{FIXTURE_HOST}:{FIXTURE_PORT}/{path}?token=SECRET_OVERVIEW");
        exchanges.push(ExchangeBuilder::http(method, url)?.respond(ResponseFixture::new(status))?);
        Ok(())
    };
    for i in 0..10 {
        for _ in 0..3 {
            add(Method::GET, &format!("busy/catalog-{i}"), StatusCode::OK)?;
        }
    }
    for _ in 0..4 {
        add(Method::GET, "api/pay/confirm", StatusCode::OK)?;
    }
    add(Method::POST, "api/pay/confirm", StatusCode::BAD_GATEWAY)?;
    add(Method::POST, "api/pay/charge", StatusCode::OK)?;
    add(Method::POST, "api/pay/charge", StatusCode::CONFLICT)?;
    Ok(exchanges)
}

fn locate(drawn: &[DrawnText], text: &str) -> Result<Pos2, String> {
    drawn
        .iter()
        .find(|item| item.text == text)
        .map(|item| item.rect.center())
        .ok_or_else(|| {
            format!(
                "missing {text:?} in {:?}",
                drawn.iter().map(|item| &item.text).collect::<Vec<_>>()
            )
        })
}

#[tokio::test]
async fn overview_finds_rare_failures_in_collapsed_paths_and_reveals_the_exact_method() -> TestResult
{
    let mut app = analyzed_app(overview_traffic()?, Language::English).await?;
    let size = Layout::WINDOW;
    let initial = render_settled(&mut app, size);
    let viewport = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(size[0], size[1]));
    assert_no_text_overlap(&initial, viewport, "overview");
    assert!(initial.iter().all(|item| !item.text.contains("SECRET_")));
    assert!(locate(&initial, "GET /api/pay/confirm").is_ok());
    assert!(locate(&initial, "/api/pay/confirm")?.x > size[0] * 0.5);
    let search = locate(&initial, "Method, host, path")?;
    let first_header = locate(&initial, "Method")?;
    assert!(first_header.y - search.y <= Layout::TABLE_HEADER_HEIGHT + Layout::INPUT_HEIGHT);
    assert!(search.y < 3.0 * Layout::TOOLBAR_HEIGHT);
    click(&mut app, size, locate(&initial, "Errors only")?);
    let errors = render_settled(&mut app, size);
    assert!(locate(&errors, "2/13").is_ok());
    assert!(locate(&errors, "POST /api/pay/charge").is_ok());
    click(&mut app, size, locate(&errors, "Error %")?);
    let sorted = render_settled(&mut app, size);
    assert!(locate(&sorted, "100%")?.y < locate(&sorted, "50%")?.y);
    assert!(locate(&sorted, "POST /api/pay/confirm").is_ok());
    click(&mut app, size, locate(&sorted, "Show in Tree")?);
    let path = literal_key(&["api", "pay", "confirm"]);
    assert_eq!(app.map.panel.selected.as_ref(), Some(&path));
    let revealed = render_settled(&mut app, size);
    assert!(locate(&revealed, "/pay")?.x < size[0] * 0.5);
    assert!(locate(&revealed, "/confirm")?.x < size[0] * 0.5);
    assert!(locate(&revealed, "POST /api/pay/confirm").is_ok());
    click(&mut app, size, locate(&revealed, "← All")?);
    let back = render_settled(&mut app, size);
    assert_eq!(app.map.panel.selected, None);
    assert!(locate(&back, "2/13").is_ok());
    assert!(locate(&back, "POST /api/pay/confirm").is_ok());
    click(&mut app, size, locate(&back, "Show in Requests")?);
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.filtered_records().len(), 1);
    Ok(())
}

#[tokio::test]
async fn searching_endpoints_moves_within_results_and_removes_stale_actions() -> TestResult {
    let mut app = analyzed_app(overview_traffic()?, Language::English).await?;
    let size = Layout::WINDOW;
    let initial = render_settled(&mut app, size);
    let search = locate(&initial, "Method, host, path")?;
    click(&mut app, size, search);
    let mut time = app.context.input(|input| input.time) + 0.05;
    let _ = run_app_frame(
        &mut app,
        size,
        time,
        vec![egui::Event::Text("Post /PAY".to_owned())],
    );
    let filtered = render_settled(&mut app, size);
    assert!(locate(&filtered, "2/13").is_ok());
    assert!(locate(&filtered, "POST /api/pay/charge").is_ok());
    time = app.context.input(|input| input.time);
    press_key(&mut app, size, &mut time, egui::Key::Enter);
    press_key(&mut app, size, &mut time, egui::Key::ArrowDown);
    let moved = render_settled(&mut app, size);
    assert_eq!(app.map.panel.selected, None);
    assert!(locate(&moved, "POST /api/pay/confirm").is_ok());
    click(&mut app, size, search);
    time = app.context.input(|input| input.time) + 0.05;
    let _ = run_app_frame(
        &mut app,
        size,
        time,
        vec![egui::Event::Text(" missing".to_owned())],
    );
    let empty = render_settled(&mut app, size);
    assert!(locate(&empty, "No matching endpoints").is_ok());
    for stale in [
        "Show in Tree",
        "Show in Requests",
        "POST /api/pay/confirm",
        "Responses",
    ] {
        assert!(locate(&empty, stale).is_err(), "{stale} still visible");
    }
    click(&mut app, size, locate(&empty, "×")?);
    assert!(locate(&render_settled(&mut app, size), "GET /api/pay/confirm").is_ok());
    Ok(())
}

#[tokio::test]
async fn compact_tree_keeps_hosts_and_endpoints_visible_in_both_languages() -> TestResult {
    let mut app = analyzed_app(overview_traffic()?, Language::English).await?;
    let size = Layout::MIN_WINDOW;
    for lang in [Language::English, Language::Korean] {
        app.layout.language = LanguageSettings::fixed(lang);
        let drawn = render_settled(&mut app, size);
        let viewport = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(size[0], size[1]));
        assert_no_text_overlap(&drawn, viewport, "compact overview");
        let host = locate(&drawn, &fixture_origin().to_string())?;
        let expand = locate(&drawn, lang.shared().expand_all)?;
        assert!(host.y > expand.y && host.y < size[1] - Layout::STATUS_BAR_HEIGHT);
        assert!(locate(&drawn, lang.map().endpoint_search_compact)?.y < host.y);
        assert!(locate(&drawn, lang.map().endpoint_col_errors)?.x > size[0] * 0.5);
        assert!(
            drawn
                .iter()
                .any(|item| item.text.contains("/confirm") && item.rect.left() > size[0] * 0.5)
        );
    }
    Ok(())
}

#[tokio::test]
async fn numeric_tree_sorts_show_the_compared_value_and_do_not_change_the_search_scope()
-> TestResult {
    let mut app = analyzed_app(overview_traffic()?, Language::English).await?;
    let size = Layout::WINDOW;
    for (label, suffix) in [("Error rate", "%"), ("Avg time", " ms"), ("Size", " B")] {
        let before = render_settled(&mut app, size);
        let sort = before
            .iter()
            .find(|item| item.text.starts_with("Sort:"))
            .ok_or("tree sort menu missing")?;
        click(&mut app, size, sort.rect.center());
        let menu = render_settled(&mut app, size);
        click(&mut app, size, locate(&menu, label)?);
        let after = render_settled(&mut app, size);
        assert!(
            after
                .iter()
                .any(|item| item.rect.left() < size[0] * 0.6 && item.text.ends_with(suffix)),
            "missing {label} value in tree"
        );
        assert!(locate(&after, "GET /api/pay/confirm").is_ok());
        assert_eq!(
            app.map.panel.direction,
            http_inspector_app::analysis::url_map::SortDirection::Desc
        );
    }
    Ok(())
}
