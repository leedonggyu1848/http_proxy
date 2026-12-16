//! Graph legend tests: width, alignment, docking, resizing, and
//! accessibility.

use super::map::seed_synthetic_map_data;
use super::support::{
    assert_no_text_overlap, collect_text_shapes, render_settled, run_app_frame, test_app,
};
use crate::app::{
    InspectorApp, Layout, MainView, StrokeWidth, can_dock_graph_legend, graph_legend_width,
};
use eframe::egui;
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url_map::UrlMap;
use std::time::Duration;

/// Finds the clip rectangle of the first painted text equal to `needle`.
pub(super) fn clip_rect_for_text(
    shapes: &[egui::epaint::ClippedShape],
    needle: &str,
) -> Option<egui::Rect> {
    fn contains_text(shape: &egui::Shape, needle: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text().trim() == needle,
            egui::Shape::Vec(items) => items.iter().any(|item| contains_text(item, needle)),
            _ => false,
        }
    }
    shapes
        .iter()
        .find(|clipped| contains_text(&clipped.shape, needle))
        .map(|clipped| clipped.clip_rect)
}

fn text_fits_clip(shapes: &[egui::epaint::ClippedShape], needle: &str) -> bool {
    fn check(shape: &egui::Shape, clip: egui::Rect, needle: &str) -> Option<bool> {
        match shape {
            egui::Shape::Text(text) if text.galley.text().trim() == needle => {
                let rect = text.visual_bounding_rect();
                Some(rect.left() >= clip.left() && rect.right() <= clip.right())
            }
            egui::Shape::Vec(items) => items.iter().find_map(|item| check(item, clip, needle)),
            _ => None,
        }
    }
    shapes
        .iter()
        .any(|item| check(&item.shape, item.clip_rect, needle) == Some(true))
}

pub(super) fn click_point(app: &mut InspectorApp, size: [f32; 2], time: &mut f64, pos: egui::Pos2) {
    click_point_with_modifiers(app, size, time, pos, egui::Modifiers::NONE);
}

pub(super) fn click_point_with_modifiers(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: &mut f64,
    pos: egui::Pos2,
    modifiers: egui::Modifiers,
) {
    for events in [
        vec![egui::Event::PointerMoved(pos)],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers,
        }],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        }],
    ] {
        *time += 0.05;
        let _ = run_app_frame(app, size, *time, events);
    }
}

pub(super) fn drag_point(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: &mut f64,
    from: egui::Pos2,
    to: egui::Pos2,
) -> (Duration, Duration) {
    drag_point_with_modifiers(app, size, time, from, to, egui::Modifiers::NONE)
}

fn drag_point_with_modifiers(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: &mut f64,
    from: egui::Pos2,
    to: egui::Pos2,
    modifiers: egui::Modifiers,
) -> (Duration, Duration) {
    let delay_of = |out: &egui::FullOutput| {
        out.viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |viewport_out| viewport_out.repaint_delay)
    };
    *time += 0.05;
    let _ = run_app_frame(app, size, *time, vec![egui::Event::PointerMoved(from)]);
    *time += 0.05;
    let _ = run_app_frame(
        app,
        size,
        *time,
        vec![egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers,
        }],
    );
    *time += 0.05;
    let drag_out = run_app_frame(app, size, *time, vec![egui::Event::PointerMoved(to)]);
    *time += 0.05;
    let release_out = run_app_frame(
        app,
        size,
        *time,
        vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        }],
    );
    (delay_of(&drag_out), delay_of(&release_out))
}

fn space_event(pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn graph_legend_width_keeps_canvas_at_least_minimum() {
    let wide = Layout::WINDOW[0] - 16.0;
    assert!(can_dock_graph_legend(wide));
    let wide_legend = graph_legend_width(wide, Layout::GRAPH_LEGEND_DEFAULT_WIDTH);
    assert!((wide_legend - Layout::GRAPH_LEGEND_DEFAULT_WIDTH).abs() < f32::EPSILON);
    assert!(wide - wide_legend - StrokeWidth::STRUCTURAL >= Layout::GRAPH_CANVAS_MIN);

    let min_window = Layout::MIN_WINDOW[0] - 16.0;
    assert!(can_dock_graph_legend(min_window));
    let min_window_legend = graph_legend_width(min_window, Layout::GRAPH_LEGEND_DEFAULT_WIDTH);
    assert!(min_window_legend >= Layout::GRAPH_LEGEND_MIN_WIDTH);
    assert!(min_window - min_window_legend - StrokeWidth::STRUCTURAL >= Layout::GRAPH_CANVAS_MIN);

    // Threshold where canvas min + legend min + 1px splitter just fits.
    let threshold =
        Layout::GRAPH_CANVAS_MIN + Layout::GRAPH_LEGEND_MIN_WIDTH + StrokeWidth::STRUCTURAL;
    assert!(can_dock_graph_legend(threshold));
    let threshold_legend = graph_legend_width(threshold, 320.0);
    assert!((threshold_legend - Layout::GRAPH_LEGEND_MIN_WIDTH).abs() < f32::EPSILON);
    assert!(threshold_legend - StrokeWidth::STRUCTURAL > 0.0);
    assert!(threshold - threshold_legend >= Layout::GRAPH_CANVAS_MIN);

    // Narrower containers (including GRAPH_CANVAS_MIN + 2.0 where max_legend would be 1px)
    // do not open a zero-width or unreadable legend strip.
    for total in [
        threshold - 1.0,
        260.0_f32,
        200.0,
        Layout::GRAPH_CANVAS_MIN + 2.0,
        Layout::GRAPH_CANVAS_MIN,
    ] {
        assert!(
            !can_dock_graph_legend(total),
            "expected legend not to dock at total={total}"
        );
    }

    // Returning to a wide container restores a user-preferred width.
    let restored = graph_legend_width(wide, 320.0);
    assert!((restored - 320.0).abs() < f32::EPSILON);
}

#[test]
fn graph_legend_aligns_description_column_and_skips_unreadable_strip()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::i18n::{Language, LanguageSettings};

    let mut app = seeded_graph_app()?;
    app.map.panel.legend_open = true;
    let mut time = 1.0;

    for (lang, labels) in [
        (
            Language::English,
            [
                "One domain (host)",
                "Page loads resource (caller → target)",
                "Select area / move selection",
                "Select host",
            ],
        ),
        (
            Language::Korean,
            [
                "도메인(호스트) 하나",
                "페이지 리소스 호출 (참조 → 대상)",
                "영역 선택 / 선택 이동",
                "호스트 선택",
            ],
        ),
    ] {
        app.layout.language = LanguageSettings::fixed(lang);
        let out = settle_graph_frames(&mut app, Layout::WINDOW, &mut time, 3);
        let drawn = collect_text_shapes(&out.shapes);
        let mut xs = Vec::new();
        for label in labels {
            let left = drawn
                .iter()
                .find(|item| item.text == label)
                .ok_or_else(|| format!("missing legend description {label:?}"))?
                .rect
                .left();
            xs.push((label, left));
        }
        let baseline = xs.first().ok_or("missing baseline legend description")?.1;
        for (label, left) in xs {
            assert!(
                (left - baseline).abs() <= 1.0,
                "{lang:?}: {label:?} left {left} misaligned with baseline {baseline}"
            );
        }
    }

    // The detail split leaves too little room to dock a legend at minimum window width.
    app.layout.language = LanguageSettings::fixed(Language::English);
    let tiny = Layout::MIN_WINDOW;
    let out = settle_graph_frames(&mut app, tiny, &mut time, 3);
    let drawn = collect_text_shapes(&out.shapes);
    assert!(!drawn.iter().any(|item| item.text == "One domain (host)"));
    let canvas = clip_rect_for_text(&out.shapes, "app.example.test")
        .ok_or("missing graph canvas clip rect in tiny window")?;
    assert!(canvas.width() >= Layout::GRAPH_CANVAS_MIN);
    Ok(())
}

pub(super) fn seeded_graph_app() -> Result<InspectorApp, Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let mut url_map = UrlMap::new();
    seed_synthetic_map_data(&mut url_map)?;
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(url_map));
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = super::MapSubView::Graph;
    Ok(app)
}

pub(super) fn settle_graph_frames(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: &mut f64,
    frames: usize,
) -> egui::FullOutput {
    let mut out = run_app_frame(app, size, *time, Vec::new());
    for _ in 0..frames {
        *time += 0.05;
        out = run_app_frame(app, size, *time, Vec::new());
    }
    out
}

fn graph_label(out: &egui::FullOutput, host: &str) -> Option<egui::Pos2> {
    collect_text_shapes(&out.shapes)
        .into_iter()
        .find(|item| item.text == host)
        .map(|item| item.rect.center())
}

fn graph_node_radii(out: &egui::FullOutput, canvas: egui::Rect) -> Vec<f32> {
    fn visit(shape: &egui::Shape, radii: &mut Vec<f32>) {
        match shape {
            egui::Shape::Circle(circle) => radii.push(circle.radius),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, radii);
                }
            }
            _ => {}
        }
    }
    let mut radii = Vec::new();
    for shape in &out.shapes {
        if shape.clip_rect == canvas {
            visit(&shape.shape, &mut radii);
        }
    }
    radii.sort_by(f32::total_cmp);
    radii
}

fn node_outline_width(out: &egui::FullOutput, center: egui::Pos2) -> Option<f32> {
    fn visit(shape: &egui::Shape, center: egui::Pos2) -> Option<f32> {
        match shape {
            egui::Shape::Circle(circle) if circle.center.distance(center) < 1.0 => {
                (circle.stroke.width > 0.0).then_some(circle.stroke.width)
            }
            egui::Shape::Vec(items) => items.iter().find_map(|item| visit(item, center)),
            _ => None,
        }
    }
    out.shapes
        .iter()
        .find_map(|clipped| visit(&clipped.shape, center))
}

fn seeded_graph_app_with_offscreen_host() -> Result<InspectorApp, Box<dyn std::error::Error>> {
    let mut app = seeded_graph_app()?;
    let mut url_map = UrlMap::new();
    seed_synthetic_map_data(&mut url_map)?;
    for index in 0..28 {
        let url = format!("https://a{index:02}.example.test/");
        let target = http_inspector_app::analysis::url::parse_url(&url).ok_or("valid URL")?;
        let _ = url_map.observe(http_inspector_app::analysis::url_map::ObservedInput {
            target,
            method: http::Method::GET,
            status: http_inspector_app::analysis::url_map::StatusBucket::S2xx,
            content_type: None,
            bytes: 1,
            duration: None,
            started_at: std::time::SystemTime::UNIX_EPOCH,
            referer: None,
            origin_header: None,
            redirect_location: None,
        });
    }
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(url_map));
    Ok(app)
}

#[test]
fn graph_selection_keeps_detail_and_reveals_tree_row() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = seeded_graph_app_with_offscreen_host()?;
    let size = Layout::WINDOW;
    let mut time = 1.0;
    app.map.panel.sub_view = super::MapSubView::Tree;
    let tree_before = settle_graph_frames(&mut app, size, &mut time, 2);
    assert!(
        !collect_text_shapes(&tree_before.shapes)
            .iter()
            .any(|item| item.text == "https://app.example.test")
    );
    app.map.panel.sub_view = super::MapSubView::Graph;
    let before = settle_graph_frames(&mut app, size, &mut time, 40);
    let canvas = clip_rect_for_text(&before.shapes, "app.example.test").ok_or("graph canvas")?;
    let node = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "app.example.test")
        .ok_or("graph node")?;
    assert_eq!(node_outline_width(&before, node), Some(1.0));

    click_point(&mut app, size, &mut time, node);
    assert_eq!(app.map.panel.sub_view, super::MapSubView::Graph);
    assert_eq!(
        app.map.panel.selected.as_ref().map(|key| key.origin.host()),
        Some("app.example.test")
    );
    time += 0.05;
    let selected = run_app_frame(
        &mut app,
        size,
        time,
        vec![egui::Event::PointerMoved(egui::pos2(4.0, 4.0))],
    );
    let drawn = collect_text_shapes(&selected.shapes);
    assert!(
        drawn
            .iter()
            .any(|item| item.text == "https://app.example.test")
    );
    assert_eq!(node_outline_width(&selected, node), Some(1.5));

    let tree_tab = drawn
        .iter()
        .find(|item| item.text == "Tree")
        .ok_or("Tree tab")?
        .rect
        .center();
    click_point(&mut app, size, &mut time, tree_tab);
    assert_eq!(app.map.panel.sub_view, super::MapSubView::Tree);
    time += 0.05;
    let tree = run_app_frame(&mut app, size, time, Vec::new());
    let tree_text = collect_text_shapes(&tree.shapes);
    assert!(
        tree_text.iter().any(|item| {
            item.text == "https://app.example.test" && item.rect.left() < canvas.right()
        }),
        "Tree row not visible: {:?}",
        tree_text.iter().map(|item| &item.text).collect::<Vec<_>>()
    );
    assert_eq!(
        app.map.panel.selected.as_ref().map(|key| key.origin.host()),
        Some("app.example.test")
    );
    Ok(())
}

#[test]
fn graph_hidden_host_detail_and_background_clicks() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = seeded_graph_app()?;
    app.map.panel.filter.host_query = "api.example.test".to_owned();
    let size = Layout::WINDOW;
    let mut time = 1.0;
    let before = settle_graph_frames(&mut app, size, &mut time, 40);
    let canvas = clip_rect_for_text(&before.shapes, "app.example.test").ok_or("graph canvas")?;
    let node = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "app.example.test")
        .ok_or("graph node")?;
    click_point(&mut app, size, &mut time, node);
    time += 0.05;
    let selected = run_app_frame(&mut app, size, time, Vec::new());
    assert_eq!(app.map.panel.filter.host_query, "api.example.test");
    assert!(
        collect_text_shapes(&selected.shapes)
            .iter()
            .any(|item| item.text == "https://app.example.test")
    );

    drag_point(
        &mut app,
        size,
        &mut time,
        node,
        node + egui::vec2(24.0, 12.0),
    );
    assert_eq!(
        app.map.panel.selected.as_ref().map(|key| key.origin.host()),
        Some("app.example.test")
    );
    let blank = egui::pos2(canvas.left() + 20.0, canvas.top() + 20.0);
    drag_point(
        &mut app,
        size,
        &mut time,
        blank,
        blank + egui::vec2(30.0, 20.0),
    );
    assert!(app.map.panel.selected.is_none());
    click_point(&mut app, size, &mut time, blank);
    assert!(app.map.panel.selected.is_none());
    time += 0.05;
    let empty = run_app_frame(&mut app, size, time, Vec::new());
    assert!(
        collect_text_shapes(&empty.shapes)
            .iter()
            .any(|item| item.text == crate::i18n::Language::English.map().no_node_selected)
    );
    Ok(())
}

#[test]
fn graph_wheel_zoom_changes_spacing_without_scaling_nodes() -> Result<(), Box<dyn std::error::Error>>
{
    let mut app = seeded_graph_app()?;
    let size = Layout::WINDOW;
    let mut time = 1.0;
    let before = settle_graph_frames(&mut app, size, &mut time, 40);
    let canvas =
        clip_rect_for_text(&before.shapes, "app.example.test").ok_or("missing graph canvas")?;
    let first = graph_label(&before, "app.example.test").ok_or("missing app label")?;
    let second = graph_label(&before, "api.example.test").ok_or("missing api label")?;
    let baseline_distance = first.distance(second);
    let baseline_radii = graph_node_radii(&before, canvas);
    assert_ne!(baseline_radii.len(), 0);

    time += 0.05;
    let _ = run_app_frame(
        &mut app,
        size,
        time,
        vec![
            egui::Event::PointerMoved(canvas.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 450.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            },
        ],
    );
    let after = settle_graph_frames(&mut app, size, &mut time, 5);
    let first = graph_label(&after, "app.example.test").ok_or("missing zoomed app label")?;
    let second = graph_label(&after, "api.example.test").ok_or("missing zoomed api label")?;
    assert!(first.distance(second) > baseline_distance * 1.5);
    assert_eq!(graph_node_radii(&after, canvas), baseline_radii);
    assert!(app.map.panel.viewport().0 > 1.5);
    let zoom = app.map.panel.viewport().0;
    time += 0.05;
    let _ = run_app_frame(
        &mut app,
        size,
        time,
        vec![
            egui::Event::PointerMoved(egui::pos2(20.0, 20.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -450.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            },
        ],
    );
    assert_eq!(app.map.panel.viewport().0, zoom);
    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one egui interaction sequence checks state across zoom, pan, drag, click, and reset"
)]
fn graph_pan_node_drag_click_and_resets() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = seeded_graph_app()?;
    let size = Layout::WINDOW;
    let mut time = 1.0;
    let out = settle_graph_frames(&mut app, size, &mut time, 40);
    let canvas =
        clip_rect_for_text(&out.shapes, "app.example.test").ok_or("missing graph canvas")?;
    time += 0.05;
    let _ = run_app_frame(
        &mut app,
        size,
        time,
        vec![
            egui::Event::PointerMoved(canvas.center()),
            egui::Event::Zoom(2.0),
        ],
    );
    assert!(app.map.panel.viewport().0 > 1.5);
    let zoomed = settle_graph_frames(&mut app, size, &mut time, 1);
    let first_before = graph_label(&zoomed, "app.example.test").ok_or("missing app label")?;
    let second_before = graph_label(&zoomed, "api.example.test").ok_or("missing api label")?;
    let before = app.map.panel.graph_node_coords();
    let blank = egui::pos2(canvas.left() + 20.0, canvas.top() + 20.0);
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, vec![space_event(true)]);
    drag_point(
        &mut app,
        size,
        &mut time,
        blank,
        blank + egui::vec2(50.0, 30.0),
    );
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, vec![space_event(false)]);
    assert_eq!(app.map.panel.graph_node_coords(), before);
    assert!(app.map.panel.viewport().1.length() > 0.0);
    time += 0.05;
    let panned = run_app_frame(&mut app, size, time, Vec::new());
    let first_after = graph_label(&panned, "app.example.test").ok_or("missing panned app label")?;
    let second_after =
        graph_label(&panned, "api.example.test").ok_or("missing panned api label")?;
    let first_shift = first_after - first_before;
    let second_shift = second_after - second_before;
    assert!((first_shift.x - 50.0).abs() < 1.0);
    assert!((first_shift.y - 30.0).abs() < 1.0);
    assert!((first_shift.x - second_shift.x).abs() < 1.0);
    assert!((first_shift.y - second_shift.y).abs() < 1.0);

    let node = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "app.example.test")
        .ok_or("missing app node")?;
    drag_point(
        &mut app,
        size,
        &mut time,
        node,
        node + egui::vec2(30.0, 15.0),
    );
    assert_ne!(app.map.panel.graph_node_coords(), before);
    let pan = app.map.panel.viewport();
    assert!(pan.1.length() > 0.0);

    app.map.panel.sub_view = super::MapSubView::Tree;
    app.map.panel.sub_view = super::MapSubView::Graph;
    assert_eq!(app.map.panel.viewport(), pan);
    let node = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "app.example.test")
        .ok_or("missing panned app node")?;
    click_point(&mut app, size, &mut time, node);
    assert_eq!(app.map.panel.sub_view, super::MapSubView::Graph);
    assert_eq!(
        app.map.panel.selected.as_ref().map(|key| key.origin.host()),
        Some("app.example.test")
    );
    time += 0.4;
    let _ = run_app_frame(&mut app, size, time, Vec::new());
    click_point(&mut app, size, &mut time, blank);
    click_point(&mut app, size, &mut time, blank);
    assert_eq!(app.map.panel.viewport(), (1.0, egui::Vec2::ZERO));

    time += 0.05;
    let _ = run_app_frame(
        &mut app,
        size,
        time,
        vec![
            egui::Event::PointerMoved(canvas.center()),
            egui::Event::Zoom(2.0),
        ],
    );
    let relayout_out = settle_graph_frames(&mut app, size, &mut time, 1);
    let relayout = collect_text_shapes(&relayout_out.shapes)
        .into_iter()
        .find(|item| item.text == "Relayout")
        .ok_or("missing Relayout button")?
        .rect
        .center();
    click_point(&mut app, size, &mut time, relayout);
    assert_eq!(app.map.panel.viewport(), (1.0, egui::Vec2::ZERO));
    time += 0.05;
    let _ = run_app_frame(
        &mut app,
        size,
        time,
        vec![
            egui::Event::PointerMoved(canvas.center()),
            egui::Event::Zoom(2.0),
        ],
    );
    app.map.panel.clear();
    assert_eq!(app.map.panel.viewport(), (1.0, egui::Vec2::ZERO));
    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one egui interaction sequence checks toggle, group drag, marquee, and Tree transition"
)]
fn graph_multi_select_marquee_and_group_drag() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = seeded_graph_app()?;
    let size = Layout::WINDOW;
    let mut time = 1.0;
    let out = settle_graph_frames(&mut app, size, &mut time, 40);
    let canvas = clip_rect_for_text(&out.shapes, "app.example.test").ok_or("graph canvas")?;
    let first = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "app.example.test")
        .ok_or("first node")?;
    let second = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "api.example.test")
        .ok_or("second node")?;
    click_point(&mut app, size, &mut time, first);
    click_point_with_modifiers(&mut app, size, &mut time, second, egui::Modifiers::SHIFT);
    assert_eq!(app.map.panel.graph_selected_hosts().len(), 2);
    assert!(app.map.panel.selected.is_none());
    click_point_with_modifiers(&mut app, size, &mut time, second, egui::Modifiers::COMMAND);
    assert_eq!(app.map.panel.graph_selected_hosts().len(), 1);
    click_point_with_modifiers(&mut app, size, &mut time, second, egui::Modifiers::SHIFT);

    let before = app.map.panel.graph_node_coords();
    drag_point(
        &mut app,
        size,
        &mut time,
        first,
        first + egui::vec2(24.0, 12.0),
    );
    let after = app.map.panel.graph_node_coords();
    let position = |nodes: &[(String, f32, f32)], host: &str| {
        nodes
            .iter()
            .find(|(name, _, _)| name == host)
            .map(|(_, x, y)| (*x, *y))
    };
    let (a_x, a_y) = position(&before, "app.example.test").ok_or("first before")?;
    let (b_x, b_y) = position(&before, "api.example.test").ok_or("second before")?;
    let (first_x, first_y) = position(&after, "app.example.test").ok_or("first after")?;
    let (second_x, second_y) = position(&after, "api.example.test").ok_or("second after")?;
    assert!((first_x - a_x).abs() > 0.01);
    assert!(((first_x - a_x) - (second_x - b_x)).abs() < 1e-4);
    assert!(((first_y - a_y) - (second_y - b_y)).abs() < 1e-4);

    let blank = egui::pos2(canvas.left() + 5.0, canvas.top() + 5.0);
    time += 0.05;
    let _ = run_app_frame(
        &mut app,
        size,
        time,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(app.map.panel.graph_selected_hosts().is_empty());
    drag_point(
        &mut app,
        size,
        &mut time,
        blank,
        egui::pos2(canvas.right() - 5.0, canvas.bottom() - 5.0),
    );
    assert!(
        app.map
            .panel
            .graph_selected_hosts()
            .contains("app.example.test")
    );
    assert!(
        app.map
            .panel
            .graph_selected_hosts()
            .contains("api.example.test")
    );
    time += 0.05;
    let out = run_app_frame(&mut app, size, time, Vec::new());
    let tree_tab = collect_text_shapes(&out.shapes)
        .into_iter()
        .find(|item| item.text == "Tree")
        .ok_or("Tree tab")?
        .rect
        .center();
    click_point(&mut app, size, &mut time, tree_tab);
    assert_eq!(app.map.panel.sub_view, super::MapSubView::Tree);
    assert!(app.map.panel.selected.is_none());
    Ok(())
}

#[test]
fn graph_multi_selection_stays_cleared_after_tree_round_trip()
-> Result<(), Box<dyn std::error::Error>> {
    let mut app = seeded_graph_app()?;
    let size = Layout::WINDOW;
    let mut time = 1.0;
    let out = settle_graph_frames(&mut app, size, &mut time, 40);
    let canvas = clip_rect_for_text(&out.shapes, "app.example.test").ok_or("graph canvas")?;
    for (host, modifiers) in [
        ("app.example.test", egui::Modifiers::NONE),
        ("api.example.test", egui::Modifiers::SHIFT),
    ] {
        let pos = app
            .map
            .panel
            .graph_node_screen_pos(canvas, host)
            .ok_or("graph node")?;
        click_point_with_modifiers(&mut app, size, &mut time, pos, modifiers);
    }
    assert_eq!(app.map.panel.graph_selected_hosts().len(), 2);

    for (label, expected_view) in [
        ("Tree", super::MapSubView::Tree),
        ("Graph", super::MapSubView::Graph),
    ] {
        time += 0.05;
        let out = run_app_frame(&mut app, size, time, Vec::new());
        let tab = collect_text_shapes(&out.shapes)
            .into_iter()
            .find(|item| item.text == label)
            .ok_or("Map view tab")?
            .rect
            .center();
        click_point(&mut app, size, &mut time, tab);
        assert_eq!(app.map.panel.sub_view, expected_view);
        assert!(app.map.panel.selected.is_none());
        assert!(app.map.panel.graph_selected_hosts().is_empty());
    }
    Ok(())
}

#[test]
fn graph_selection_menu_hides_isolates_and_restores_domains()
-> Result<(), Box<dyn std::error::Error>> {
    let mut app = seeded_graph_app()?;
    let size = Layout::WINDOW;
    let mut time = 1.0;
    let out = settle_graph_frames(&mut app, size, &mut time, 40);
    let canvas = clip_rect_for_text(&out.shapes, "app.example.test").ok_or("graph canvas")?;
    let first = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "app.example.test")
        .ok_or("first node")?;
    let second = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "api.example.test")
        .ok_or("second node")?;
    let click_label = |app: &mut InspectorApp,
                       time: &mut f64,
                       label: &str|
     -> Result<(), Box<dyn std::error::Error>> {
        *time += 0.05;
        let out = run_app_frame(app, size, *time, Vec::new());
        let pos = collect_text_shapes(&out.shapes)
            .into_iter()
            .find(|item| item.text == label)
            .ok_or_else(|| format!("missing {label}"))?
            .rect
            .center();
        click_point(app, size, time, pos);
        Ok(())
    };
    click_point(&mut app, size, &mut time, first);
    click_point_with_modifiers(&mut app, size, &mut time, second, egui::Modifiers::SHIFT);
    click_label(&mut app, &mut time, "Selection ▼")?;
    click_label(&mut app, &mut time, "Hide selected")?;
    assert!(app.map.panel.graph_selected_hosts().is_empty());
    assert_eq!(app.map.panel.graph_hidden_hosts().len(), 2);
    time += 0.05;
    let out = run_app_frame(&mut app, size, time, Vec::new());
    assert!(
        collect_text_shapes(&out.shapes)
            .iter()
            .any(|item| item.text == "2 hidden")
    );
    click_label(&mut app, &mut time, "Show all")?;
    assert!(app.map.panel.graph_hidden_hosts().is_empty());

    click_point(&mut app, size, &mut time, first);
    click_label(&mut app, &mut time, "Selection ▼")?;
    click_label(&mut app, &mut time, "Isolate")?;
    assert!(
        app.map
            .panel
            .graph_selected_hosts()
            .contains("app.example.test")
    );
    assert!(!app.map.panel.graph_hidden_hosts().is_empty());
    click_label(&mut app, &mut time, "Show all")?;
    assert!(app.map.panel.graph_hidden_hosts().is_empty());
    assert!(
        app.map
            .panel
            .graph_selected_hosts()
            .contains("app.example.test")
    );
    click_label(&mut app, &mut time, "Selection ▼")?;
    click_label(&mut app, &mut time, "Fit selection")?;
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, Vec::new());
    assert!(app.map.panel.viewport().0 > 1.0);
    click_label(&mut app, &mut time, "Selection ▼")?;
    click_label(&mut app, &mut time, "Add neighbors")?;
    assert!(app.map.panel.graph_selected_hosts().len() > 1);
    Ok(())
}

#[test]
fn isolated_graph_keeps_selection_label_visible_with_hidden_status()
-> Result<(), Box<dyn std::error::Error>> {
    let mut app = seeded_graph_app()?;
    let size = [1400.0, 900.0];
    let mut time = 1.0;
    let out = settle_graph_frames(&mut app, size, &mut time, 40);
    let canvas = clip_rect_for_text(&out.shapes, "app.example.test").ok_or("graph canvas")?;
    let node = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "app.example.test")
        .ok_or("node")?;
    click_point(&mut app, size, &mut time, node);
    let click_label = |app: &mut InspectorApp,
                       time: &mut f64,
                       label: &str|
     -> Result<(), Box<dyn std::error::Error>> {
        *time += 0.05;
        let out = run_app_frame(app, size, *time, Vec::new());
        let pos = collect_text_shapes(&out.shapes)
            .into_iter()
            .find(|item| item.text == label)
            .ok_or_else(|| format!("missing {label}"))?
            .rect
            .center();
        click_point(app, size, time, pos);
        Ok(())
    };
    click_label(&mut app, &mut time, "Selection ▼")?;
    click_label(&mut app, &mut time, "Isolate")?;
    assert!(!app.map.panel.graph_hidden_hosts().is_empty());
    for viewport in [size, Layout::MIN_WINDOW] {
        time += 0.05;
        let out = run_app_frame(&mut app, viewport, time, Vec::new());
        let drawn = collect_text_shapes(&out.shapes);
        assert!(drawn.iter().any(|item| item.text == "Show all"));
        assert!(drawn.iter().any(|item| item.text.ends_with(" hidden")));
        assert!(
            text_fits_clip(&out.shapes, "Selection ▼"),
            "Selection label clipped at {viewport:?}"
        );
    }
    Ok(())
}

#[test]
fn space_pressed_in_host_filter_does_not_start_graph_pan() -> Result<(), Box<dyn std::error::Error>>
{
    let mut app = seeded_graph_app()?;
    let size = Layout::WINDOW;
    let mut time = 1.0;
    let out = settle_graph_frames(&mut app, size, &mut time, 40);
    let canvas = clip_rect_for_text(&out.shapes, "app.example.test").ok_or("graph canvas")?;
    let filter = collect_text_shapes(&out.shapes)
        .into_iter()
        .find(|item| item.text == "Filter hosts")
        .ok_or("host filter")?
        .rect
        .center();
    click_point(&mut app, size, &mut time, filter);
    assert!(!crate::app::request_shortcuts_allowed(&app.context));
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, vec![space_event(true)]);
    let before = app.map.panel.viewport();
    let blank = egui::pos2(canvas.left() + 5.0, canvas.top() + 5.0);
    drag_point(
        &mut app,
        size,
        &mut time,
        blank,
        blank + egui::vec2(45.0, 30.0),
    );
    assert_eq!(app.map.panel.viewport(), before);
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, vec![space_event(false)]);
    Ok(())
}

const REQUIRED_LEGEND_LABELS: &[&str] = &[
    "Node",
    "One domain (host)",
    "Node size",
    "Request count (log scale)",
    "1st-party",
    "3rd-party",
    "Referer",
    "Origin (CORS)",
    "Redirect (3xx)",
    "Active",
    "Self-loop",
    "Drag",
    "Click",
    "Space + drag",
];

#[test]
fn graph_legend_hidden_in_tree_and_toggles_docked_panel() -> Result<(), Box<dyn std::error::Error>>
{
    let mut app = seeded_graph_app()?;
    app.map.panel.sub_view = super::MapSubView::Tree;
    let tree_drawn = render_settled(&mut app, Layout::WINDOW);
    assert!(!tree_drawn.iter().any(|item| item.text == "Legend"));
    assert!(
        !tree_drawn
            .iter()
            .any(|item| item.text == "One domain (host)")
    );

    app.map.panel.sub_view = super::MapSubView::Graph;
    app.map.panel.legend_open = false;
    assert!(!app.map.panel.legend_open);
    let size = Layout::WINDOW;
    let mut time = 1.0;
    let closed_out = settle_graph_frames(&mut app, size, &mut time, 4);
    let closed_drawn = collect_text_shapes(&closed_out.shapes);
    assert!(
        !closed_drawn
            .iter()
            .any(|item| item.text == "One domain (host)")
    );
    let closed_canvas = clip_rect_for_text(&closed_out.shapes, "app.example.test")
        .ok_or("missing graph node clip rect while legend is closed")?;
    let graph_pane_width = closed_canvas.width();
    assert!(graph_pane_width >= Layout::GRAPH_CANVAS_MIN);
    assert!(graph_pane_width < size[0] - 16.0);

    let legend_button = closed_drawn
        .iter()
        .find(|item| item.text == "Legend")
        .ok_or("missing Legend toggle button")?
        .rect
        .center();
    click_point(&mut app, size, &mut time, legend_button);
    assert!(app.map.panel.legend_open);

    time += 0.05;
    let open_out = run_app_frame(&mut app, size, time, Vec::new());
    let open_drawn = collect_text_shapes(&open_out.shapes);
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
    assert_no_text_overlap(&open_drawn, viewport, "graph-legend-open@1280x820");

    let open_canvas = clip_rect_for_text(&open_out.shapes, "app.example.test")
        .ok_or("missing graph node clip rect while legend is open")?;
    let legend_clip = clip_rect_for_text(&open_out.shapes, "One domain (host)")
        .ok_or("missing legend description clip rect")?;
    let expected_open_canvas = graph_pane_width - Layout::GRAPH_LEGEND_DEFAULT_WIDTH;
    assert!((open_canvas.width() - expected_open_canvas).abs() < 2.0);
    assert!(legend_clip.left() >= open_canvas.right());
    for required in REQUIRED_LEGEND_LABELS {
        assert!(
            open_drawn.iter().any(|item| item.text == *required),
            "missing legend entry {required:?}"
        );
    }

    // Light and Dark themes keep the exact same split geometry (D22).
    app.context.set_theme(egui::Theme::Light);
    time += 0.05;
    let light_out = run_app_frame(&mut app, size, time, Vec::new());
    let light_canvas = clip_rect_for_text(&light_out.shapes, "app.example.test")
        .ok_or("missing light graph canvas clip rect")?;
    assert!((light_canvas.width() - open_canvas.width()).abs() < f32::EPSILON);
    Ok(())
}

#[test]
fn graph_legend_resize_and_toggle_preserve_graph_state() -> Result<(), Box<dyn std::error::Error>> {
    use crate::map::EdgeVisibility;
    use http_inspector_app::analysis::url::OriginKey;
    use http_inspector_app::analysis::url_map::ViewNodeKey;

    let mut app = seeded_graph_app()?;
    app.map.panel.legend_open = false;
    let selected = ViewNodeKey {
        origin: OriginKey::new("https", "app.example.test", None),
        path: Vec::new(),
    };
    app.map.panel.selected = Some(selected.clone());
    let custom_visibility = EdgeVisibility {
        referer: true,
        origin: false,
        redirect: true,
    };
    app.map.panel.set_edge_visibility(custom_visibility);

    let size = Layout::WINDOW;
    let mut time = 1.0;
    let closed_out = settle_graph_frames(&mut app, size, &mut time, 40);
    let closed_canvas = clip_rect_for_text(&closed_out.shapes, "app.example.test")
        .ok_or("missing closed graph canvas clip rect")?;
    let legend_button = collect_text_shapes(&closed_out.shapes)
        .into_iter()
        .find(|item| item.text == "Legend")
        .ok_or("missing Legend toggle button")?
        .rect
        .center();

    time += 0.05;
    let _ = run_app_frame(
        &mut app,
        size,
        time,
        vec![
            egui::Event::PointerMoved(closed_canvas.center()),
            egui::Event::Zoom(1.5),
        ],
    );

    let baseline_coords = app.map.panel.graph_node_coords();
    let baseline_viewport = app.map.panel.viewport();
    assert!(baseline_viewport.0 > 1.0);
    assert_ne!(baseline_coords.len(), 0);
    app.map.panel.set_dragged_node(Some(0));

    click_point(&mut app, size, &mut time, legend_button);
    time += 0.05;
    let open_out = run_app_frame(&mut app, size, time, Vec::new());
    let open_canvas = clip_rect_for_text(&open_out.shapes, "app.example.test")
        .ok_or("missing open graph canvas clip rect")?;

    let split_x = open_canvas.right();
    let (drag_delay, release_delay) = drag_point(
        &mut app,
        size,
        &mut time,
        egui::pos2(split_x, 360.0),
        egui::pos2(split_x - 60.0, 360.0),
    );
    assert_eq!(drag_delay, Duration::ZERO);
    assert_eq!(release_delay, Duration::ZERO);
    time += 0.05;
    let widened_out = run_app_frame(&mut app, size, time, Vec::new());
    let widened_canvas = clip_rect_for_text(&widened_out.shapes, "app.example.test")
        .ok_or("missing widened graph canvas clip rect")?;
    assert!(widened_canvas.width() < open_canvas.width() - 40.0);
    let custom_width = app.map.panel.legend_width;
    assert!(custom_width > Layout::GRAPH_LEGEND_DEFAULT_WIDTH + 40.0);

    click_point(&mut app, size, &mut time, legend_button);
    assert!(!app.map.panel.legend_open);
    time += 0.05;
    let reclosed_out = run_app_frame(&mut app, size, time, Vec::new());
    let reclosed_canvas = clip_rect_for_text(&reclosed_out.shapes, "app.example.test")
        .ok_or("missing reclosed graph canvas clip rect")?;
    assert!((reclosed_canvas.width() - closed_canvas.width()).abs() < 1.0);

    click_point(&mut app, size, &mut time, legend_button);
    assert!(app.map.panel.legend_open);
    assert!((app.map.panel.legend_width - custom_width).abs() < f32::EPSILON);

    assert_eq!(app.map.panel.graph_node_coords(), baseline_coords);
    assert_eq!(app.map.panel.selected, Some(selected));
    assert_eq!(app.map.panel.edge_visibility(), custom_visibility);
    assert_eq!(app.map.panel.dragged_node(), Some(0));
    assert_eq!(app.map.panel.viewport(), baseline_viewport);
    Ok(())
}

#[test]
fn graph_legend_narrow_window_keeps_minimum_canvas_without_overlap()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::i18n::{Language, LanguageSettings};

    let mut app = seeded_graph_app()?;
    app.map.panel.legend_open = true;
    let min_viewport = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );
    let mut time = 1.0;
    for (lang, label) in [(Language::English, "en"), (Language::Korean, "ko")] {
        app.layout.language = LanguageSettings::fixed(lang);
        let out = settle_graph_frames(&mut app, Layout::MIN_WINDOW, &mut time, 3);
        let drawn = collect_text_shapes(&out.shapes);
        assert_no_text_overlap(
            &drawn,
            min_viewport,
            &format!("graph-legend-{label}@640x420"),
        );
        let canvas = clip_rect_for_text(&out.shapes, "app.example.test")
            .ok_or("missing narrow graph canvas clip rect")?;
        assert!(
            canvas.width() >= Layout::GRAPH_CANVAS_MIN,
            "{label}: narrow canvas width {} dropped below {}",
            canvas.width(),
            Layout::GRAPH_CANVAS_MIN
        );
    }
    app.layout.language = LanguageSettings::fixed(Language::English);
    let out = settle_graph_frames(&mut app, Layout::MIN_WINDOW, &mut time, 1);
    let narrow_text = collect_text_shapes(&out.shapes);
    let overflow = narrow_text
        .iter()
        .find(|item| item.text == "Actions ▼")
        .ok_or_else(|| {
            format!(
                "compact graph actions: {:?}",
                narrow_text
                    .iter()
                    .map(|item| &item.text)
                    .collect::<Vec<_>>()
            )
        })?
        .rect
        .center();
    click_point(&mut app, Layout::MIN_WINDOW, &mut time, overflow);
    time += 0.05;
    let menu = run_app_frame(&mut app, Layout::MIN_WINDOW, time, Vec::new());
    assert!(
        collect_text_shapes(&menu.shapes)
            .iter()
            .any(|item| item.text == "Relayout")
    );
    Ok(())
}

#[test]
fn graph_legend_toggle_and_labels_are_accessible() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    app.context.enable_accesskit();
    let mut url_map = UrlMap::new();
    seed_synthetic_map_data(&mut url_map)?;
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(url_map));
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = super::MapSubView::Graph;
    app.map.panel.legend_open = false;

    let collect_tree = |app: &mut InspectorApp| -> Result<egui::accesskit::TreeUpdate, String> {
        let viewport = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(Layout::WINDOW[0], Layout::WINDOW[1]),
        );
        let mut update = None;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            };
            let mut out = app.context.clone().run_ui(input, |ui| {
                egui::CentralPanel::default()
                    .show(ui, |ui| app.render_ui(ui, &eframe::Frame::_new_kittest()));
            });
            out.textures_delta.clear();
            update = out.platform_output.accesskit_update;
        }
        update.ok_or_else(|| "missing accesskit update".to_owned())
    };

    let closed_tree = collect_tree(&mut app)?;
    let (_, closed_toggle) = closed_tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == egui::Role::Button && node.label() == Some("Legend"))
        .ok_or("missing accessible Legend toggle button while closed")?;
    assert_eq!(
        closed_toggle.toggled(),
        Some(egui::accesskit::Toggled::False)
    );

    app.map.panel.legend_open = true;
    let open_tree = collect_tree(&mut app)?;
    let (_, open_toggle) = open_tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == egui::Role::Button && node.label() == Some("Legend"))
        .ok_or("missing accessible Legend toggle button while open")?;
    assert_eq!(open_toggle.toggled(), Some(egui::accesskit::Toggled::True));

    for expected in [
        "One domain (host)",
        "Request count (log scale)",
        "Solid border · same eTLD+1",
        "Dashed border · other eTLD+1",
        "Page loads resource (caller → target)",
        "Cross-origin request (Origin header)",
        "3xx response Location target",
        "Hovered or selected host",
        "Same-domain relation",
        "Select area / move selection",
        "Select host",
        "Pan",
    ] {
        assert!(
            open_tree
                .nodes
                .iter()
                .any(|(_, node)| node.role() == egui::Role::Label && node.value() == Some(expected)),
            "missing accessible legend label {expected:?}"
        );
    }

    Ok(())
}

#[test]
fn graph_legend_defaults_open_and_persists_closed_state_across_sub_views()
-> Result<(), Box<dyn std::error::Error>> {
    assert!(crate::map::MapPanel::new().legend_open);

    let mut app = seeded_graph_app()?;
    app.map.panel.sub_view = super::MapSubView::Tree;
    let _ = render_settled(&mut app, Layout::WINDOW);

    app.map.panel.sub_view = super::MapSubView::Graph;
    assert!(app.map.panel.legend_open);
    let size = Layout::WINDOW;
    let mut time = 1.0;
    let open_out = settle_graph_frames(&mut app, size, &mut time, 4);
    let open_drawn = collect_text_shapes(&open_out.shapes);
    assert!(
        open_drawn
            .iter()
            .any(|item| item.text == "One domain (host)"),
        "expected legend panel to be open on first Graph view"
    );

    let legend_button = open_drawn
        .iter()
        .find(|item| item.text == "Legend")
        .ok_or("missing Legend toggle button")?
        .rect
        .center();
    click_point(&mut app, size, &mut time, legend_button);
    assert!(!app.map.panel.legend_open);

    app.map.panel.sub_view = super::MapSubView::Tree;
    let _ = settle_graph_frames(&mut app, size, &mut time, 2);
    app.map.panel.sub_view = super::MapSubView::Graph;
    assert!(!app.map.panel.legend_open);
    let closed_out = settle_graph_frames(&mut app, size, &mut time, 3);
    let closed_drawn = collect_text_shapes(&closed_out.shapes);
    assert!(
        !closed_drawn
            .iter()
            .any(|item| item.text == "One domain (host)"),
        "expected closed legend state to persist across Tree <-> Graph switches"
    );

    // At minimum window width, the legend stays closed while the detail pane remains visible.
    let mut narrow_app = seeded_graph_app()?;
    assert!(narrow_app.map.panel.legend_open);
    let tiny = Layout::MIN_WINDOW;
    let mut narrow_time = 1.0;
    let narrow_out = settle_graph_frames(&mut narrow_app, tiny, &mut narrow_time, 3);
    let narrow_drawn = collect_text_shapes(&narrow_out.shapes);
    assert!(
        !narrow_drawn
            .iter()
            .any(|item| item.text == "One domain (host)"),
        "expected legend to stay undocked when window is too narrow"
    );
    let narrow_canvas = clip_rect_for_text(&narrow_out.shapes, "app.example.test")
        .ok_or("missing narrow graph canvas clip rect")?;
    assert!(narrow_canvas.width() >= Layout::GRAPH_CANVAS_MIN);

    Ok(())
}
