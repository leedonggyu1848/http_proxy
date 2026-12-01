//! Request filter input tests: diagnostics, counts, and completion keys.

use super::support::{render_frame, render_settled, test_app};
use crate::ui::app::{InspectorApp, Layout};
use eframe::egui;

#[test]
fn invalid_pattern_is_reported_inside_the_filter_input() {
    use http_inspector_app::analysis::search::{MatchOptions, SearchScope};
    let mut app = test_app(egui::Context::default());
    let options = MatchOptions {
        regex: true,
        ..MatchOptions::default()
    };
    let context = app.context.clone();
    app.requests.search.search_now(
        ("users[", SearchScope::All, options),
        app.session.records(),
        &context,
    );
    let drawn = render_settled(&mut app, Layout::WINDOW);
    let error = drawn
        .iter()
        .find(|item| item.text == "Invalid pattern")
        .map(|item| item.rect);
    let toolbar_bottom = 8.0 + Layout::TOOLBAR_HEIGHT;
    assert!(
        error.is_some_and(|rect| rect.bottom() <= toolbar_bottom),
        "expected the short error inside the toolbar input, got {error:?}"
    );
    // The parser message is the input's tooltip, not a line of its own.
    assert!(!drawn.iter().any(|item| item.text.contains("error parsing")));
}

#[test]
fn structured_filter_displays_the_actual_combined_count_and_diagnostic()
-> Result<(), Box<dyn std::error::Error>> {
    use http::{Method, StatusCode};
    use http_inspector_app::analysis::filter::RecordFilter;
    use http_inspector_app::analysis::search::{MatchOptions, SearchScope};
    use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};

    let mut app = test_app(egui::Context::default());
    for (method, path, status) in [
        (Method::POST, "/api/users", StatusCode::NOT_FOUND),
        (Method::POST, "/api/orders", StatusCode::NOT_FOUND),
        (Method::GET, "/api/users", StatusCode::NOT_FOUND),
    ] {
        let record = ExchangeBuilder::http(method, format!("http://localhost:8080{path}"))?
            .respond(ResponseFixture::new(status))?;
        let _evicted = app.session.service.records_mut().push(record);
    }
    let context = app.context.clone();
    app.requests.search.search_now(
        (
            "method:POST url:/api/users status:abc localhost:8080",
            SearchScope::All,
            MatchOptions::default(),
        ),
        app.session.records(),
        &context,
    );
    app.requests.record_filter = RecordFilter::Responses;
    let filtered = app.filtered_records();
    assert_eq!(filtered.len(), 1);
    assert_eq!(
        filtered.first().map(|record| record.request().method()),
        Some(&Method::POST)
    );

    for size in [Layout::WINDOW, Layout::MIN_WINDOW] {
        let drawn = render_settled(&mut app, size);
        assert!(drawn.iter().any(|item| item.text == "1 of 3 requests"));
        assert!(drawn.iter().any(|item| item.text == "Invalid condition"));
        assert!(!drawn.iter().any(|item| item.text == "3 requests"));
    }
    app.requests.record_filter = RecordFilter::Failures;
    assert!(app.filtered_records().is_empty());
    Ok(())
}

fn filter_key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn type_request_filter(app: &mut InspectorApp, text: &str) {
    let _ = render_frame(
        app,
        Layout::WINDOW,
        vec![
            filter_key_event(egui::Key::F, egui::Modifiers::COMMAND),
            egui::Event::Text(text.to_owned()),
        ],
    );
}

#[test]
fn filter_completion_leaves_tab_to_focus_navigation_inside_a_quote() {
    let mut app = test_app(egui::Context::default());
    let _ = render_settled(&mut app, Layout::WINDOW);
    let phrase = r#""connection status:""#;
    type_request_filter(&mut app, phrase);
    let _ = render_settled(&mut app, Layout::WINDOW);
    let filter_focus = app.context.memory(egui::Memory::focused);
    assert!(filter_focus.is_some());

    let (drawn, _) = render_frame(
        &mut app,
        Layout::WINDOW,
        vec![filter_key_event(
            egui::Key::ArrowLeft,
            egui::Modifiers::NONE,
        )],
    );
    assert!(drawn.iter().any(|item| item.text == phrase));
    assert!(
        !drawn.iter().any(|item| item.text == "status:2xx"),
        "field suggestions appeared inside the quoted phrase"
    );
    for key in [egui::Key::ArrowDown, egui::Key::Tab] {
        let _ = render_frame(
            &mut app,
            Layout::WINDOW,
            vec![filter_key_event(key, egui::Modifiers::NONE)],
        );
    }
    let drawn = render_settled(&mut app, Layout::WINDOW);
    assert!(drawn.iter().any(|item| item.text == phrase));
    assert_ne!(app.context.memory(egui::Memory::focused), filter_focus);
}

#[test]
fn standalone_field_completion_accepts_enter_and_tab_after_a_phrase() {
    for (arrow, accept, expected) in [
        (egui::Key::ArrowDown, egui::Key::Enter, "4xx"),
        (egui::Key::ArrowUp, egui::Key::Tab, "5xx"),
    ] {
        let mut app = test_app(egui::Context::default());
        let _ = render_settled(&mut app, Layout::WINDOW);
        let phrase = r#""한글 status:""#;
        type_request_filter(&mut app, &format!("{phrase} status:"));
        let drawn = render_settled(&mut app, Layout::WINDOW);
        assert!(drawn.iter().any(|item| item.text == "status:2xx"));

        for key in [arrow, accept] {
            let _ = render_frame(
                &mut app,
                Layout::WINDOW,
                vec![filter_key_event(key, egui::Modifiers::NONE)],
            );
        }
        let drawn = render_settled(&mut app, Layout::WINDOW);
        let input = format!("{phrase} status:{expected}");
        assert!(drawn.iter().any(|item| item.text == input), "{input}");
        assert!(!drawn.iter().any(|item| item.text == "status:2xx"));
    }
}
