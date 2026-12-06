//! Rendered-layout tests for the Map detail pane node summary table and
//! collapsed-by-default recent requests section.

use std::time::{Duration, SystemTime};

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2};
use http::{Method, StatusCode};
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url::{OriginKey, parse_url};
use http_inspector_app::analysis::url_map::{ObservedInput, StatusBucket, UrlMap, ViewNodeKey};
use http_inspector_app::exchange::{Exchange, ExchangeBuilder, ResponseFixture};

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

fn build_exchange(
    method: Method,
    url: &str,
    status: StatusCode,
) -> Result<Exchange, Box<dyn std::error::Error>> {
    Ok(ExchangeBuilder::http(method, url)?.respond(ResponseFixture::new(status))?)
}

fn observe_synthetic_mixed(map: &mut UrlMap) -> TestResult {
    let base_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let entries = [
        (
            "https://shop.test/api/v1/orders?token=SECRET_SUMMARY_1",
            Method::GET,
            StatusBucket::S2xx,
        ),
        (
            "https://shop.test/api/v1/orders?token=SECRET_SUMMARY_2",
            Method::GET,
            StatusBucket::S2xx,
        ),
        (
            "https://shop.test/api/v1/cart/items",
            Method::POST,
            StatusBucket::S2xx,
        ),
        (
            "https://shop.test/api/v1/orders",
            Method::GET,
            StatusBucket::S4xx,
        ),
        (
            "https://shop.test/api/v1/orders",
            Method::DELETE,
            StatusBucket::S5xx,
        ),
    ];
    for (url, method, status) in entries {
        let target = parse_url(url).ok_or("valid synthetic url")?;
        let _ = map.observe(ObservedInput {
            target,
            method,
            status,
            content_type: Some("application/json".to_owned()),
            bytes: 256,
            duration: Some(Duration::from_millis(24)),
            started_at: base_time,
            referer: None,
            origin_header: None,
            redirect_location: None,
        });
    }
    Ok(())
}

fn seeded_summary_app(language: Language) -> Result<InspectorApp, Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let mut map = UrlMap::new();
    observe_synthetic_mixed(&mut map)?;
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(map));
    app.layout.main_view = MainView::Map;
    app.layout.language = LanguageSettings::fixed(language);
    app.map.panel.sub_view = super::MapSubView::Tree;
    app.map.panel.selected = Some(ViewNodeKey {
        origin: OriginKey::new("https", "shop.test", None),
        path: Vec::new(),
    });
    Ok(app)
}

fn distinct_row_count(items: &[&DrawnText]) -> usize {
    let mut ys: Vec<f32> = Vec::new();
    for item in items {
        let y = item.rect.center().y;
        if !ys.iter().any(|existing| (existing - y).abs() < 4.0) {
            ys.push(y);
        }
    }
    ys.len()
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

fn collect_text_colors(
    shapes: &[egui::epaint::ClippedShape],
    out: &mut Vec<(String, egui::Rect, egui::Color32)>,
) {
    fn visit(
        shape: &egui::Shape,
        clip: egui::Rect,
        out: &mut Vec<(String, egui::Rect, egui::Color32)>,
    ) {
        match shape {
            egui::Shape::Text(text) => {
                let raw = text.galley.text().trim();
                if raw.is_empty() {
                    return;
                }
                let rect = text.visual_bounding_rect().intersect(clip);
                let color = text
                    .galley
                    .job
                    .sections
                    .first()
                    .map_or(text.fallback_color, |sec| sec.format.color);
                if rect.width() > 1.0 && rect.height() > 1.0 {
                    out.push((raw.to_owned(), rect, color));
                }
            }
            egui::Shape::Vec(items) => {
                for item in items {
                    visit(item, clip, out);
                }
            }
            _ => {}
        }
    }
    for clipped in shapes {
        if clipped.clip_rect.is_positive() {
            visit(&clipped.shape, clipped.clip_rect, out);
        }
    }
}

#[test]
fn node_summary_switches_between_two_and_one_column_and_omits_query_names() -> TestResult {
    let mut app = seeded_summary_app(Language::English)?;
    let summary_keys = [
        "Requests",
        "Methods",
        "Status",
        "Content-Type",
        "Transferred",
        "Response time",
        "Observed",
    ];

    let wide = render_settled(&mut app, Layout::WINDOW);
    let wide_viewport =
        egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(Layout::WINDOW[0], Layout::WINDOW[1]));
    assert_no_text_overlap(&wide, wide_viewport, "map-summary@wide");
    assert!(wide.iter().all(|item| {
        !item.text.contains("SECRET_SUMMARY")
            && item.text != "Query names"
            && item.text != "Summary"
    }));
    let wide_detail = detail_items(&wide, Layout::WINDOW[0]);
    assert!(wide_detail.iter().all(|item| item.text != ":"));
    let wide_key_items: Vec<&DrawnText> = summary_keys
        .iter()
        .map(|key| {
            wide_detail
                .iter()
                .copied()
                .find(|item| item.text == *key)
                .ok_or_else(|| format!("missing wide key {key:?}"))
        })
        .collect::<Result<_, _>>()?;
    assert_eq!(distinct_row_count(&wide_key_items), 4);

    let narrow_size = [Layout::MIN_WINDOW[0], 640.0];
    let narrow = render_settled(&mut app, narrow_size);
    let narrow_viewport =
        egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(narrow_size[0], narrow_size[1]));
    assert_no_text_overlap(&narrow, narrow_viewport, "map-summary@narrow");
    let narrow_detail = detail_items(&narrow, narrow_size[0]);
    let narrow_key_items: Vec<&DrawnText> = summary_keys
        .iter()
        .map(|key| {
            narrow_detail
                .iter()
                .copied()
                .find(|item| item.text == *key)
                .ok_or_else(|| format!("missing narrow key {key:?}"))
        })
        .collect::<Result<_, _>>()?;
    assert_eq!(distinct_row_count(&narrow_key_items), 7);

    // Also confirm minimum window size has no text overlap.
    let min_drawn = render_settled(&mut app, Layout::MIN_WINDOW);
    let min_viewport = egui::Rect::from_min_size(
        Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );
    assert_no_text_overlap(&min_drawn, min_viewport, "map-summary@min");

    // Korean locale omits Query names and shows localized Recent requests group.
    app.layout.language = LanguageSettings::fixed(Language::Korean);
    let ko_drawn = render_settled(&mut app, Layout::WINDOW);
    assert!(
        ko_drawn
            .iter()
            .all(|item| item.text != "쿼리 이름" && item.text != "요약")
    );
    assert!(ko_drawn.iter().any(|item| item.text == "최근 요청"));
    Ok(())
}

#[test]
fn node_summary_status_uses_left_ticks_with_primary_text() -> TestResult {
    let mut app = seeded_summary_app(Language::English)?;
    let _ = render_settled(&mut app, Layout::WINDOW);
    let out = run_app_frame(&mut app, Layout::WINDOW, 0.5, Vec::new());
    let tokens = ThemeTokens::for_theme(app.context.theme());

    let mut texts = Vec::new();
    collect_text_colors(&out.shapes, &mut texts);
    let mut rects = Vec::new();
    collect_filled_rects(&out.shapes, &mut rects);

    let find_bucket = |label: &str| {
        texts
            .iter()
            .find(|(text, rect, _)| text == label && rect.left() > Layout::WINDOW[0] * 0.45)
            .cloned()
    };
    let (_, ok_rect, ok_color) = find_bucket("2xx 3").ok_or("missing 2xx 3")?;
    let (_, warn_rect, warn_color) = find_bucket("4xx 1").ok_or("missing 4xx 1")?;
    let (_, err_rect, err_color) = find_bucket("5xx 1").ok_or("missing 5xx 1")?;

    assert_eq!(ok_color, tokens.text.primary);
    assert_eq!(warn_color, tokens.text.primary);
    assert_eq!(err_color, tokens.text.primary);

    let has_tick_before = |target: egui::Rect, expected_color: egui::Color32| {
        rects.iter().any(|(rect, color)| {
            *color == expected_color
                && (rect.width() - Layout::TICK_WIDTH).abs() < 0.5
                && (rect.height() - Layout::TICK_HEIGHT).abs() < 0.5
                && rect.right() <= target.left()
                && (target.left() - rect.right()) <= 10.0
                && (rect.center().y - target.center().y).abs() < 4.0
        })
    };
    assert!(has_tick_before(warn_rect, tokens.status.warn));
    assert!(has_tick_before(err_rect, tokens.status.error));
    assert!(!has_tick_before(ok_rect, tokens.status.ok));
    assert!(!has_tick_before(ok_rect, tokens.status.warn));
    assert!(!has_tick_before(ok_rect, tokens.status.error));
    Ok(())
}

fn evicted_recent_requests_app()
-> Result<(InspectorApp, http_inspector_app::exchange::RecordId), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    app.session.service = http_inspector_app::session::Session::detached(2);
    let mut map = UrlMap::new();
    let specs = [
        (
            Method::GET,
            "http://shop.test/items/1?secret=SECRET_RECENT_1",
            StatusCode::OK,
        ),
        (
            Method::POST,
            "http://shop.test/items/2?secret=SECRET_RECENT_2",
            StatusCode::NOT_FOUND,
        ),
        (
            Method::GET,
            "http://shop.test/items/3?secret=SECRET_RECENT_3",
            StatusCode::OK,
        ),
        (
            Method::DELETE,
            "http://shop.test/items/4?secret=SECRET_RECENT_4",
            StatusCode::BAD_GATEWAY,
        ),
    ];
    let mut newest_id = None;
    for (method, url, status) in specs {
        let exchange = build_exchange(method, url, status)?;
        let _ = map.observe_exchange(&exchange);
        newest_id = Some(exchange.id());
        let _evicted = app.session.service.records_mut().push(exchange);
    }
    let newest_id = newest_id.ok_or("missing newest id")?;
    let _ = map.sync_live();
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(map));
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = super::MapSubView::Tree;
    app.map.panel.selected = Some(ViewNodeKey {
        origin: OriginKey::new("http", "shop.test", None),
        path: Vec::new(),
    });
    Ok((app, newest_id))
}

#[test]
fn recent_requests_starts_collapsed_shows_eviction_notice_on_top_and_opens_row() -> TestResult {
    let (mut app, newest_id) = evicted_recent_requests_app()?;

    let size = [Layout::WINDOW[0], 1_000.0];
    let viewport = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(size[0], size[1]));

    // Collapsed by default: group header is visible, rows and eviction warning are hidden.
    let collapsed = render_settled(&mut app, size);
    assert_no_text_overlap(&collapsed, viewport, "recent-collapsed");
    let collapsed_detail = detail_items(&collapsed, size[0]);
    let group_header = collapsed_detail
        .iter()
        .copied()
        .find(|item| item.text == "Recent requests")
        .ok_or("missing Recent requests group")?;
    assert!(collapsed_detail.iter().all(|item| {
        !item.text.contains("/items/4?secret")
            && !item.text.contains("/items/3?secret")
            && !item.text.contains("older removed")
    }));

    // Clicking the group row expands Recent requests.
    let header_center = group_header.rect.center();
    click(&mut app, size, header_center);
    let expanded = render_settled(&mut app, size);
    assert_no_text_overlap(&expanded, viewport, "recent-expanded");
    assert!(
        expanded
            .iter()
            .all(|item| !item.text.contains("SECRET_RECENT_"))
    );

    let detail = detail_items(&expanded, size[0]);
    let expanded_header = detail
        .iter()
        .copied()
        .find(|item| item.text == "Recent requests")
        .ok_or("missing expanded Recent requests group")?;
    let eviction_notice = detail
        .iter()
        .copied()
        .find(|item| {
            item.text == "2 older removed" && item.rect.top() >= expanded_header.rect.bottom() - 2.0
        })
        .ok_or("missing eviction notice at top of Recent requests")?;
    let newest_row = detail
        .iter()
        .find(|item| item.text == "/items/4?secret")
        .ok_or("missing newest request row")?;
    let older_row = detail
        .iter()
        .find(|item| item.text == "/items/3?secret")
        .ok_or("missing second retained request row")?;

    // Eviction warning sits above all request rows inside the group.
    assert!(eviction_notice.rect.bottom() <= newest_row.rect.top() + 2.0);
    assert!(newest_row.rect.bottom() <= older_row.rect.top() + 2.0);
    // Wall time is painted on the same row as the request path.
    assert!(detail.iter().any(|item| {
        item.text.ends_with("UTC")
            && (item.rect.center().y - newest_row.rect.center().y).abs() < 4.0
    }));

    // Clicking the expanded row opens it in Requests view.
    let click_pos = newest_row.rect.center();
    click(&mut app, size, click_pos);
    let _ = render_settled(&mut app, size);
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.requests.selected, Some(newest_id));
    Ok(())
}

#[test]
fn recent_requests_paints_method_colors_status_ticks_and_fits_min_window() -> TestResult {
    let (mut app, _) = evicted_recent_requests_app()?;
    let size = [Layout::WINDOW[0], 1_000.0];
    let collapsed = render_settled(&mut app, size);
    let header = detail_items(&collapsed, size[0])
        .into_iter()
        .find(|item| item.text == "Recent requests")
        .ok_or("missing Recent requests group")?;
    click(&mut app, size, header.rect.center());

    let _ = render_settled(&mut app, size);
    let out = run_app_frame(&mut app, size, 0.9, Vec::new());
    let theme = app.context.theme();
    let tokens = ThemeTokens::for_theme(theme);

    let mut texts = Vec::new();
    collect_text_colors(&out.shapes, &mut texts);
    let mut rects = Vec::new();
    collect_filled_rects(&out.shapes, &mut rects);

    let header_y = texts
        .iter()
        .find(|(text, rect, _)| text == "Recent requests" && rect.left() > size[0] * 0.45)
        .ok_or("missing Recent requests header")?
        .1
        .bottom();
    let (_, delete_rect, delete_color) = texts
        .iter()
        .find(|(text, rect, _)| {
            text == "DELETE" && rect.left() > size[0] * 0.45 && rect.top() >= header_y
        })
        .cloned()
        .ok_or("missing DELETE method cell")?;
    assert_eq!(
        delete_color,
        crate::requests::request_table::MethodTone::of(&Method::DELETE).color(theme)
    );
    let (_, status_rect, status_color) = texts
        .iter()
        .find(|(text, rect, _)| {
            text.starts_with("502")
                && rect.left() > size[0] * 0.45
                && (rect.center().y - delete_rect.center().y).abs() < 4.0
        })
        .cloned()
        .ok_or("missing 502 status cell")?;
    assert_eq!(status_color, tokens.text.primary);
    assert!(rects.iter().any(|(rect, color)| {
        *color == tokens.status.error
            && (rect.width() - Layout::TICK_WIDTH).abs() < 0.5
            && (rect.height() - Layout::TICK_HEIGHT).abs() < 0.5
            && rect.right() <= status_rect.left()
            && (status_rect.left() - rect.right()) <= 10.0
            && (rect.center().y - status_rect.center().y).abs() < 4.0
    }));

    // Expanded Recent requests also avoids overlap at minimum window width.
    let min_size = [Layout::MIN_WINDOW[0], 720.0];
    let min_viewport = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(min_size[0], min_size[1]));
    let min_drawn = render_settled(&mut app, min_size);
    assert_no_text_overlap(&min_drawn, min_viewport, "recent-expanded@min");
    Ok(())
}
