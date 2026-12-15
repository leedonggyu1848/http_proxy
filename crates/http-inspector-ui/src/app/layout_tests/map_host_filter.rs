//! Active-view toolbar filter placement and Map Tree controls.

use super::map::seed_synthetic_map_data;
use super::support::{render_settled, run_app_frame, test_app};
use crate::app::{InspectorApp, Layout, MainView};
use crate::map::MapAction;
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2};

#[expect(
    clippy::cast_possible_truncation,
    reason = "accessibility bounds originate from f32 UI coordinates"
)]
fn filter_bounds(
    app: &mut InspectorApp,
    size: [f32; 2],
    label: &str,
) -> Result<egui::Rect, &'static str> {
    app.context.enable_accesskit();
    for frame in 0..4 {
        let output = run_app_frame(app, size, f64::from(frame + 1) * 0.05, Vec::new());
        if let Some(update) = &output.platform_output.accesskit_update {
            for (_, node) in &update.nodes {
                if node.role() == egui::Role::TextInput && node.label() == Some(label) {
                    let Some(bounds) = node.bounds() else {
                        continue;
                    };
                    let edit = egui::Rect::from_min_max(
                        Pos2::new(bounds.x0 as f32, bounds.y0 as f32),
                        Pos2::new(bounds.x1 as f32, bounds.y1 as f32),
                    );
                    let mut frames = Vec::new();
                    for shape in &output.shapes {
                        collect_frames(&shape.shape, edit, &mut frames);
                    }
                    return frames
                        .into_iter()
                        .min_by(|a, b| a.width().total_cmp(&b.width()))
                        .ok_or("filter frame missing");
                }
            }
        }
    }
    Err("filter input missing")
}

fn collect_frames(shape: &egui::Shape, edit: egui::Rect, frames: &mut Vec<egui::Rect>) {
    match shape {
        egui::Shape::Rect(rect) => {
            let rect = rect.rect;
            if (rect.top() - edit.top()).abs() < 1.0
                && (rect.bottom() - edit.bottom()).abs() < 1.0
                && rect.left() < edit.left()
                && rect.right() >= edit.right()
            {
                frames.push(rect);
            }
        }
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_frames(shape, edit, frames);
            }
        }
        _ => {}
    }
}

#[test]
fn active_view_filters_share_toolbar_bounds() -> Result<(), Box<dyn std::error::Error>> {
    for size in [Layout::WINDOW, [900.0, 700.0], Layout::MIN_WINDOW] {
        let mut requests = test_app(egui::Context::default());
        let request = filter_bounds(&mut requests, size, "Filter requests")?;
        let mut map = test_app(egui::Context::default());
        map.layout.main_view = MainView::Map;
        let host = filter_bounds(&mut map, size, "Filter hosts")?;
        assert_eq!(request, host, "toolbar input bounds at {size:?}");
        if size[0] < Layout::TOOLBAR_ONE_ROW_MIN_WIDTH {
            assert!(
                host.top() >= Layout::TOOLBAR_HEIGHT,
                "filter should wrap at {size:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn tree_controls_keep_order_and_fit_at_minimum_width() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    app.layout.main_view = MainView::Map;
    let drawn = render_settled(&mut app, Layout::MIN_WINDOW);
    assert_eq!(
        drawn
            .iter()
            .filter(|item| item.text == "Filter hosts")
            .count(),
        1,
        "host filter should occur only in the toolbar"
    );
    let row = [
        "All status ▼",
        "All types ▼",
        "All parties ▼",
        "Fold IDs",
        "Sort: Name ▼",
        "Expand all",
        "Collapse all",
    ];
    let controls = row
        .map(|label| drawn.iter().find(|item| item.text == label))
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or("Tree control missing")?;
    for pair in controls.windows(2) {
        if let [left, right] = pair {
            assert!(left.rect.left() < right.rect.left() || left.rect.top() < right.rect.top());
        }
    }
    assert!(
        controls
            .last()
            .ok_or("last Tree control missing")?
            .rect
            .right()
            <= Layout::MIN_WINDOW[0]
    );
    assert!(
        !drawn
            .iter()
            .any(|item| ["Aa", ".*", "Invalid pattern"].contains(&item.text.as_str()))
    );
    Ok(())
}

#[test]
fn map_host_query_is_edited_in_toolbar_and_kept_across_views()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::analysis::search::{MatchOptions, SearchScope};
    let mut app = test_app(egui::Context::default());
    app.requests.search.search_now(
        ("request-only", SearchScope::All, MatchOptions::default()),
        app.session.records(),
        &app.context.clone(),
    );
    app.layout.main_view = MainView::Map;
    let rect = filter_bounds(&mut app, Layout::WINDOW, "Filter hosts")?;
    let pos = rect.center();
    for (events, time) in [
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
        vec![Event::Text("api.example".to_owned())],
    ]
    .into_iter()
    .zip([0.25, 0.30, 0.35, 0.40])
    {
        let _ = run_app_frame(&mut app, Layout::WINDOW, time, events);
    }
    assert_eq!(app.map.panel.host_query(), "api.example");
    app.layout.main_view = MainView::Requests;
    let requests = render_settled(&mut app, Layout::WINDOW);
    assert!(requests.iter().any(|item| item.text == "request-only"));
    assert_eq!(app.map.panel.host_query(), "api.example");
    app.layout.main_view = MainView::Map;
    let drawn = render_settled(&mut app, Layout::WINDOW);
    assert!(drawn.iter().any(|item| item.text == "api.example"));
    let clear = drawn
        .iter()
        .find(|item| item.text == "×")
        .ok_or("missing host filter clear action")?;
    super::support::click(&mut app, Layout::WINDOW, clear.rect.center());
    assert_eq!(app.map.panel.host_query(), "");
    let _ = super::support::render_frame(&mut app, Layout::WINDOW, vec![Event::Text("cdn".into())]);
    assert_eq!(app.map.panel.host_query(), "cdn");
    Ok(())
}

#[test]
fn toolbar_host_query_still_filters_tree() -> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::analysis::pipeline::AnalysisPipeline;
    use http_inspector_app::analysis::url_map::UrlMap;

    let mut app = test_app(egui::Context::default());
    let mut map = UrlMap::new();
    seed_synthetic_map_data(&mut map)?;
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(map));
    app.layout.main_view = MainView::Map;
    let before = render_settled(&mut app, Layout::WINDOW);
    assert!(
        before
            .iter()
            .any(|item| item.text.contains("app.example.test"))
    );
    assert!(
        before
            .iter()
            .any(|item| item.text.contains("api.example.test"))
    );

    app.handle_map_action(
        &app.context.clone(),
        MapAction::SetHostQuery("API.EXAMPLE".into()),
    );
    let after = render_settled(&mut app, Layout::WINDOW);
    assert!(
        after
            .iter()
            .any(|item| item.text.contains("api.example.test"))
    );
    assert!(
        !after
            .iter()
            .any(|item| item.text.contains("app.example.test"))
    );
    Ok(())
}
