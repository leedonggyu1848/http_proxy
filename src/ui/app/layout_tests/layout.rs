//! Window size, split-pane, and dialog layout tests: panes keep their
//! minimums and painted text never overlaps.

use super::support::{
    assert_no_text_overlap, capture_sample_exchanges, collect_text_shapes, render_frame,
    render_settled, test_app, text_left,
};
use crate::ui::app::{InspectorApp, Layout, MainView, fonts, main_height, split_detail_width};
use crate::ui::detail::detail_tabs::DetailTab;
use crate::ui::dialogs::{har_dialog, replay_panel};
use eframe::egui;
use http_inspector_content::format as body_format;
use std::time::Duration;
use tokio::time::timeout;

#[test]
fn eviction_events_clear_only_the_evicted_selection() -> Result<(), Box<dyn std::error::Error>> {
    use http::Method;
    use http_inspector_exchange::ExchangeBuilder;

    let mut app = test_app(egui::Context::default());
    app.session.service = http_inspector_app::session::Session::detached(2);
    let add = |app: &mut InspectorApp, path: &str| {
        let record = ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{path}"))?
            .in_flight()?;
        let id = record.id();
        let events = app.session.service.push_record(record);
        app.requests.records_evicted(&events.evicted);
        Ok::<_, Box<dyn std::error::Error>>(id)
    };
    add(&mut app, "a")?;
    let selected = add(&mut app, "b")?;
    app.requests.selected = Some(selected);
    add(&mut app, "c")?;
    assert_eq!(app.requests.selected, Some(selected));

    add(&mut app, "d")?;
    assert_eq!(app.requests.selected, None);
    Ok(())
}

#[test]
fn clear_drops_capture_state_and_keeps_view_preferences() -> Result<(), Box<dyn std::error::Error>>
{
    use http::Method;
    use http_inspector_analysis::filter::RecordFilter;
    use http_inspector_analysis::url::OriginKey;
    use http_inspector_analysis::url_map::{RequestScope, ViewNodeKey};
    use http_inspector_exchange::ExchangeBuilder;

    let mut app = test_app(egui::Context::default());
    let record = ExchangeBuilder::http(Method::GET, "http://fixture.test/api")?.in_flight()?;
    let key = ViewNodeKey {
        origin: OriginKey::new("http", "fixture.test", None),
        path: Vec::new(),
    };
    app.map.panel.selected = Some(key.clone());
    app.map.panel.sub_view = super::MapSubView::Graph;
    app.map.panel.legend_open = true;
    app.map.panel.legend_width = 310.0;
    let id = record.id();
    let _events = app.session.service.push_record(record);
    app.requests
        .show_map_scope(RequestScope::subtree(key), app.session.records());
    app.requests.selected = Some(id);
    app.requests.record_filter = RecordFilter::Failures;
    app.detail.tab = DetailTab::Body;
    app.detail.body_mode = body_format::ViewMode::Raw;
    app.dialogs.har.open("fixture.har".to_owned());
    app.session
        .service
        .capture_mut()
        .set_port_text("8081".to_owned());
    app.layout.main_view = MainView::Map;
    app.layout.detail_share = 0.52;
    assert!(app.session.analysis().url_map().node_count() > 0);
    assert_eq!(app.requests.map_filter_cache.matched_count(), 1);

    app.clear_session();

    assert!(app.session.records().is_empty());
    assert_eq!(app.requests.selected, None);
    assert_eq!(app.session.records().evicted(), 0);
    assert!(app.requests.map_path_filter.is_none());
    assert_eq!(app.requests.map_filter_cache.matched_count(), 0);
    assert_eq!(app.session.analysis().url_map().node_count(), 0);
    assert!(app.map.panel.selected.is_none());

    assert_eq!(app.requests.record_filter, RecordFilter::Failures);
    assert_eq!(app.map.panel.sub_view, super::MapSubView::Graph);
    assert!(app.map.panel.legend_open);
    assert!((app.map.panel.legend_width - 310.0).abs() < f32::EPSILON);
    assert_eq!(app.detail.tab, DetailTab::Body);
    assert_eq!(app.detail.body_mode, body_format::ViewMode::Raw);
    assert!(app.dialogs.har.is_open());
    assert_eq!(app.session.capture().port_text(), "8081");
    assert_eq!(app.layout.main_view, MainView::Map);
    assert!((app.layout.detail_share - 0.52).abs() < f32::EPSILON);
    Ok(())
}

#[test]
fn invalid_port_leaves_proxy_stopped_with_a_toolbar_error() {
    let mut app = test_app(egui::Context::default());
    app.session
        .service
        .capture_mut()
        .set_port_text(String::new());

    app.start_proxy();

    assert!(!app.session.capture().is_running());
    assert_eq!(
        app.session
            .capture()
            .notice()
            .map(|notice| {
                crate::ui::requests::toolbar::notice_text(
                    notice,
                    crate::ui::i18n::Language::English,
                )
            })
            .as_deref(),
        Some("Enter a port number, or 0 to pick a free port.")
    );
}

#[test]
fn main_area_fills_the_rest_but_keeps_a_minimum() {
    assert!((main_height(700.0, 90.0, 30.0) - 580.0).abs() < f32::EPSILON);
    assert!((main_height(300.0, 90.0, 30.0) - Layout::MIN_MAIN_HEIGHT).abs() < f32::EPSILON);
}

#[test]
fn split_detail_width_clamps_narrow_and_restores_wide() {
    let narrow_total = Layout::MIN_WINDOW[0] - 16.0;
    let narrow_detail = split_detail_width(narrow_total, Layout::DEFAULT_DETAIL_SHARE);
    assert!(narrow_detail >= Layout::MIN_DETAIL_WIDTH);
    assert!(narrow_total - narrow_detail >= Layout::MIN_TABLE_WIDTH);

    // Widening again from the same stored share restores proportional detail space.
    let wide_total = Layout::WINDOW[0] - 16.0;
    let wide_detail = split_detail_width(wide_total, Layout::DEFAULT_DETAIL_SHARE);
    assert!(wide_detail > narrow_detail + 150.0);
    assert!(
        wide_total
            .mul_add(-Layout::DEFAULT_DETAIL_SHARE, wide_detail)
            .abs()
            < 1.0
    );

    // A user-dragged custom share is clamped when narrow and recovered when wide.
    let custom_narrow = split_detail_width(narrow_total, 0.55);
    assert!((custom_narrow - (narrow_total - Layout::MIN_TABLE_WIDTH)).abs() < 1.0);
    let custom_wide = split_detail_width(wide_total, 0.55);
    assert!(wide_total.mul_add(-0.55, custom_wide).abs() < 1.0);
}

#[tokio::test]
async fn narrow_and_resized_windows_do_not_overlap_text() -> Result<(), Box<dyn std::error::Error>>
{
    let exchanges = timeout(Duration::from_secs(5), capture_sample_exchanges()).await??;
    let ctx = egui::Context::default();
    let mut app = test_app(ctx);
    for exchange in exchanges {
        app.requests.selected = Some(exchange.id());
        let _evicted = app.session.service.records_mut().push(exchange);
    }

    for size in [
        Layout::WINDOW,
        [800.0, 420.0],
        [700.0, 420.0],
        Layout::MIN_WINDOW,
        [Layout::MIN_WINDOW[0], 900.0],
        [1_100.0, 700.0],
    ] {
        app.detail.tab = DetailTab::Headers;
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
        let drawn = render_settled(&mut app, size);
        assert!(!drawn.is_empty(), "expected painted text at {size:?}");
        assert_no_text_overlap(&drawn, viewport, &format!("headers@{size:?}"));
        assert!(
            drawn.iter().any(|item| item.text == "OPTIONS"),
            "expected untruncated OPTIONS method at {size:?}, got methods: {:?}",
            drawn
                .iter()
                .filter(|item| item.text.starts_with("OPT"))
                .map(|item| &item.text)
                .collect::<Vec<_>>(),
        );

        // At 640x900, query parameters and wrapped request/response headers are all visible.
        if (size[0] - Layout::MIN_WINDOW[0]).abs() < 1.0 && (size[1] - 900.0).abs() < 1.0 {
            assert!(
                drawn.iter().any(|item| item.text.contains("x-request-id")),
                "expected wrapped response headers to be visible at 640x900"
            );
        }

        // At 1100x700 after shrinking to 640px, verify the details pane recovered its width.
        if (size[0] - 1_100.0).abs() < 1.0 {
            let headers_tab = drawn
                .iter()
                .find(|item| item.text == "Headers")
                .ok_or("missing Headers tab at 1100x700")?;
            // A 38% detail share on 1100px puts the details pane and its
            // first tab around x ≈ 690, well left of the cramped ~780px
            // position a stuck narrow panel would keep.
            assert!(
                headers_tab.rect.left() < 760.0,
                "details pane did not recover width on enlarge: {:#?}",
                headers_tab.rect
            );
        }
    }

    for mode in body_format::ViewMode::ALL {
        app.detail.tab = DetailTab::Body;
        app.detail.body_mode = mode;
        let viewport = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
        );
        let drawn = render_settled(&mut app, Layout::MIN_WINDOW);
        assert_no_text_overlap(&drawn, viewport, &format!("body-{mode:?}@640x420"));
    }

    // Empty list and unselected detail pane at minimum window size.
    app.session.service.records_mut().clear(0);
    app.requests.selected = None;
    let min_viewport = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );
    let drawn = render_settled(&mut app, Layout::MIN_WINDOW);
    assert_no_text_overlap(&drawn, min_viewport, "empty@640x420");

    Ok(())
}

fn drag_pointer(
    app: &mut InspectorApp,
    size: [f32; 2],
    from: egui::Pos2,
    to: egui::Pos2,
) -> (Duration, Duration) {
    let _ = render_frame(app, size, vec![egui::Event::PointerMoved(from)]);
    let _ = render_frame(
        app,
        size,
        vec![egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let (_, drag_delay) = render_frame(app, size, vec![egui::Event::PointerMoved(to)]);
    let (_, release_delay) = render_frame(
        app,
        size,
        vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    (drag_delay, release_delay)
}

#[tokio::test]
async fn split_divider_drag_repaints_and_restores_across_resize()
-> Result<(), Box<dyn std::error::Error>> {
    let exchanges = timeout(Duration::from_secs(5), capture_sample_exchanges()).await??;
    let mut app = test_app(egui::Context::default());
    for exchange in exchanges {
        app.requests.selected = Some(exchange.id());
        let _evicted = app.session.service.records_mut().push(exchange);
    }

    let wide = [1_100.0, 700.0];
    let initial_tab_left = text_left(&render_settled(&mut app, wide), "Headers")?;

    // CentralPanel defaults to 8px horizontal margin on each side.
    let main_width = wide[0] - 16.0;
    let start_x =
        (8.0 + main_width - split_detail_width(main_width, app.layout.detail_share)).round();
    let (drag_delay, release_delay) = drag_pointer(
        &mut app,
        wide,
        egui::pos2(start_x, 360.0),
        egui::pos2(start_x - 140.0, 360.0),
    );
    assert_eq!(
        drag_delay,
        Duration::ZERO,
        "dragging the split divider must request an immediate repaint"
    );
    assert_eq!(
        release_delay,
        Duration::ZERO,
        "releasing the split divider must request an immediate repaint for the final position"
    );

    let (after_drag, _) = render_frame(&mut app, wide, Vec::new());
    assert!(
        app.layout.detail_share > 0.50,
        "expected dragged detail_share > 0.50, got {}",
        app.layout.detail_share
    );
    let dragged_share = app.layout.detail_share;
    let dragged_tab_left = text_left(&after_drag, "Headers")?;
    assert!(
        dragged_tab_left < initial_tab_left - 100.0,
        "details pane should widen immediately after drag release: before={initial_tab_left}, after={dragged_tab_left}"
    );

    // Shrink to minimum size: clamped cleanly without overwriting the user's preferred share.
    let min_viewport = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );
    let narrow_drawn = render_settled(&mut app, Layout::MIN_WINDOW);
    assert_no_text_overlap(&narrow_drawn, min_viewport, "dragged-shrunk@640x420");
    assert!((app.layout.detail_share - dragged_share).abs() < f32::EPSILON);

    // Enlarge back to wide: user-dragged split width is restored.
    let wide_viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(wide[0], wide[1]));
    let restored_drawn = render_settled(&mut app, wide);
    assert_no_text_overlap(&restored_drawn, wide_viewport, "dragged-restored@1100x700");
    let restored_tab_left = text_left(&restored_drawn, "Headers")?;
    assert!(
        (restored_tab_left - dragged_tab_left).abs() < 4.0,
        "expected restored detail position near {dragged_tab_left}, got {restored_tab_left}"
    );

    Ok(())
}

#[tokio::test]
async fn dialogs_fit_minimum_window_without_text_overlap() -> Result<(), Box<dyn std::error::Error>>
{
    let exchanges = timeout(Duration::from_secs(5), capture_sample_exchanges()).await??;
    let sample = exchanges.last().cloned().ok_or("missing sample exchange")?;
    let viewport = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );

    // Export HAR dialog at 640x420.
    let ctx = egui::Context::default();
    fonts::configure_fonts(&ctx);
    let mut har = har_dialog::HarDialog::default();
    har.open("/tmp/example-export-path/session-20261123.har".to_owned());
    let counts = har_dialog::ScopeCounts {
        all: 12,
        filtered: 6,
    };
    let mut drawn = Vec::new();
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(viewport),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let _ = har.show(
                ui.ctx(),
                counts,
                false,
                true,
                crate::ui::i18n::Language::English,
            );
        });
        output.textures_delta.clear();
        drawn = collect_text_shapes(&output.shapes);
    }
    assert_no_text_overlap(&drawn, viewport, "har-dialog@640x420");
    assert!(drawn.iter().any(|item| item.text == "Cancel"));

    // Replay editor at 640x420.
    let ctx = egui::Context::default();
    fonts::configure_fonts(&ctx);
    let mut replay = replay_panel::ReplayPanel::new(sample)?;
    let mut drawn = Vec::new();
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(viewport),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let _ = replay.show(ui.ctx(), false, None, crate::ui::i18n::Language::English);
        });
        output.textures_delta.clear();
        drawn = collect_text_shapes(&output.shapes);
    }
    assert_no_text_overlap(&drawn, viewport, "replay-panel@640x420");

    // Bulk body save modal at 640x420.
    let ctx = egui::Context::default();
    let mut app = test_app(ctx);
    app.session.body_saving.open_bulk();
    let mut drawn = Vec::new();
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(viewport),
            ..Default::default()
        };
        let mut output = app.context.clone().run_ui(input, |ui| {
            let _ = app.show_bulk_save(ui.ctx());
        });
        output.textures_delta.clear();
        drawn = collect_text_shapes(&output.shapes);
    }
    assert_no_text_overlap(&drawn, viewport, "bulk-save@640x420");
    assert!(drawn.iter().any(|item| item.text == "Save"));
    assert!(drawn.iter().any(|item| item.text == "Cancel"));

    Ok(())
}
