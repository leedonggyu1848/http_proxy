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
