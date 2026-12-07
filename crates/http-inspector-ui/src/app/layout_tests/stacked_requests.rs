//! Rendered request navigation, selection, and scroll behavior in narrow windows.

use super::support::{DrawnText, assert_no_text_overlap, render_frame, render_settled, test_app};
use crate::app::{InspectorApp, Layout};
use crate::i18n::{Language, LanguageSettings};
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2};
use http::Method;
use http_inspector_app::exchange::{ExchangeBuilder, RecordId};
use http_inspector_app::session::Session;

const NARROW: [f32; 2] = Layout::MIN_WINDOW;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[test]
fn clicking_opens_full_width_detail_and_back_keeps_the_selection() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(language);
        let first = capture(&mut app, "first")?;
        let drawn = render_settled(&mut app, NARROW);
        assert_list(&drawn, language);
        click(&mut app, NARROW, position(&drawn, "/first")?);

        let detail = assert_detail(&mut app, language);
        assert_eq!(app.requests.selected, Some(first));
        click(
            &mut app,
            NARROW,
            position(&detail, language.requests().back_to_requests)?,
        );
        assert_list(&render_settled(&mut app, NARROW), language);
        assert_eq!(app.requests.selected, Some(first));
    }
    Ok(())
}

#[test]
fn arrows_and_space_select_while_enter_opens_and_back_shortcuts_return() -> TestResult {
    let mut app = test_app(egui::Context::default());
    capture(&mut app, "first")?;
    let second = capture(&mut app, "second")?;
    let _ = render_settled(&mut app, NARROW);
    key(&mut app, Key::ArrowDown, Modifiers::NONE);
    key(&mut app, Key::ArrowDown, Modifiers::NONE);
    key(&mut app, Key::Space, Modifiers::NONE);
    assert_eq!(app.requests.selected, Some(second));
    assert_list(&render_settled(&mut app, NARROW), Language::English);

    for (back, modifiers) in [
        (Key::Escape, Modifiers::NONE),
        (Key::ArrowLeft, Modifiers::ALT),
    ] {
        key(&mut app, Key::Enter, Modifiers::NONE);
        let _ = assert_detail(&mut app, Language::English);
        assert_eq!(app.requests.selected, Some(second));
        key(&mut app, back, modifiers);
        assert_list(&render_settled(&mut app, NARROW), Language::English);
        assert_eq!(app.requests.selected, Some(second));
    }
    Ok(())
}

#[test]
fn escape_releases_filter_focus_before_returning_to_the_list() -> TestResult {
    let mut app = test_app(egui::Context::default());
    capture(&mut app, "first")?;
    let drawn = render_settled(&mut app, NARROW);
    click(&mut app, NARROW, position(&drawn, "/first")?);
    let _ = assert_detail(&mut app, Language::English);
    key(&mut app, Key::F, Modifiers::COMMAND);
    assert!(!super::request_shortcuts_allowed(&app.context));
    key(&mut app, Key::ArrowLeft, Modifiers::ALT);
    let _ = assert_detail(&mut app, Language::English);
    key(&mut app, Key::Escape, Modifiers::NONE);
    let _ = assert_detail(&mut app, Language::English);
    key(&mut app, Key::Escape, Modifiers::NONE);
    assert_list(&render_settled(&mut app, NARROW), Language::English);
    Ok(())
}

#[test]
fn widening_restores_split_and_arrivals_keep_detail_until_eviction() -> TestResult {
    let mut app = test_app(egui::Context::default());
    app.session.service = Session::detached(2);
    let first = capture(&mut app, "first")?;
    let drawn = render_settled(&mut app, NARROW);
    click(&mut app, NARROW, position(&drawn, "/first")?);
    let _ = assert_detail(&mut app, Language::English);

    capture(&mut app, "second")?;
    let _ = assert_detail(&mut app, Language::English);
    assert_eq!(app.requests.selected, Some(first));

    // The test's CentralPanel adds an 8pt margin on either side of the request area.
    let threshold = Layout::STACKED_LAYOUT_MAX_WIDTH + 16.0;
    let split = render_settled(&mut app, [threshold + 1.0, NARROW[1]]);
    assert!(has(&split, "Method") && has(&split, "Headers"));
    assert!(!has(&split, Language::English.requests().back_to_requests));
    let stacked = render_settled(&mut app, [threshold - 1.0, NARROW[1]]);
    assert!(has(&stacked, Language::English.requests().back_to_requests));
    assert!(!has(&stacked, "Method"));

    capture(&mut app, "third")?;
    assert_list(&render_settled(&mut app, NARROW), Language::English);
    assert_eq!(app.requests.selected, None);
    Ok(())
}

#[test]
fn back_restores_the_offset_or_follows_the_latest_request() -> TestResult {
    for follow in [false, true] {
        let mut app = test_app(egui::Context::default());
        for index in 0..36 {
            capture(&mut app, &format!("row-{index:02}"))?;
        }
        let drawn = render_settled(&mut app, NARROW);
        if !follow {
            click(&mut app, NARROW, position(&drawn, "Follow newest")?);
        }
        let pointer = drawn
            .iter()
            .find(|item| item.text.starts_with("/row-"))
            .map(|item| item.rect.center())
            .ok_or("no visible request row")?;
        for (phase, delta) in [
            (egui::TouchPhase::Start, 0.0),
            (egui::TouchPhase::Move, 320.0),
            (egui::TouchPhase::End, 0.0),
        ] {
            let _ = render_frame(
                &mut app,
                NARROW,
                vec![
                    Event::PointerMoved(pointer),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, delta),
                        modifiers: Modifiers::NONE,
                        phase,
                        source: egui::MouseWheelSource::Trackpad,
                    },
                ],
            );
        }
        let scrolled = render_settled(&mut app, NARROW);
        assert!(!has(&scrolled, "/row-35"));
        let row = scrolled
            .iter()
            .find(|item| item.text.starts_with("/row-"))
            .ok_or("no request after scrolling")?;
        click(&mut app, NARROW, row.rect.center());
        let _ = assert_detail(&mut app, Language::English);
        let opening_offset = app.request_table.scroll_offset();
        assert!(opening_offset > 0.0);
        capture(&mut app, "newest")?;
        key(&mut app, Key::Escape, Modifiers::NONE);
        let returned = render_settled(&mut app, NARROW);
        assert_list(&returned, Language::English);
        if follow {
            assert!(
                has(&returned, "/newest"),
                "the latest request must be visible on return"
            );
            assert!(app.request_table.scroll_offset() > opening_offset);
        } else {
            let returned_offset = app.request_table.scroll_offset();
            assert!(
                (returned_offset - opening_offset).abs() < 1.0,
                "opening offset {opening_offset}, returned offset {returned_offset}"
            );
            assert!(!has(&returned, "/newest"));
        }
    }
    Ok(())
}

fn capture(app: &mut InspectorApp, path: &str) -> TestResult<RecordId> {
    let record =
        ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{path}"))?.in_flight()?;
    let id = record.id();
    let events = app.session.service.push_record(record);
    app.requests.records_evicted(&events.evicted);
    Ok(id)
}

fn has(drawn: &[DrawnText], label: &str) -> bool {
    drawn.iter().any(|item| item.text == label)
}

fn position(drawn: &[DrawnText], label: &str) -> TestResult<Pos2> {
    Ok(drawn
        .iter()
        .find(|item| item.text == label)
        .ok_or_else(|| format!("missing {label:?}"))?
        .rect
        .center())
}

fn click(app: &mut InspectorApp, size: [f32; 2], pos: Pos2) {
    let _ = render_frame(app, size, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        let _ = render_frame(
            app,
            size,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
}

fn key(app: &mut InspectorApp, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        let _ = render_frame(
            app,
            NARROW,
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

fn assert_list(drawn: &[DrawnText], language: Language) {
    let (method, headers) = match language {
        Language::English => ("Method", "Headers"),
        Language::Korean => ("메서드", "헤더"),
    };
    assert!(has(drawn, method));
    assert!(!has(drawn, headers));
    assert!(!has(drawn, language.requests().back_to_requests));
}

fn assert_detail(app: &mut InspectorApp, language: Language) -> Vec<DrawnText> {
    let drawn = render_settled(app, NARROW);
    let (method, headers) = match language {
        Language::English => ("Method", "Headers"),
        Language::Korean => ("메서드", "헤더"),
    };
    assert!(!has(&drawn, method));
    assert!(has(&drawn, headers));
    assert!(has(&drawn, language.requests().back_to_requests));
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(NARROW[0], NARROW[1]));
    assert_no_text_overlap(&drawn, viewport, "full-width detail");
    drawn
}
