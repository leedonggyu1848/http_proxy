//! Empty capture states and clipboard commands from the first-connection actions.

use super::support::{
    assert_no_text_overlap, collect_text_shapes, render_settled, run_app_frame,
    start_proxy_with_store, test_app,
};
use crate::app::Layout;
use crate::i18n::{Language, LanguageSettings};
use crate::requests::toolbar::CopyTarget;
use eframe::egui;
use http_inspector_app::analysis::filter::RecordFilter;
use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};

#[test]
fn empty_state_buttons_copy_the_toolbar_values() -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, mut app, address) = start_proxy_with_store(1)?;
    for language in [Language::English, Language::Korean] {
        app.layout.language = LanguageSettings::fixed(language);
        for size in [Layout::WINDOW, Layout::MIN_WINDOW] {
            for (label, expected) in [
                (
                    language.requests().copy_proxy_url_action,
                    CopyTarget::Address.text(address),
                ),
                (
                    language.requests().copy_http_proxy_env_action,
                    CopyTarget::Environment.text(address),
                ),
            ] {
                let drawn = render_settled(&mut app, size);
                assert!(
                    !drawn
                        .iter()
                        .any(|item| item.text == language.detail().no_request_selected)
                );
                let pos = drawn
                    .iter()
                    .find(|item| item.text == label)
                    .ok_or("missing empty-state copy button")?
                    .rect
                    .center();
                let mut copied = Vec::new();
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
                    let time = app.context.input(|input| input.time) + 0.05;
                    let output = run_app_frame(&mut app, size, time, events);
                    copied.extend(output.platform_output.commands.into_iter().filter_map(
                        |command| {
                            if let egui::OutputCommand::CopyText(text) = command {
                                Some(text)
                            } else {
                                None
                            }
                        },
                    ));
                }
                assert_eq!(copied, vec![expected]);
            }
        }
    }
    app.stop_proxy();
    let drawn = render_settled(&mut app, Layout::WINDOW);
    assert!(
        !drawn
            .iter()
            .any(|item| item.text == Language::Korean.requests().copy_proxy_url_action)
    );
    assert!(
        !drawn
            .iter()
            .any(|item| item.text == Language::Korean.requests().copy_http_proxy_env_action)
    );
    assert!(
        !drawn
            .iter()
            .any(|item| item.text == Language::Korean.detail().no_request_selected)
    );
    Ok(())
}

#[test]
fn selection_hint_depends_on_capture_count_in_requests_and_map()
-> Result<(), Box<dyn std::error::Error>> {
    let (_dir, mut app, _address) = start_proxy_with_store(1)?;
    for captured in [false, true] {
        if captured {
            let record = ExchangeBuilder::http(http::Method::GET, "http://example.test/first")?
                .respond(ResponseFixture::new(http::StatusCode::OK))?;
            let _evicted = app.session.service.records_mut().push(record);
        }
        for filter in [RecordFilter::All, RecordFilter::Failures] {
            app.requests.record_filter = filter;
            let drawn = render_settled(&mut app, Layout::WINDOW);
            assert_eq!(
                drawn
                    .iter()
                    .any(|item| item.text == Language::English.detail().no_request_selected),
                captured
            );
            assert_eq!(
                drawn
                    .iter()
                    .any(|item| item.text == Language::English.requests().copy_proxy_url_action),
                !captured
            );
            assert_eq!(
                drawn.iter().any(
                    |item| item.text == Language::English.requests().copy_http_proxy_env_action
                ),
                !captured
            );
        }
        let mut output = app.context.clone().run_ui(egui::RawInput::default(), |ui| {
            app.map_area(ui, Layout::WINDOW[1], false);
        });
        output.textures_delta.clear();
        let drawn = collect_text_shapes(&output.shapes);
        assert_eq!(
            drawn
                .iter()
                .any(|item| item.text == Language::English.map().no_node_selected),
            captured
        );
    }
    Ok(())
}

fn app_with_partial_and_binary_records()
-> Result<crate::app::InspectorApp, Box<dyn std::error::Error>> {
    use http::header::CONTENT_TYPE;
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_app::exchange::BodyLifecycle;
    use http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES;

    let mut app = test_app(egui::Context::default());
    let large_body = format!("{}tail-word", "a".repeat(BODY_PREVIEW_BYTES + 100));
    let large = ExchangeBuilder::http(Method::GET, "http://api.example.test/large")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
            .body(large_body, BodyLifecycle::Complete),
    )?;
    let binary = ExchangeBuilder::http(Method::GET, "http://api.example.test/image")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(
                CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            )
            .body(vec![0_u8, 1, 2, 3], BodyLifecycle::Complete),
    )?;
    let _evicted = app.session.service.records_mut().push(large);
    let _evicted = app.session.service.records_mut().push(binary);
    Ok(app)
}

#[test]
fn empty_filtered_list_shows_search_coverage_notice_when_bodies_were_partial()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::analysis::search::{MatchOptions, SearchScope};

    let mut app = app_with_partial_and_binary_records()?;
    let context = app.context.clone();
    let plain = MatchOptions::default();
    app.requests.search.search_now(
        ("tail-word", SearchScope::All, plain),
        app.session.records(),
        &context,
    );
    assert!(app.filtered_records().is_empty());

    let expected_en = "1 body was searched only in its first 8 KiB, 1 binary body was skipped.";
    let expected_ko = "본문 1건은 앞 8 KiB만, 바이너리 1건은 건너뛰고 검색했습니다.";
    for (language, expected_notice) in [
        (Language::English, expected_en),
        (Language::Korean, expected_ko),
    ] {
        app.layout.language = LanguageSettings::fixed(language);
        for size in [Layout::WINDOW, Layout::MIN_WINDOW] {
            let drawn = render_settled(&mut app, size);
            let viewport =
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
            assert_no_text_overlap(&drawn, viewport, &format!("{language:?} {size:?}"));
            assert!(
                drawn
                    .iter()
                    .any(|item| item.text == language.requests().no_requests_match),
                "missing empty-list headline in {language:?} {size:?}"
            );
            assert!(
                drawn.iter().any(|item| item.text == expected_notice),
                "missing coverage notice in {language:?} {size:?}"
            );
            assert!(
                !drawn
                    .iter()
                    .any(|item| item.text == language.requests().copy_proxy_url_action)
            );
        }
    }

    app.layout.language = LanguageSettings::fixed(Language::English);
    for (query, scope, expects_empty_line) in [
        ("tail-word", SearchScope::Url, true),
        ("status:5xx", SearchScope::All, true),
        ("large", SearchScope::All, false),
    ] {
        app.requests
            .search
            .search_now((query, scope, plain), app.session.records(), &context);
        let drawn = render_settled(&mut app, Layout::WINDOW);
        assert_eq!(
            drawn
                .iter()
                .any(|item| item.text == Language::English.requests().no_requests_match),
            expects_empty_line,
            "{query:?} in {scope:?}"
        );
        assert!(
            !drawn.iter().any(|item| item.text == expected_en),
            "unexpected coverage notice for {query:?} in {scope:?}"
        );
    }
    Ok(())
}
