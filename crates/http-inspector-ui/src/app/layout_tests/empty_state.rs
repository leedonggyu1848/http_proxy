//! Empty capture states and clipboard commands from the first-connection actions.

use super::support::{collect_text_shapes, render_settled, run_app_frame, start_proxy_with_store};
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
