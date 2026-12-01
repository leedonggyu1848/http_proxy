//! Keyboard shortcut and dialog focus tests, including body-tab copy.

use super::support::{
    assert_no_text_overlap, collect_text_shapes, json_body_exchanges, press_key, run_app_frame,
    test_app,
};
use crate::ui::app::{DetailState, InspectorApp, Layout};
use crate::ui::detail::detail_tabs::DetailTab;
use eframe::egui;
use http_inspector_app::content::format as body_format;

fn find_galley(
    shapes: &[egui::epaint::ClippedShape],
    needle: &str,
) -> Option<(egui::Pos2, std::sync::Arc<egui::Galley>)> {
    fn walk(
        shape: &egui::Shape,
        needle: &str,
    ) -> Option<(egui::Pos2, std::sync::Arc<egui::Galley>)> {
        match shape {
            egui::Shape::Text(text) if text.galley.text().contains(needle) => {
                Some((text.pos, std::sync::Arc::clone(&text.galley)))
            }
            egui::Shape::Vec(items) => items.iter().find_map(|item| walk(item, needle)),
            _ => None,
        }
    }
    shapes
        .iter()
        .find_map(|clipped| walk(&clipped.shape, needle))
}

fn galley_cursor_pos(
    origin: egui::Pos2,
    galley: &egui::Galley,
    byte: usize,
) -> Result<egui::Pos2, String> {
    let ch = galley
        .text()
        .get(..byte)
        .ok_or_else(|| format!("invalid offset {byte}"))?
        .chars()
        .count();
    let rect = galley.pos_from_cursor(egui::text::CCursor::new(ch));
    Ok(egui::pos2(
        origin.x + rect.min.x,
        origin.y + rect.center().y,
    ))
}

fn drag_copy_in_app(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: &mut f64,
    shapes: &[egui::epaint::ClippedShape],
    slice: &str,
) -> Result<Vec<String>, String> {
    let (origin, galley) =
        find_galley(shapes, slice).ok_or_else(|| format!("missing galley containing {slice:?}"))?;
    let start = galley
        .text()
        .find(slice)
        .ok_or_else(|| format!("missing slice {slice:?}"))?;
    let from = galley_cursor_pos(origin, &galley, start)?;
    let to = galley_cursor_pos(origin, &galley, start + slice.len())?;
    for events in [
        vec![egui::Event::PointerMoved(from)],
        vec![egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        vec![egui::Event::PointerMoved(to)],
        vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        *time += 0.05;
        let _ = run_app_frame(app, size, *time, events);
    }
    *time += 0.05;
    let out = run_app_frame(app, size, *time, vec![egui::Event::Copy]);
    Ok(out
        .platform_output
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect())
}

#[test]
fn escape_closes_the_body_modal_before_export_har() {
    let mut app = test_app(egui::Context::default());
    let size = Layout::WINDOW;
    let mut time = 0.05;
    app.dialogs.har.open("edited-fixture.har".to_owned());
    let _ = run_app_frame(&mut app, size, time, Vec::new());

    app.session.body_saving.open_bulk();
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, Vec::new());
    press_key(&mut app, size, &mut time, egui::Key::Escape);
    assert!(!app.session.body_saving.dialog_is_open());
    assert!(
        app.dialogs.har.is_open(),
        "Escape closed the HAR draft under the modal"
    );

    time += 0.05;
    let output = run_app_frame(&mut app, size, time, Vec::new());
    assert!(find_galley(&output.shapes, "edited-fixture.har").is_some());

    press_key(&mut app, size, &mut time, egui::Key::Escape);
    assert!(!app.dialogs.har.is_open());
}

#[test]
fn dialogs_suspend_request_shortcuts_until_they_close() -> Result<(), Box<dyn std::error::Error>> {
    use http::Method;
    use http_inspector_app::exchange::ExchangeBuilder;

    let mut app = test_app(egui::Context::default());
    let first = ExchangeBuilder::http(Method::GET, "http://fixture.test/first")?.in_flight()?;
    let second = ExchangeBuilder::http(Method::GET, "http://fixture.test/second")?.in_flight()?;
    let first_id = first.id();
    let second_id = second.id();
    let _ = app.session.service.push_record(first);
    let _ = app.session.service.push_record(second.clone());
    app.requests.selected = Some(second_id);
    let size = Layout::WINDOW;
    let mut time = 0.0;

    app.session.body_saving.open_bulk();
    press_key(&mut app, size, &mut time, egui::Key::ArrowUp);
    press_key(&mut app, size, &mut time, egui::Key::F6);
    assert_eq!(app.requests.selected, Some(second_id));
    assert_eq!(app.detail.tab, DetailTab::Headers);
    press_key(&mut app, size, &mut time, egui::Key::Escape);
    assert!(!app.session.body_saving.dialog_is_open());

    app.session.body_saving.open_bulk();
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, Vec::new());
    let backdrop = egui::pos2(30.0, 500.0);
    for pressed in [true, false] {
        time += 0.05;
        let _ = run_app_frame(
            &mut app,
            size,
            time,
            vec![
                egui::Event::PointerMoved(backdrop),
                egui::Event::PointerButton {
                    pos: backdrop,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert!(!app.session.body_saving.dialog_is_open());

    app.dialogs.har.open("fixture.har".to_owned());
    press_key(&mut app, size, &mut time, egui::Key::ArrowUp);
    press_key(&mut app, size, &mut time, egui::Key::F6);
    assert_eq!(app.requests.selected, Some(second_id));
    assert_eq!(app.detail.tab, DetailTab::Headers);
    press_key(&mut app, size, &mut time, egui::Key::Escape);
    assert!(!app.dialogs.har.is_open());

    app.detail.open_replay(second)?;
    press_key(&mut app, size, &mut time, egui::Key::ArrowUp);
    press_key(&mut app, size, &mut time, egui::Key::F6);
    assert_eq!(app.requests.selected, Some(second_id));
    assert_eq!(app.detail.tab, DetailTab::Headers);

    app.detail = DetailState::default();
    press_key(&mut app, size, &mut time, egui::Key::ArrowUp);
    press_key(&mut app, size, &mut time, egui::Key::F6);
    assert_eq!(app.requests.selected, Some(first_id));
    assert_eq!(app.detail.tab, DetailTab::Body);
    Ok(())
}

#[test]
fn body_tab_copy_and_focus_shortcuts_do_not_conflict() -> Result<(), Box<dyn std::error::Error>> {
    let exchanges = json_body_exchanges()?;
    let first_id = exchanges.first().ok_or("missing first exchange")?.id();
    let post_id = exchanges.get(1).ok_or("missing post exchange")?.id();

    let mut app = test_app(egui::Context::default());
    for exchange in exchanges {
        let _evicted = app.session.service.records_mut().push(exchange);
    }
    app.requests.selected = Some(post_id);
    app.detail.tab = DetailTab::Body;
    app.detail.body_mode = body_format::ViewMode::Pretty;

    let size = Layout::WINDOW;
    let mut time = 0.0;
    let mut initial = None;
    for _ in 0..3 {
        time += 0.05;
        initial = Some(run_app_frame(&mut app, size, time, Vec::new()));
    }
    let initial = initial.ok_or("missing initial frame")?;

    let req_target = "\"sender\": \"alice\",\n  \"text\": \"hello  world\"";
    assert_eq!(
        drag_copy_in_app(&mut app, size, &mut time, &initial.shapes, req_target)?,
        vec![req_target.to_owned()]
    );

    let resp_target = "\"accepted\": true,\n  \"reply\": \"saved  item\"";
    assert_eq!(
        drag_copy_in_app(&mut app, size, &mut time, &initial.shapes, resp_target)?,
        vec![resp_target.to_owned()]
    );

    // Focused body text blocks request-list navigation shortcuts so arrows stay in the body.
    assert!(!super::request_shortcuts_allowed(&app.context));
    press_key(&mut app, size, &mut time, egui::Key::ArrowUp);
    assert_eq!(
        app.requests.selected,
        Some(post_id),
        "ArrowUp while body text is focused must not switch selected request"
    );

    // Narrow window with focused body selection must remain overlap-free.
    let min_viewport = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );
    time += 0.05;
    let narrow = run_app_frame(&mut app, Layout::MIN_WINDOW, time, Vec::new());
    assert_no_text_overlap(
        &collect_text_shapes(&narrow.shapes),
        min_viewport,
        "body-selected@640x420",
    );

    // Escape surrenders body focus and restores request-list keyboard navigation.
    press_key(&mut app, size, &mut time, egui::Key::Escape);
    assert!(super::request_shortcuts_allowed(&app.context));
    press_key(&mut app, size, &mut time, egui::Key::ArrowUp);
    assert_eq!(
        app.requests.selected,
        Some(first_id),
        "ArrowUp after Escape must resume navigating the request list"
    );
    Ok(())
}
