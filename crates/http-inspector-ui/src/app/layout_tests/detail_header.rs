//! Rendered-layout tests for detail header action buttons: short labels in
//! narrow panes, full labels in wide panes, accessibility names, and tooltips.

use super::support::{
    DrawnText, collect_text_shapes, render_frame, render_settled, run_app_frame, test_app,
    text_center_y,
};
use crate::app::{InspectorApp, Layout};
use crate::i18n::{Language, LanguageSettings, domain};
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2};
use http::{HeaderName, HeaderValue, Method, StatusCode};
use http_inspector_app::exchange::{BodyLifecycle, Exchange, ExchangeBuilder, ResponseFixture};
use http_inspector_app::replay::ReplayError;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Narrowest window width that keeps the split (list + detail) layout.
/// The test's `CentralPanel` adds an 8pt margin on either side of the request area.
const NARROWEST_SPLIT: [f32; 2] = [Layout::STACKED_LAYOUT_MAX_WIDTH + 17.0, 600.0];

fn sample_http_record() -> Result<Exchange, Box<dyn std::error::Error>> {
    Ok(
        ExchangeBuilder::http(Method::GET, "http://fixture.test/items")?
            .respond(ResponseFixture::new(StatusCode::OK))?,
    )
}

fn hls_playlist_record() -> Result<Exchange, Box<dyn std::error::Error>> {
    let response = ResponseFixture::new(StatusCode::OK)
        .header(
            HeaderName::from_static("content-type"),
            HeaderValue::from_static("application/vnd.apple.mpegurl"),
        )
        .body(
            b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXT-X-ENDLIST\n".to_vec(),
            BodyLifecycle::Complete,
        );
    Ok(ExchangeBuilder::http(Method::GET, "http://fixture.test/index.m3u8")?.respond(response)?)
}

fn dash_manifest_record() -> Result<Exchange, Box<dyn std::error::Error>> {
    let response = ResponseFixture::new(StatusCode::OK)
        .header(
            HeaderName::from_static("content-type"),
            HeaderValue::from_static("application/dash+xml"),
        )
        .body(
            b"<MPD type=\"static\" mediaPresentationDuration=\"PT3S\"></MPD>".to_vec(),
            BodyLifecycle::Complete,
        );
    Ok(ExchangeBuilder::http(Method::GET, "http://fixture.test/demo.mpd")?.respond(response)?)
}

#[test]
fn dash_action_uses_full_and_compact_labels_at_supported_sizes() -> TestResult {
    for language in [Language::English, Language::Korean] {
        for (size, stacked) in [
            (Layout::WINDOW, false),
            ([1160.0, 600.0], false),
            ([800.0, 600.0], true),
            (Layout::MIN_WINDOW, true),
        ] {
            let mut app = test_app(egui::Context::default());
            app.layout.language = LanguageSettings::fixed(language);
            let record = dash_manifest_record()?;
            assert!(http_inspector_app::dash::is_dash_manifest_record(&record));
            app.requests.selected = Some(record.id());
            let _evicted = app.session.service.records_mut().push(record);

            if stacked {
                let list = render_settled(&mut app, size);
                click(&mut app, size, find_center(&list, "/demo.mpd")?);
            }
            let drawn = render_settled(&mut app, size);
            let full = language.detail().dash_media;
            let compact = language.detail().dash_media_compact;
            let use_full = stacked || (size[0] > 1200.0 && language == Language::Korean);
            let expected = if use_full { full } else { compact };
            let dash = drawn
                .iter()
                .find(|item| item.text == expected)
                .ok_or_else(|| {
                    format!(
                        "missing DASH button {expected:?} at {size:?}: {:?}",
                        drawn.iter().map(|item| &item.text).collect::<Vec<_>>()
                    )
                })?;
            assert!(dash.rect.right() <= size[0]);
            assert!(
                !drawn
                    .iter()
                    .any(|item| item.text.starts_with("DASH") && item.text.ends_with('…'))
            );
            if !use_full {
                assert!(!drawn.iter().any(|item| item.text == full));
            }
            let resend = if use_full {
                language.shared().edit_and_resend
            } else {
                language.shared().edit_and_resend_compact
            };
            let resend_y = text_center_y(&drawn, resend)?;
            assert!((dash.rect.center().y - resend_y).abs() < 4.0);
        }
    }
    Ok(())
}

#[test]
fn compact_dash_action_keeps_full_accessibility_name_and_tooltip() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(language);
        let record = dash_manifest_record()?;
        app.requests.selected = Some(record.id());
        let _evicted = app.session.service.records_mut().push(record);

        let size = if language == Language::English {
            Layout::WINDOW
        } else {
            [1160.0, 600.0]
        };
        let drawn = render_settled(&mut app, size);
        let button =
            find_center(&drawn, language.detail().dash_media_compact).map_err(|error| {
                format!(
                    "{error}: {:?}",
                    drawn.iter().map(|item| &item.text).collect::<Vec<_>>()
                )
            })?;
        let labels = collect_accesskit_button_labels(&mut app, size)?;
        assert!(
            labels
                .iter()
                .any(|label| label == language.detail().dash_media)
        );
        let hovered = hover_text(&mut app, size, button);
        assert!(
            hovered
                .iter()
                .any(|item| item.text == language.detail().dash_media)
        );
    }
    Ok(())
}

#[test]
fn hls_action_uses_full_and_compact_labels_at_supported_sizes() -> TestResult {
    for language in [Language::English, Language::Korean] {
        for (size, stacked) in [
            (Layout::WINDOW, false),
            ([1160.0, 600.0], false),
            ([800.0, 600.0], true),
            (Layout::MIN_WINDOW, true),
        ] {
            let mut app = test_app(egui::Context::default());
            app.layout.language = LanguageSettings::fixed(language);
            let record = hls_playlist_record()?;
            assert!(http_inspector_app::hls::is_hls_playlist_record(&record));
            app.requests.selected = Some(record.id());
            let _evicted = app.session.service.records_mut().push(record);

            if stacked {
                let list = render_settled(&mut app, size);
                click(&mut app, size, find_center(&list, "/index.m3u8")?);
            }
            let drawn = render_settled(&mut app, size);
            let full = language.detail().hls_media;
            let compact = language.detail().hls_media_compact;
            let use_full = stacked || (size[0] > 1200.0 && language == Language::Korean);
            let expected = if use_full { full } else { compact };
            let hls = drawn
                .iter()
                .find(|item| item.text == expected)
                .ok_or_else(|| {
                    format!(
                        "missing HLS button {expected:?} at {size:?}: {:?}",
                        drawn.iter().map(|item| &item.text).collect::<Vec<_>>()
                    )
                })?;
            assert!(hls.rect.right() <= size[0]);
            assert!(
                !drawn
                    .iter()
                    .any(|item| item.text.starts_with("HLS") && item.text.ends_with('…'))
            );
            if !use_full {
                assert!(!drawn.iter().any(|item| item.text == full));
            }
            let resend = if use_full {
                language.shared().edit_and_resend
            } else {
                language.shared().edit_and_resend_compact
            };
            let resend_y = text_center_y(&drawn, resend)?;
            assert!((hls.rect.center().y - resend_y).abs() < 4.0);
        }
    }
    Ok(())
}

#[test]
fn compact_hls_action_keeps_full_accessibility_name_and_tooltip() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(language);
        let record = hls_playlist_record()?;
        app.requests.selected = Some(record.id());
        let _evicted = app.session.service.records_mut().push(record);

        let size = if language == Language::English {
            Layout::WINDOW
        } else {
            [1160.0, 600.0]
        };
        let drawn = render_settled(&mut app, size);
        let button = find_center(&drawn, language.detail().hls_media_compact).map_err(|error| {
            format!(
                "{error}: {:?}",
                drawn.iter().map(|item| &item.text).collect::<Vec<_>>()
            )
        })?;
        let labels = collect_accesskit_button_labels(&mut app, size)?;
        assert!(
            labels
                .iter()
                .any(|label| label == language.detail().hls_media)
        );
        let hovered = hover_text(&mut app, size, button);
        assert!(
            hovered
                .iter()
                .any(|item| item.text == language.detail().hls_media)
        );
    }
    Ok(())
}

#[test]
fn long_url_keeps_headers_visible_at_supported_sizes() -> TestResult {
    for size in [
        Layout::WINDOW,
        Layout::MIN_WINDOW,
        NARROWEST_SPLIT,
        [800.0, 600.0],
    ] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(Language::English);
        let url = format!("http://fixture.test/items/{}", "a".repeat(3000));
        let record = ExchangeBuilder::http(Method::GET, url)?
            .respond(ResponseFixture::new(StatusCode::OK))?;
        app.requests.selected = Some(record.id());
        let _evicted = app.session.service.records_mut().push(record);

        if size[0] <= Layout::STACKED_LAYOUT_MAX_WIDTH {
            let list = render_settled(&mut app, size);
            let path = list
                .iter()
                .find(|item| item.text.starts_with("/items/"))
                .ok_or("long URL row is missing")?;
            click(&mut app, size, path.rect.center());
        }
        let drawn = render_settled(&mut app, size);
        let request_y = text_center_y(&drawn, Language::English.shared().request)?;
        assert!(request_y < size[1], "request headers hidden at {size:?}");
    }
    Ok(())
}

#[test]
fn request_line_context_menu_offers_copy_url_in_both_languages() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(language);
        let record = sample_http_record()?;
        app.requests.selected = Some(record.id());
        let _evicted = app.session.service.records_mut().push(record);

        let drawn = render_settled(&mut app, Layout::WINDOW);
        let line = drawn
            .iter()
            .find(|item| item.text.contains("http://fixture.test/items"))
            .ok_or("request line is missing")?;
        let pos = line.rect.center();
        let _ = render_frame(&mut app, Layout::WINDOW, vec![Event::PointerMoved(pos)]);
        let _ = render_frame(
            &mut app,
            Layout::WINDOW,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        );
        let _ = render_frame(
            &mut app,
            Layout::WINDOW,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        let settled = render_settled(&mut app, Layout::WINDOW);
        assert!(
            settled
                .iter()
                .any(|item| item.text == language.detail().copy_url),
            "missing Copy URL menu item for {language:?}"
        );
    }
    Ok(())
}

fn click(app: &mut InspectorApp, size: [f32; 2], pos: Pos2) {
    let _ = render_frame(app, size, vec![Event::PointerMoved(pos)]);
    let _ = render_frame(
        app,
        size,
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    let _ = render_frame(
        app,
        size,
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
}

fn find_center(drawn: &[DrawnText], label: &str) -> Result<Pos2, String> {
    drawn
        .iter()
        .find(|item| item.text == label)
        .map(|item| item.rect.center())
        .ok_or_else(|| format!("missing {label:?}"))
}

fn hover_text(app: &mut InspectorApp, size: [f32; 2], pos: Pos2) -> Vec<DrawnText> {
    let mut time = app.context.input(|input| input.time);
    time += 0.05;
    let _ = run_app_frame(app, size, time, vec![Event::PointerMoved(pos)]);
    time += 1.0;
    let _ = run_app_frame(app, size, time, Vec::new());
    time += 0.05;
    let output = run_app_frame(app, size, time, Vec::new());
    collect_text_shapes(&output.shapes)
}

fn collect_accesskit_button_labels(
    app: &mut InspectorApp,
    size: [f32; 2],
) -> Result<Vec<String>, String> {
    app.context.enable_accesskit();
    let mut time = app.context.input(|input| input.time);
    let mut update = None;
    for _ in 0..4 {
        time += 0.05;
        let output = run_app_frame(app, size, time, Vec::new());
        if output.platform_output.accesskit_update.is_some() {
            update = output.platform_output.accesskit_update;
        }
    }
    let tree = update.ok_or_else(|| "missing accesskit update".to_owned())?;
    Ok(tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect())
}

#[test]
fn narrow_640x420_keeps_detail_action_buttons_on_one_row() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(language);
        let record = sample_http_record()?;
        let _evicted = app.session.service.records_mut().push(record);

        let list = render_settled(&mut app, Layout::MIN_WINDOW);
        click(&mut app, Layout::MIN_WINDOW, find_center(&list, "/items")?);
        let detail = render_settled(&mut app, Layout::MIN_WINDOW);

        let resend_y = text_center_y(&detail, language.shared().edit_and_resend)
            .or_else(|_| text_center_y(&detail, language.shared().edit_and_resend_compact))?;
        let copy_y = text_center_y(&detail, language.copy_curl().copy_as_curl)
            .or_else(|_| text_center_y(&detail, language.copy_curl().copy_as_curl_compact))?;
        assert!(
            (resend_y - copy_y).abs() < 4.0,
            "{language:?}: expected action buttons on one row, got resend_y={resend_y} copy_y={copy_y}"
        );
    }
    Ok(())
}

#[test]
fn narrowest_split_uses_short_labels_with_full_accessibility_names_and_tooltips() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(language);
        let record = sample_http_record()?;
        app.requests.selected = Some(record.id());
        let _evicted = app.session.service.records_mut().push(record);

        let drawn = render_settled(&mut app, NARROWEST_SPLIT);
        let short_resend = language.shared().edit_and_resend_compact;
        let short_copy = language.copy_curl().copy_as_curl_compact;
        let full_resend = language.shared().edit_and_resend;
        let full_copy = language.copy_curl().copy_as_curl;

        let resend_y = text_center_y(&drawn, short_resend)?;
        let copy_y = text_center_y(&drawn, short_copy)?;
        assert!(
            (resend_y - copy_y).abs() < 4.0,
            "{language:?}: expected short action buttons on one row, got resend_y={resend_y} copy_y={copy_y}"
        );
        assert!(text_center_y(&drawn, full_resend).is_err());
        assert!(text_center_y(&drawn, full_copy).is_err());

        let button_labels = collect_accesskit_button_labels(&mut app, NARROWEST_SPLIT)?;
        assert!(
            button_labels.iter().any(|label| label == full_resend),
            "{language:?}: missing full accessibility name {full_resend:?} in {button_labels:?}"
        );
        assert!(
            button_labels.iter().any(|label| label == full_copy),
            "{language:?}: missing full accessibility name {full_copy:?} in {button_labels:?}"
        );

        let resend_hover = hover_text(
            &mut app,
            NARROWEST_SPLIT,
            find_center(&drawn, short_resend)?,
        );
        assert!(
            resend_hover.iter().any(|item| item.text == full_resend),
            "{language:?}: hovering short resend button did not show full label tooltip"
        );
        let copy_hover = hover_text(&mut app, NARROWEST_SPLIT, find_center(&drawn, short_copy)?);
        assert!(
            copy_hover.iter().any(|item| item.text == full_copy),
            "{language:?}: hovering short copy button did not show full label tooltip"
        );
    }
    Ok(())
}

#[test]
fn wide_window_keeps_full_detail_action_labels() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(language);
        let record = sample_http_record()?;
        app.requests.selected = Some(record.id());
        let _evicted = app.session.service.records_mut().push(record);

        let drawn = render_settled(&mut app, Layout::WINDOW);
        let resend_y = text_center_y(&drawn, language.shared().edit_and_resend)?;
        let copy_y = text_center_y(&drawn, language.copy_curl().copy_as_curl)?;
        let headers_y = text_center_y(&drawn, language.detail().headers)?;
        assert!((resend_y - headers_y).abs() < 2.0);
        assert!((copy_y - headers_y).abs() < 2.0);
    }
    Ok(())
}

#[test]
fn connect_record_disables_resend_with_reason_tooltip() -> TestResult {
    for language in [Language::English, Language::Korean] {
        let expected_reason = domain::replay_error(language, &ReplayError::ConnectTunnel);
        for (size, label) in [
            (Layout::WINDOW, language.shared().edit_and_resend),
            (NARROWEST_SPLIT, language.shared().edit_and_resend_compact),
        ] {
            let mut app = test_app(egui::Context::default());
            app.layout.language = LanguageSettings::fixed(language);
            let record =
                ExchangeBuilder::connect("secure.example.test:443").inspection_established()?;
            app.requests.selected = Some(record.id());
            let _evicted = app.session.service.records_mut().push(record);

            let drawn = render_settled(&mut app, size);
            let pos = find_center(&drawn, label)?;
            let hovered = hover_text(&mut app, size, pos);
            assert!(
                hovered.iter().any(|item| item.text == expected_reason),
                "{language:?} at {size:?}: missing disabled tooltip {expected_reason:?}"
            );

            click(&mut app, size, pos);
            let after_click = render_settled(&mut app, size);
            assert!(
                !after_click
                    .iter()
                    .any(|item| item.text == language.replay().send),
                "{language:?} at {size:?}: clicking disabled resend button should not open replay"
            );
        }
    }
    Ok(())
}

#[test]
fn minimum_detail_width_keeps_both_action_groups_together() -> TestResult {
    use crate::detail::detail_tabs::DetailTab;
    use http_inspector_app::content::format::ViewMode;

    for language in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(language);
        app.layout.detail_share = 0.0;
        app.detail.tab = DetailTab::Body;
        app.detail.body_mode = ViewMode::Tree;
        let record = ExchangeBuilder::http(Method::GET, "http://fixture.test/items")?.respond(
            ResponseFixture::new(StatusCode::OK)
                .header(
                    http::header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                )
                .body(br#"{"items":[1,2]}"#.to_vec(), BodyLifecycle::Complete),
        )?;
        app.requests.selected = Some(record.id());
        let _ = app.session.service.records_mut().push(record);
        let shared = language.shared();
        let drawn = super::support::render_until(&mut app, shared.collapse_all)?;
        for (left, right) in [
            (
                shared.edit_and_resend_compact,
                language.copy_curl().copy_as_curl_compact,
            ),
            (shared.expand_all, shared.collapse_all),
        ] {
            let first = find_center(&drawn, left)?;
            let last = find_center(&drawn, right)?;
            assert!(
                first.x < last.x && (first.y - last.y).abs() < 4.0,
                "{left} {first:?}, {right} {last:?}"
            );
        }
    }
    Ok(())
}
