//! Exercise the same navigation paths with toolbar, keyboard and mouse input.

use super::support::{
    assert_no_text_overlap, click, literal_key, render_frame, render_settled, test_app,
};
use super::{MapAction, MapSubView};
use crate::app::{InspectorApp, Layout, MainView};
use crate::i18n::{Language, LanguageSettings};
use eframe::egui::{self, Event, Key, Modifiers, PointerButton};
use http::Method;
use http_inspector_app::analysis::url_map::RequestScope;
use http_inspector_app::exchange::ExchangeBuilder;
use http_inspector_app::test_support::{FIXTURE_HOST, FIXTURE_PORT};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn key(app: &mut InspectorApp, size: [f32; 2], key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        let _ = render_frame(
            app,
            size,
            vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }],
        );
    }
}

fn click_label(app: &mut InspectorApp, size: [f32; 2], label: &str) -> TestResult {
    let drawn = render_settled(app, size);
    let pos = drawn
        .iter()
        .find(|item| item.text == label)
        .ok_or_else(|| format!("missing {label}"))?
        .rect
        .center();
    click(app, size, pos);
    Ok(())
}

#[test]
fn direct_request_returns_to_map_even_when_resized() -> TestResult {
    for (before, after) in [
        (Layout::WINDOW, Layout::MIN_WINDOW),
        (Layout::MIN_WINDOW, Layout::WINDOW),
        (Layout::MIN_WINDOW, Layout::MIN_WINDOW),
    ] {
        let mut app = test_app(egui::Context::default());
        let record = ExchangeBuilder::http(Method::GET, "http://fixture.test/test")?.in_flight()?;
        let id = record.id();
        let _ = app.session.service.push_record(record);
        click_label(&mut app, before, "Map")?;
        app.map.panel.set_host_query("fixture".to_owned());
        app.handle_map_action(&app.context.clone(), MapAction::SelectRequest(id));
        assert_eq!(app.layout.main_view, MainView::Requests);
        let detail = render_settled(&mut app, before);
        assert!(detail.iter().any(|item| item.text == "Headers"));
        assert!(!detail.iter().any(|item| item.text == "← Requests"));
        assert_eq!(app.requests.selected, Some(id));
        click_label(&mut app, after, "← Back")?;
        assert_eq!(app.layout.main_view, MainView::Map);
        assert_eq!(app.map.panel.host_query(), "fixture");
        key(&mut app, after, Key::ArrowLeft, Modifiers::ALT);
        assert_eq!(app.layout.main_view, MainView::Requests);
        assert_eq!(app.requests.selected, None);
        assert!(!app.show_toolbar_back(after[0]));
    }
    Ok(())
}

#[test]
fn scoped_list_then_detail_returns_to_list_before_map() -> TestResult {
    let size = Layout::MIN_WINDOW;
    let mut app = test_app(egui::Context::default());
    let record = ExchangeBuilder::http(
        Method::GET,
        format!("http://{FIXTURE_HOST}:{FIXTURE_PORT}/first"),
    )?
    .in_flight()?;
    let id = record.id();
    let _ = app.session.service.push_record(record);
    let _ = render_settled(&mut app, size);
    key(&mut app, size, Key::Num2, Modifiers::COMMAND);
    let scope = RequestScope::subtree(literal_key(&[]));
    app.handle_map_action(
        &app.context.clone(),
        MapAction::ShowInRequests(scope.clone()),
    );
    click_label(&mut app, size, "/first")?;
    assert_eq!(app.requests.selected, Some(id));
    assert!(!app.show_toolbar_back(size[0]));
    key(&mut app, size, Key::Escape, Modifiers::NONE);
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.requests.map_path_filter, Some(scope));
    assert!(app.show_toolbar_back(size[0]));
    for pressed in [true, false] {
        let _ = render_frame(
            &mut app,
            size,
            vec![Event::PointerButton {
                pos: egui::pos2(50.0, 50.0),
                button: PointerButton::Extra1,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    assert_eq!(app.layout.main_view, MainView::Map);
    key(&mut app, size, Key::BrowserBack, Modifiers::NONE);
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert!(app.requests.map_path_filter.is_none());
    assert_eq!(app.requests.selected, None);
    Ok(())
}

#[test]
fn back_steps_through_tabs_without_replaying_focus_or_dialog_actions() -> TestResult {
    let mut app = test_app(egui::Context::default());
    let size = Layout::WINDOW;
    click_label(&mut app, size, "Map")?;
    click_label(&mut app, size, "Graph")?;
    assert_eq!(app.map.panel.sub_view, MapSubView::Graph);
    click_label(&mut app, size, "Requests")?;
    key(&mut app, size, Key::F, Modifiers::COMMAND);
    key(&mut app, size, Key::ArrowLeft, Modifiers::ALT);
    key(&mut app, size, Key::Escape, Modifiers::NONE);
    assert_eq!(app.layout.main_view, MainView::Requests);
    app.dialogs.har.open("fixture.har".to_owned());
    let _ = render_settled(&mut app, size);
    key(&mut app, size, Key::Escape, Modifiers::NONE);
    assert!(!app.dialogs.har.is_open());
    assert_eq!(app.layout.main_view, MainView::Requests);
    key(&mut app, size, Key::Escape, Modifiers::NONE);
    assert_eq!(app.layout.main_view, MainView::Map);
    assert_eq!(app.map.panel.sub_view, MapSubView::Graph);
    key(
        &mut app,
        size,
        Key::OpenBracket,
        Modifiers::MAC_CMD | Modifiers::COMMAND,
    );
    assert_eq!(app.map.panel.sub_view, MapSubView::Tree);
    app.clear_session();
    key(&mut app, size, Key::BrowserBack, Modifiers::NONE);
    assert_eq!(app.layout.main_view, MainView::Map);
    assert!(!app.show_toolbar_back(size[0]));
    Ok(())
}

#[test]
fn back_fits_both_toolbar_layouts() {
    for lang in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(lang);
        for width in [
            Layout::MIN_WINDOW[0],
            Layout::TOOLBAR_ONE_ROW_MIN_WIDTH + 16.0,
            Layout::WINDOW[0],
        ] {
            let size = [width, Layout::WINDOW[1]];
            for view in [MainView::Map, MainView::Requests] {
                app.switch_view(view);
                let drawn = render_settled(&mut app, size);
                assert!(drawn.iter().any(|item| item.text == lang.toolbar().back));
                assert_no_text_overlap(
                    &drawn,
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1])),
                    "back toolbar",
                );
            }
        }
    }
}

#[test]
fn back_dismisses_one_overlay_per_press_before_leaving_the_view() -> TestResult {
    let mut app = test_app(egui::Context::default());
    let size = Layout::WINDOW;
    click_label(&mut app, size, "Map")?;
    click_label(&mut app, size, "Settings")?;
    assert!(egui::Popup::is_any_open(&app.context));
    key(&mut app, size, Key::BrowserBack, Modifiers::NONE);
    assert!(!egui::Popup::is_any_open(&app.context));
    assert_eq!(app.layout.main_view, MainView::Map);
    app.dialogs.har.open("fixture.har".to_owned());
    app.session.body_saving.open_bulk();
    let _ = render_settled(&mut app, size);
    key(&mut app, size, Key::ArrowLeft, Modifiers::ALT);
    assert!(!app.session.body_saving.dialog_is_open());
    assert!(app.dialogs.har.is_open());
    key(&mut app, size, Key::BrowserBack, Modifiers::NONE);
    assert!(!app.dialogs.har.is_open());
    assert_eq!(app.layout.main_view, MainView::Map);
    key(&mut app, size, Key::BrowserBack, Modifiers::NONE);
    assert_eq!(app.layout.main_view, MainView::Requests);
    Ok(())
}

#[test]
fn back_restores_a_stacked_detail_but_never_an_evicted_record() -> TestResult {
    for evict in [false, true] {
        let mut app = test_app(egui::Context::default());
        app.session.service = http_inspector_app::session::Session::detached(1);
        let size = Layout::MIN_WINDOW;
        let first = ExchangeBuilder::http(Method::GET, "http://fixture.test/first")?.in_flight()?;
        let id = first.id();
        let _ = app.session.service.push_record(first);
        click_label(&mut app, size, "/first")?;
        click_label(&mut app, size, "Map")?;
        if evict {
            let second =
                ExchangeBuilder::http(Method::GET, "http://fixture.test/second")?.in_flight()?;
            let events = app.session.service.push_record(second);
            app.requests.records_evicted(&events.evicted);
        }
        key(&mut app, size, Key::BrowserBack, Modifiers::NONE);
        assert_eq!(app.layout.main_view, MainView::Requests);
        assert_eq!(app.requests.selected, (!evict).then_some(id));
        let restored = render_settled(&mut app, size);
        assert_eq!(
            restored.iter().any(|item| item.text == "← Requests"),
            !evict
        );
        assert_eq!(restored.iter().any(|item| item.text == "/second"), evict);
    }
    Ok(())
}

#[test]
fn original_link_returns_to_replay_then_to_the_list() -> TestResult {
    for (size, stacked) in [(Layout::MIN_WINDOW, true), (Layout::WINDOW, false)] {
        let mut app = test_app(egui::Context::default());
        let original =
            ExchangeBuilder::http(Method::GET, "http://fixture.test/original")?.in_flight()?;
        let id = original.id();
        let replay = ExchangeBuilder::http(Method::GET, "http://fixture.test/replayed")?
            .replay_of(id)
            .in_flight()?;
        let replay_id = replay.id();
        let _ = app.session.service.push_record(original);
        let _ = app.session.service.push_record(replay);
        click_label(&mut app, size, "/replayed")?;
        let label = crate::i18n::detail::replay_of(Language::English, id.value());
        click_label(&mut app, size, &label)?;
        assert_eq!(app.requests.selected, Some(id));
        key(&mut app, size, Key::BrowserBack, Modifiers::NONE);
        assert_eq!(app.requests.selected, Some(replay_id));
        if stacked {
            click_label(&mut app, size, "← Requests")?;
            assert!(
                render_settled(&mut app, size)
                    .iter()
                    .any(|item| item.text == "/replayed")
            );
        }
    }
    Ok(())
}
