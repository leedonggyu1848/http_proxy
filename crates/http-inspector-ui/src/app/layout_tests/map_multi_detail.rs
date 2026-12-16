use eframe::egui;
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url_map::UrlMap;

use super::map::seed_synthetic_map_data;
use super::support::{render_settled, run_app_frame, test_app};
use crate::app::{InspectorApp, Layout, MainView};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn scroll_detail(app: &mut InspectorApp, delta: f32) {
    let pos = egui::pos2(Layout::WINDOW[0] - 100.0, Layout::WINDOW[1] - 100.0);
    let time = app.context.input(|input| input.time) + 0.05;
    let _ = run_app_frame(
        app,
        Layout::WINDOW,
        time,
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, delta),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            },
        ],
    );
}

fn click(app: &mut InspectorApp, pos: egui::Pos2) {
    let mut time = app.context.input(|input| input.time);
    for events in [
        vec![egui::Event::PointerMoved(pos)],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        time += 0.05;
        let _ = run_app_frame(app, Layout::WINDOW, time, events);
    }
}

#[test]
fn graph_multi_detail_renders_summary_relations_and_single_selection_without_values() -> TestResult
{
    let mut app = test_app(egui::Context::default());
    let mut map = UrlMap::new();
    seed_synthetic_map_data(&mut map)?;
    app.layout.main_view = MainView::Map;
    app.map.panel.set_graph_selected_hosts(
        &map,
        ["app.example.test".to_owned(), "api.example.test".to_owned()],
    );
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(map));

    let wide = render_settled(&mut app, Layout::WINDOW);
    let text: Vec<&str> = wide.iter().map(|item| item.text.as_str()).collect();
    assert!(text.iter().any(|item| item.contains("domains selected")));
    assert!(text.contains(&"Within selection"));
    assert!(text.iter().any(|item| item.contains("app.example.test")));
    assert!(text.iter().all(|item| !item.contains("SECRET_UI_")));
    assert_eq!(
        text.iter()
            .filter(|item| item.starts_with("Selection"))
            .count(),
        1
    );

    scroll_detail(&mut app, -500.0);
    let scrolled = render_settled(&mut app, Layout::WINDOW);
    assert!(scrolled.iter().any(|item| item.text == "Outgoing"));
    scroll_detail(&mut app, 500.0);
    let wide = render_settled(&mut app, Layout::WINDOW);

    let host_row = wide
        .iter()
        .find(|item| item.text == "api.example.test" && item.rect.left() > Layout::WINDOW[0] * 0.5)
        .ok_or("missing clickable host row")?;
    click(&mut app, host_row.rect.center());
    assert_eq!(app.map.panel.graph_selected_hosts().len(), 1);
    let single = render_settled(&mut app, Layout::WINDOW);
    assert!(
        single
            .iter()
            .all(|item| !item.text.contains("domains selected"))
    );
    assert!(
        single
            .iter()
            .any(|item| item.text.contains("api.example.test"))
    );

    let back = single
        .iter()
        .find(|item| item.text == "← Back")
        .ok_or("missing Back")?;
    click(&mut app, back.rect.center());
    assert_eq!(app.map.panel.graph_selected_hosts().len(), 2);
    let map = app.session.service.analysis().url_map();
    app.map.panel.set_graph_selected_hosts(map, []);
    let empty = render_settled(&mut app, Layout::WINDOW);
    assert!(empty.iter().any(|item| item.text == "No node selected"));
    Ok(())
}

#[test]
fn graph_multi_detail_compact_render_keeps_count_and_privacy() -> TestResult {
    let mut app = test_app(egui::Context::default());
    let mut map = UrlMap::new();
    seed_synthetic_map_data(&mut map)?;
    app.layout.main_view = MainView::Map;
    app.map.panel.set_graph_selected_hosts(
        &map,
        ["app.example.test".to_owned(), "api.example.test".to_owned()],
    );
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(map));
    let narrow = render_settled(&mut app, [640.0, 420.0]);
    assert!(
        narrow
            .iter()
            .any(|item| item.text.contains("domains selected"))
    );
    assert!(narrow.iter().all(|item| !item.text.contains("SECRET_UI_")));
    app.context.set_theme(egui::Theme::Light);
    let light = render_settled(&mut app, Layout::WINDOW);
    assert!(
        light
            .iter()
            .any(|item| item.text.contains("domains selected"))
    );
    assert!(light.iter().all(|item| !item.text.contains("SECRET_UI_")));
    Ok(())
}
