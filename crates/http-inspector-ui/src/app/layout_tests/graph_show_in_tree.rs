//! Rendered Show in Tree navigation and narrow header labels.

use super::map::seed_synthetic_map_data;
use super::support::{collect_text_shapes, render_settled, run_app_frame, test_app};
use crate::app::{InspectorApp, Layout, MainView};
use crate::i18n::{Language, LanguageSettings};
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2};
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url_map::UrlMap;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn seeded_graph_app(language: Language) -> TestResultApp {
    let mut app = test_app(egui::Context::default());
    let mut map = UrlMap::new();
    seed_synthetic_map_data(&mut map)?;
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(map));
    app.layout.main_view = MainView::Map;
    app.layout.language = LanguageSettings::fixed(language);
    app.map.panel.sub_view = super::MapSubView::Graph;
    Ok(app)
}

fn port_graph_app() -> TestResultApp {
    let mut app = test_app(egui::Context::default());
    let mut map = UrlMap::new();
    seed_synthetic_map_data(&mut map)?;
    let target =
        http_inspector_app::analysis::url::parse_url("https://api.example.test:8443/secure")
            .ok_or("valid port URL")?;
    let _ = map.observe(http_inspector_app::analysis::url_map::ObservedInput {
        target,
        method: http::Method::GET,
        status: http_inspector_app::analysis::url_map::StatusBucket::S2xx,
        content_type: None,
        bytes: 128,
        duration: None,
        started_at: std::time::SystemTime::UNIX_EPOCH,
        referer: None,
        origin_header: None,
        redirect_location: None,
    });
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(map));
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = super::MapSubView::Graph;
    Ok(app)
}

fn graph_circle_color(out: &egui::FullOutput, center: Pos2) -> Option<egui::Color32> {
    fn visit(shape: &egui::Shape, center: Pos2) -> Option<egui::Color32> {
        match shape {
            egui::Shape::Circle(circle)
                if circle.center.distance(center) < 0.5
                    && circle.stroke.color != egui::Color32::TRANSPARENT =>
            {
                Some(circle.stroke.color)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| visit(shape, center)),
            _ => None,
        }
    }
    out.shapes
        .iter()
        .find_map(|item| visit(&item.shape, center))
}

#[test]
fn graph_port_filter_dims_other_hosts_without_moving_nodes() -> TestResult {
    let mut app = port_graph_app()?;
    let size = Layout::WINDOW;
    for frame in 0..40 {
        let _ = run_app_frame(&mut app, size, f64::from(frame) * 0.05, Vec::new());
    }
    let before = run_app_frame(&mut app, size, 2.1, Vec::new());
    let canvas = before
        .shapes
        .iter()
        .find(|item| {
            collect_text_shapes(std::slice::from_ref(item))
                .iter()
                .any(|text| text.text == "app.example.test")
        })
        .ok_or("missing graph canvas")?
        .clip_rect;
    let api = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "api.example.test")
        .ok_or("missing API node")?;
    let other = app
        .map
        .panel
        .graph_node_screen_pos(canvas, "app.example.test")
        .ok_or("missing app node")?;
    let api_color = graph_circle_color(&before, api).ok_or("missing API circle")?;
    let other_color = graph_circle_color(&before, other).ok_or("missing app circle")?;
    let coords = app.map.panel.graph_node_coords();

    app.map.panel.set_host_query(":8443".to_owned());
    let filtered = run_app_frame(&mut app, size, 2.2, Vec::new());
    assert_eq!(app.map.panel.graph_node_coords(), coords);
    assert_eq!(graph_circle_color(&filtered, api), Some(api_color));
    assert_ne!(graph_circle_color(&filtered, other), Some(other_color));
    assert!(
        collect_text_shapes(&filtered.shapes)
            .iter()
            .any(|text| text.text == "app.example.test")
    );

    app.map.panel.sub_view = super::MapSubView::Tree;
    let tree = render_settled(&mut app, size);
    assert!(
        tree.iter()
            .any(|text| text.text == "https://api.example.test:8443")
    );
    assert!(
        !tree
            .iter()
            .any(|text| text.text == "https://app.example.test")
    );
    Ok(())
}

type TestResultApp = Result<InspectorApp, Box<dyn std::error::Error>>;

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
    ] {
        time += 0.05;
        let _ = run_app_frame(app, size, time, events);
    }
}

fn select_graph_host(app: &mut InspectorApp) -> TestResult {
    let size = Layout::WINDOW;
    let mut canvas = None;
    for frame in 0..40 {
        let out = run_app_frame(app, size, f64::from(frame).mul_add(0.05, 1.0), Vec::new());
        canvas = out.shapes.iter().find_map(|clipped| {
            fn contains_host(shape: &egui::Shape) -> bool {
                match shape {
                    egui::Shape::Text(text) => text.galley.text().trim() == "app.example.test",
                    egui::Shape::Vec(items) => items.iter().any(contains_host),
                    _ => false,
                }
            }
            contains_host(&clipped.shape).then_some(clipped.clip_rect)
        });
    }
    let pos = app
        .map
        .panel
        .graph_node_screen_pos(canvas.ok_or("missing graph canvas")?, "app.example.test")
        .ok_or("missing graph node")?;
    click(app, size, pos);
    assert_eq!(app.map.panel.sub_view, super::MapSubView::Graph);
    assert_eq!(
        app.map.panel.selected.as_ref().map(|key| key.origin.host()),
        Some("app.example.test")
    );
    Ok(())
}

#[test]
fn show_in_tree_reveals_filtered_host_and_hides_in_tree_view() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let mut app = seeded_graph_app(language)?;
        app.map.panel.filter.host_query = "api.example.test".to_owned();
        select_graph_host(&mut app)?;
        let viewport = app.map.panel.viewport();
        let graph = render_settled(&mut app, Layout::WINDOW);
        let label = language.map().show_in_tree;
        let button = graph
            .iter()
            .find(|item| item.text == label)
            .ok_or("missing Show in Tree button")?
            .rect
            .center();
        assert!(
            graph
                .iter()
                .any(|item| item.text == "https://app.example.test")
        );
        click(&mut app, Layout::WINDOW, button);
        assert_eq!(app.map.panel.sub_view, super::MapSubView::Tree);
        assert_eq!(app.map.panel.filter.host_query, "");
        assert_eq!(
            app.map.panel.selected.as_ref().map(|key| key.origin.host()),
            Some("app.example.test")
        );
        let tree = render_settled(&mut app, Layout::WINDOW);
        assert!(!tree.iter().any(|item| item.text == label));
        assert!(
            tree.iter()
                .any(|item| item.text == "https://app.example.test"),
            "selected Tree row is not visible"
        );
        let back = tree
            .iter()
            .find(|item| item.text == language.toolbar().back)
            .ok_or("missing Back")?;
        click(&mut app, Layout::WINDOW, back.rect.center());
        assert_eq!(app.map.panel.sub_view, super::MapSubView::Graph);
        assert_eq!(app.map.panel.filter.host_query, "api.example.test");
        assert_eq!(app.map.panel.viewport(), viewport);
        assert!(
            app.map
                .panel
                .graph_selected_hosts()
                .contains("app.example.test")
        );
    }
    Ok(())
}

#[test]
fn narrow_graph_header_uses_short_actions_and_keeps_url() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let mut app = seeded_graph_app(language)?;
        select_graph_host(&mut app)?;
        let time = app.context.input(|input| input.time) + 0.05;
        let out = run_app_frame(&mut app, Layout::MIN_WINDOW, time, Vec::new());
        let drawn = collect_text_shapes(&out.shapes);
        let map = language.map();
        let requests = drawn
            .iter()
            .find(|item| {
                item.text == map.show_in_requests_compact
                    && item.rect.center().x > Layout::MIN_WINDOW[0] / 2.0
            })
            .ok_or("short Requests button")?;
        let tree = drawn
            .iter()
            .find(|item| {
                item.text == map.show_in_tree_compact
                    && item.rect.center().x > Layout::MIN_WINDOW[0] / 2.0
            })
            .ok_or("short Tree button")?;
        assert!(
            (tree.rect.center().y - requests.rect.center().y).abs() < 4.0,
            "{language:?}: tree={:?}, requests={:?}",
            tree.rect,
            requests.rect
        );
        assert!(
            drawn
                .iter()
                .any(|item| item.text.starts_with("https://app.example.test"))
        );
        assert!(!drawn.iter().any(|item| item.text == map.show_in_tree));

        app.context.enable_accesskit();
        let mut labels = Vec::new();
        for frame in 0..4 {
            let out = run_app_frame(
                &mut app,
                Layout::MIN_WINDOW,
                0.05f64.mul_add(f64::from(frame + 1), time),
                Vec::new(),
            );
            if let Some(update) = out.platform_output.accesskit_update {
                labels.extend(
                    update
                        .nodes
                        .iter()
                        .filter(|(_, node)| node.role() == egui::Role::Button)
                        .filter_map(|(_, node)| node.label().map(str::to_owned)),
                );
            }
        }
        assert!(labels.iter().any(|label| label == map.show_in_tree));
        assert!(labels.iter().any(|label| label == map.show_in_requests));
    }
    Ok(())
}
