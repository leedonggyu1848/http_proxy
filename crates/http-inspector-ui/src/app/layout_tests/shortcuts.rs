//! Keyboard shortcut and dialog focus tests, including body-tab copy.

use super::support::{
    assert_no_text_overlap, collect_text_shapes, json_body_exchanges, press_key, render_settled,
    run_app_frame, test_app,
};
use crate::app::state::MainView;
use crate::app::{DetailState, InspectorApp, Layout};
use crate::detail::detail_tabs::DetailTab;
use eframe::egui;
use http_inspector_app::content::format as body_format;
use http_inspector_app::host::ShellTarget;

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

fn press_shortcut(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: &mut f64,
    modifiers: egui::Modifiers,
    key: egui::Key,
) {
    *time += 0.05;
    let _ = run_app_frame(
        app,
        size,
        *time,
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }],
    );
}

#[test]
fn view_shortcuts_switch_between_requests_and_map_preserving_state()
-> Result<(), Box<dyn std::error::Error>> {
    use http::Method;
    use http_inspector_app::exchange::ExchangeBuilder;

    let mut app = test_app(egui::Context::default());
    let first = ExchangeBuilder::http(Method::GET, "http://fixture.test/first")?.in_flight()?;
    let second = ExchangeBuilder::http(Method::GET, "http://fixture.test/second")?.in_flight()?;
    let second_id = second.id();
    let _ = app.session.service.push_record(first);
    let _ = app.session.service.push_record(second);
    app.requests.selected = Some(second_id);

    let size = Layout::WINDOW;
    let mut time = 0.05;
    let _ = run_app_frame(&mut app, size, time, Vec::new());
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;

    // Already on Requests: pressing Ctrl+1 is a no-op.
    assert_eq!(app.layout.main_view, MainView::Requests);
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num1);
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.requests.selected, Some(second_id));

    // Ctrl+2 switches to Map; pressing Ctrl+2 again stays on Map.
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num2);
    assert_eq!(app.layout.main_view, MainView::Map);
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num2);
    assert_eq!(app.layout.main_view, MainView::Map);

    // Ctrl+1 returns to Requests with selection intact.
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num1);
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.requests.selected, Some(second_id));

    // Still works while the filter TextEdit has focus.
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::F);
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, Vec::new());
    assert!(
        !super::request_shortcuts_allowed(&app.context),
        "Ctrl+F must focus the filter input"
    );
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num2);
    assert_eq!(
        app.layout.main_view,
        MainView::Map,
        "Ctrl+2 must switch views even while a toolbar input is focused"
    );
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num1);
    assert_eq!(app.layout.main_view, MainView::Requests);
    Ok(())
}

fn seed_scrollable_views(app: &mut InspectorApp) -> Result<(), Box<dyn std::error::Error>> {
    use http::Method;
    use http_inspector_app::analysis::search::{MatchOptions, SearchScope};
    use http_inspector_app::exchange::ExchangeBuilder;

    for index in 0..60 {
        let record = ExchangeBuilder::http(
            Method::GET,
            format!("http://h{index:02}.fixture.test/row-{index:02}"),
        )?
        .in_flight()?;
        let _ = app.session.service.push_record(record);
    }
    let decoy = ExchangeBuilder::http(Method::GET, "http://other.test/decoy")?.in_flight()?;
    let _ = app.session.service.push_record(decoy);
    let context = app.context.clone();
    app.requests.search.search_now(
        ("fixture.test", SearchScope::All, MatchOptions::default()),
        app.session.records(),
        &context,
    );
    assert_eq!(app.filtered_records().len(), 60);
    Ok(())
}

fn scroll_requests(app: &mut InspectorApp, size: [f32; 2]) -> Result<f32, &'static str> {
    let drawn = render_settled(app, size);
    let follow = drawn
        .iter()
        .find(|item| item.text == "Follow newest")
        .ok_or("missing Follow newest")?
        .rect
        .center();
    let mut time = app.context.input(|input| input.time);
    for pressed in [true, false] {
        time += 0.05;
        let _ = run_app_frame(
            app,
            size,
            time,
            vec![egui::Event::PointerButton {
                pos: follow,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    app.request_table.restore_scroll(400.0);
    let _ = render_settled(app, size);
    let requests_scroll = app.request_table.scroll_offset();
    assert!(requests_scroll > 0.0);
    Ok(requests_scroll)
}

fn scroll_map(app: &mut InspectorApp, size: [f32; 2]) -> Result<(), &'static str> {
    let drawn = render_settled(app, size);
    let mut time = app.context.input(|input| input.time);
    let first_host = drawn
        .iter()
        .find(|item| item.rect.left() < 300.0 && item.text.contains("h00.fixture.test"))
        .ok_or("missing first Map host")?
        .rect
        .center();
    time += 0.05;
    let _ = run_app_frame(
        app,
        size,
        time,
        vec![
            egui::Event::PointerMoved(first_host),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -500.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Trackpad,
            },
        ],
    );
    let map_scrolled = render_settled(app, size);
    assert!(
        !map_scrolled
            .iter()
            .any(|item| item.rect.left() < 300.0 && item.text.contains("h00.fixture.test"))
    );
    let _ = map_scrolled
        .iter()
        .find(|item| item.rect.left() < 300.0 && item.text.contains(".fixture.test"))
        .ok_or("missing Map row after scrolling")?;
    Ok(())
}

#[test]
fn view_shortcuts_preserve_filters_map_selection_and_scroll()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::analysis::url_map::ViewNodeKey;

    let mut app = test_app(egui::Context::default());
    seed_scrollable_views(&mut app)?;
    let size = Layout::WINDOW;
    let requests_scroll = scroll_requests(&mut app, size)?;
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let mut time = app.context.input(|input| input.time);
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num2);
    assert_eq!(app.layout.main_view, MainView::Map);
    app.map.panel.set_host_query("fixture.test".to_owned());
    let origin = app
        .session
        .analysis()
        .url_map()
        .origins()
        .keys()
        .find(|origin| origin.host() == "h00.fixture.test")
        .cloned()
        .ok_or("missing Map host")?;
    let selected = ViewNodeKey {
        origin,
        path: Vec::new(),
    };
    app.map.panel.selected = Some(selected.clone());
    scroll_map(&mut app, size)?;

    time = app.context.input(|input| input.time);
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num1);
    let _ = render_settled(&mut app, size);
    assert!(app.requests.search.active_query().is_some());
    assert_eq!(app.filtered_records().len(), 60);
    assert!(
        (app.request_table.scroll_offset() - requests_scroll).abs() < Layout::TABLE_ROW_HEIGHT,
        "Requests scroll moved from {requests_scroll} to {}",
        app.request_table.scroll_offset()
    );

    time = app.context.input(|input| input.time);
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num2);
    let returned = render_settled(&mut app, size);
    assert_eq!(app.map.panel.host_query(), "fixture.test");
    assert_eq!(app.map.panel.selected.as_ref(), Some(&selected));
    assert!(
        !returned
            .iter()
            .any(|item| item.rect.left() < 300.0 && item.text.contains("h00.fixture.test"))
    );
    Ok(())
}

#[test]
fn back_restores_tree_scroll_after_showing_another_host() -> Result<(), Box<dyn std::error::Error>>
{
    use crate::map::{MapAction, MapDestination, MapSubView};

    let mut app = test_app(egui::Context::default());
    seed_scrollable_views(&mut app)?;
    let size = Layout::WINDOW;
    app.switch_view(MainView::Map);
    scroll_map(&mut app, size)?;
    let ctx = app.context.clone();
    app.handle_map_action(
        &ctx,
        MapAction::Navigate(MapDestination::Tab(MapSubView::Graph)),
    );
    // Move off the scrolling tree and render the graph before activating its link.
    let _ = super::support::render_frame(&mut app, size, vec![egui::Event::PointerGone]);
    let _ = render_settled(&mut app, size);
    app.handle_map_action(
        &ctx,
        MapAction::Navigate(MapDestination::ShowInTree("h00.fixture.test".to_owned())),
    );
    let first_visible = |drawn: &[super::support::DrawnText]| {
        drawn
            .iter()
            .any(|item| item.rect.left() < 300.0 && item.text.contains("h00.fixture.test"))
    };
    let jumped = render_settled(&mut app, size);
    assert!(
        first_visible(&jumped),
        "visible rows after jump: {:?}",
        jumped
            .iter()
            .filter(|text| text.text.contains("fixture.test"))
            .map(|item| &item.text)
            .collect::<Vec<_>>()
    );
    app.go_back();
    assert_eq!(app.map.panel.sub_view, MapSubView::Graph);
    app.go_back();
    assert_eq!(app.map.panel.sub_view, MapSubView::Tree);
    assert!(!first_visible(&render_settled(&mut app, size)));
    Ok(())
}

#[test]
fn view_shortcuts_are_ignored_while_dialog_or_popup_is_open() {
    let mut app = test_app(egui::Context::default());
    let size = Layout::WINDOW;
    let mut time = 0.05;
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let _ = run_app_frame(&mut app, size, time, Vec::new());

    // Open modal dialog: Ctrl+2 must be ignored.
    app.dialogs.har.open("fixture.har".to_owned());
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, Vec::new());
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num2);
    assert_eq!(app.layout.main_view, MainView::Requests);
    press_key(&mut app, size, &mut time, egui::Key::Escape);
    assert!(!app.dialogs.har.is_open());

    // Open toolbar popup menu: Ctrl+2 must be ignored.
    let drawn = render_settled(&mut app, size);
    let settings = drawn
        .iter()
        .find(|item| item.text == "Settings")
        .map(|item| item.rect.center());
    assert!(settings.is_some(), "missing Settings button");
    if let Some(pos) = settings {
        for pressed in [true, false] {
            time += 0.05;
            let _ = run_app_frame(
                &mut app,
                size,
                time,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    }
    time += 0.05;
    let _ = run_app_frame(&mut app, size, time, Vec::new());
    assert!(egui::Popup::is_any_open(&app.context));
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num2);
    assert_eq!(
        app.layout.main_view,
        MainView::Requests,
        "Ctrl+2 must be ignored while a popup menu is open"
    );
}

#[test]
fn terminal_focus_keeps_ctrl_for_shell_but_allows_macos_cmd_view_switch()
-> Result<(), Box<dyn std::error::Error>> {
    let context = egui::Context::default();
    let mut app = test_app(context.clone());
    let target = ShellTarget::new("127.0.0.1:18080".parse()?, None);
    app.terminal.toggle(Some(target), &context);
    let _ = render_settled(&mut app, Layout::WINDOW);
    assert!(app.terminal.has_focus(&context));

    let size = Layout::WINDOW;
    let mut time = 1.0;
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let mac_cmd = egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND;

    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::F);
    assert!(
        app.terminal.has_focus(&context),
        "Ctrl+F belongs to the shell"
    );

    // Linux/Windows Ctrl+2 stays with the focused terminal.
    press_shortcut(&mut app, size, &mut time, ctrl, egui::Key::Num2);
    assert_eq!(
        app.layout.main_view,
        MainView::Requests,
        "Ctrl+2 must go to the shell while the terminal has focus"
    );

    // macOS Cmd+2 / Cmd+1 switch views even while the terminal has focus.
    press_shortcut(&mut app, size, &mut time, mac_cmd, egui::Key::Num2);
    assert_eq!(app.layout.main_view, MainView::Map);
    press_shortcut(
        &mut app,
        size,
        &mut time,
        egui::Modifiers::ALT,
        egui::Key::ArrowLeft,
    );
    assert_eq!(app.layout.main_view, MainView::Map);
    press_shortcut(&mut app, size, &mut time, mac_cmd, egui::Key::Num1);
    assert_eq!(app.layout.main_view, MainView::Requests);
    Ok(())
}
