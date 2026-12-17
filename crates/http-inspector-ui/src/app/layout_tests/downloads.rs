use super::support::{
    DrawnText, assert_no_text_overlap, click, press_key, render_settled, test_app,
};
use crate::app::{Dialogs, InspectorApp, Layout, MainView};
use crate::i18n::{Language, LanguageSettings};
use eframe::egui;
use http_inspector_app::settings::{DownloadMode, Settings};

fn choose(app: &mut InspectorApp, size: [f32; 2], label: &str) -> Result<(), String> {
    let items = render_settled(app, size);
    let button = items
        .iter()
        .find(|item| item.text == label)
        .ok_or_else(|| {
            format!(
                "missing {label:?} in {:?}",
                items.iter().map(|item| &item.text).collect::<Vec<_>>()
            )
        })?;
    click(app, size, button.rect.center());
    Ok(())
}

fn verify_layout(app: &mut InspectorApp, size: [f32; 2]) -> Vec<DrawnText> {
    let drawn = render_settled(app, size);
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
    assert_no_text_overlap(&drawn, viewport, "downloads");
    drawn
}

#[test]
fn downloads_preserve_navigation_and_settings_fit_both_languages() -> Result<(), String> {
    for lang in [Language::English, Language::Korean] {
        let text = lang.downloads();
        for size in [
            Layout::MIN_WINDOW,
            [800.0, 600.0],
            [1216.0, 600.0],
            Layout::WINDOW,
        ] {
            let mut app = test_app(egui::Context::default());
            app.layout.language = LanguageSettings::fixed(lang);
            app.switch_view(MainView::Map);
            verify_layout(&mut app, size);
            choose(&mut app, size, text.title)?;
            assert!(app.dialogs.downloads.visible());
            let drawn = verify_layout(&mut app, size);
            assert!(drawn.iter().any(|item| item.text == text.empty));
            choose(&mut app, size, text.preferences)?;
            let drawn = verify_layout(&mut app, size);
            for label in [
                text.full,
                text.playback,
                text.record_live,
                text.folder,
                lang.save().browse,
                text.allow,
            ] {
                assert!(drawn.iter().any(|item| item.text == label), "{label}");
            }
            choose(&mut app, size, text.full)?;
            choose(&mut app, size, lang.shared().cancel)?;
            assert_eq!(
                app.dialogs.downloads.manager.settings().mode,
                DownloadMode::Off
            );
            let mut time = app.context.input(|i| i.time);
            press_key(&mut app, size, &mut time, egui::Key::Escape);
            assert!(!app.dialogs.downloads.visible());
            assert_eq!(app.layout.main_view, MainView::Map);
            app.go_back();
            assert_eq!(app.layout.main_view, MainView::Requests);
        }
    }
    Ok(())
}

#[test]
fn preferences_apply_only_after_a_successful_save() -> Result<(), Box<dyn std::error::Error>> {
    let size = Layout::WINDOW;
    let mut app = test_app(egui::Context::default());
    let text = app.language().downloads();
    let temp = tempfile::tempdir()?;
    let available = Settings::at(temp.path());
    for settings in [Settings::unavailable(), available.clone()] {
        app.dialogs = Dialogs::with_settings(settings);
        choose(&mut app, size, text.title)?;
        choose(&mut app, size, text.preferences)?;
        choose(&mut app, size, text.playback)?;
        choose(&mut app, size, "Save")?;
        let items = verify_layout(&mut app, size);
        let expected = available.media_downloads().mode;
        assert_eq!(app.dialogs.downloads.manager.settings().mode, expected);
        assert_eq!(
            items.iter().any(|item| item.text == text.save_failed),
            expected == DownloadMode::Off
        );
    }
    assert_eq!(available.media_downloads().mode, DownloadMode::Playback);
    Ok(())
}

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn playlist(cached: bool) -> TestResult<http_inspector_app::hls::MediaDownloadPlan> {
    use http::{Method, StatusCode};
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};
    use http_inspector_app::{hls, storage::Storage};
    let capture = |name: &str, body: &[u8]| {
        ExchangeBuilder::inspected_https(Method::GET, format!("https://example.test/{name}"))?
            .header(
                http::header::USER_AGENT,
                http::HeaderValue::from_static("Chrome/131.0"),
            )
            .respond(
                ResponseFixture::new(StatusCode::OK).body(body.to_vec(), BodyLifecycle::Complete),
            )
    };
    let manifest = capture(
        "clip.m3u8?sig=private",
        b"#EXTM3U\n#EXTINF:15,\na.ts\n#EXTINF:15,\nb.ts\n#EXT-X-ENDLIST\n",
    )?;
    let mut records = vec![manifest.clone(), capture("a.ts", &[0x47; 188 * 3])?];
    if cached {
        records.push(capture("b.ts", &[0x47; 188 * 3])?);
    }
    let session = hls::inspect_captured(&manifest, &records, &Storage::unavailable())?;
    let mut plan = session
        .variants
        .first()
        .and_then(hls::HlsVariantEntry::media)
        .ok_or("missing variant")?
        .clone();
    plan.convert_to_mp4 = false;
    plan.suggested_file_name = "clip.ts".to_owned();
    Ok(plan)
}

#[test]
fn hidden_download_finishes_and_busy_credentials_require_new_input() -> TestResult {
    use http_inspector_app::{media::Status, settings::MediaSettings};
    use std::time::{Duration, Instant};
    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let manager = &mut app.dialogs.downloads.manager;
    manager.configure(MediaSettings {
        concurrency: 1,
        directory: temp.path().to_owned(),
        ..MediaSettings::default()
    });
    // Until the first poll the cached worker owns the sole slot. All other
    // plans remain paused or awaiting input and cannot access the network.
    let completed = submit(manager, temp.path(), true, "")?;
    let waiting = submit(manager, temp.path(), false, "never=shown")?;
    let paused = submit(manager, temp.path(), false, "")?;
    manager.pause(paused, true);
    let size = Layout::MIN_WINDOW;
    let end = Instant::now() + Duration::from_secs(5);
    while app
        .dialogs
        .downloads
        .manager
        .job(completed)
        .is_some_and(|j| j.status.active())
    {
        assert!(Instant::now() < end);
        app.update(&app.context.clone());
    }
    assert!(app.dialogs.downloads.has_notice());
    assert_eq!(
        app.dialogs
            .downloads
            .manager
            .job(completed)
            .map(|j| j.status),
        Some(Status::Completed)
    );
    choose(&mut app, size, "Downloads 1")?;
    let items = verify_layout(&mut app, size);
    for label in ["All 3", "Active 1", "Finished 1", "Failed 1", "0:30", "2/2"] {
        assert!(items.iter().any(|item| item.text == label), "{label}");
    }
    check_populated_layout(&mut app)?;
    choose(&mut app, size, "Needs credentials")?;
    let items = verify_layout(&mut app, size);
    for label in [
        "Cookie",
        "Authorization",
        "https://example.test",
        "Authenticate",
        "Cancel",
    ] {
        assert!(items.iter().any(|item| item.text == label), "{label}");
    }
    assert!(
        !items
            .iter()
            .any(|item| item.text.contains("never") || item.text.contains("private"))
    );
    choose(&mut app, size, "Cancel")?;
    assert_eq!(
        app.dialogs.downloads.manager.job(waiting).map(|j| j.status),
        Some(Status::Cancelled)
    );
    choose(&mut app, size, "Paused")?;
    choose(&mut app, size, "Cancel")?;
    assert_eq!(app.dialogs.downloads.manager.active_count(), 0);
    Ok(())
}

fn submit(
    manager: &mut http_inspector_app::media::MediaManager,
    path: &std::path::Path,
    cached: bool,
    cookie: &str,
) -> TestResult<http_inspector_app::media::JobId> {
    use http_inspector_app::{hls::ManualAuth, storage::Storage};
    let plan = playlist(cached)?;
    assert!(plan.can_download());
    Ok(manager
        .start_hls(
            plan,
            path.to_owned(),
            None,
            &Storage::unavailable(),
            std::sync::Arc::new(|| ()),
            ManualAuth {
                displayed_origin: "https://example.test".to_owned(),
                cookie: cookie.to_owned(),
                authorization: String::new(),
            },
        )
        .map_err(|_| "fixture start failed")?)
}

#[test]
fn narrow_filter_keeps_match_options_and_help_in_reach() -> TestResult {
    use crate::i18n::domain;
    use http_inspector_app::analysis::search::{MatchOptions, SearchScope};

    let size = Layout::MIN_WINDOW;
    for lang in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(lang);
        let scope = SearchScope::ResponseBody;
        app.requests.search.search_now(
            (
                "users[",
                scope,
                MatchOptions {
                    regex: true,
                    ..MatchOptions::default()
                },
            ),
            app.session.records(),
            &app.context.clone(),
        );
        let label = crate::workbench::text::menu_label(domain::search_scope(lang, scope));
        choose(&mut app, size, &label)?;
        let drawn = render_settled(&mut app, size);
        for expected in ["Aa", ".*", "?"] {
            assert!(drawn.iter().any(|item| item.text == expected), "{expected}");
        }
        choose(&mut app, size, domain::search_scope(lang, SearchScope::Url))?;
        let items = render_settled(&mut app, size);
        assert!(items.iter().any(|item| item.text == "URL ▼"));
        assert!(!egui::Popup::is_any_open(&app.context));
    }
    Ok(())
}

#[test]
fn playback_menu_and_keyboard_selection_control_a_live_recording() -> TestResult {
    use http::{Method, StatusCode};
    use http_inspector_app::exchange::{
        BodyLifecycle, ExchangeBuilder, ResponseFixture, SessionId,
    };
    use http_inspector_app::media::Status;
    use std::time::{Duration, Instant};

    let size = Layout::MIN_WINDOW;
    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let settings = Settings::at(temp.path());
    let mut policy = settings.media_downloads();
    policy.directory = temp.path().to_owned();
    settings.save_media_downloads(&policy)?;
    app.dialogs = Dialogs::with_settings(settings.clone());
    choose(&mut app, size, "Downloads")?;
    choose(&mut app, size, "Auto-save · Off ▼")?;
    choose(&mut app, size, "Playback only")?;
    assert_eq!(settings.media_downloads().mode, DownloadMode::Playback);

    let session = SessionId::next();
    for (name, body) in [
        (
            "live.m3u8?sig=private",
            "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:15\n#EXTINF:3,\na.ts\n#EXTINF:3,\nb.ts",
        ),
        ("a.ts", "a"),
        ("b.ts", "b"),
    ] {
        let record = ExchangeBuilder::http(Method::GET, format!("http://cdn.test/{name}"))?
            .session(session)
            .respond(
                ResponseFixture::new(StatusCode::OK)
                    .body(body.as_bytes().to_vec(), BodyLifecycle::Complete),
            )?;
        let _events = app.session.service.push_record(record);
    }
    app.dialogs.downloads.manager.capture(
        &app.session.service,
        3,
        app.session.body_saving.storage(),
        crate::dialogs::background_task::wake(&app.context),
    );
    let timeout = Instant::now() + Duration::from_secs(5);
    while app.dialogs.downloads.manager.active_count() == 0 {
        assert!(Instant::now() < timeout);
        app.update(&app.context.clone());
    }

    let mut time = app.context.input(|i| i.time);
    press_key(&mut app, size, &mut time, egui::Key::ArrowDown);
    let drawn = verify_layout(&mut app, size);
    for label in ["Recording", "Stop and save", "Discard"] {
        assert!(drawn.iter().any(|item| item.text == label), "{label}");
    }
    assert!(!drawn.iter().any(|item| item.text.contains("private")));
    choose(&mut app, size, "Discard")?;
    assert_eq!(
        app.dialogs
            .downloads
            .manager
            .jobs()
            .first()
            .map(|j| j.status),
        Some(Status::Cancelled)
    );
    Ok(())
}

fn check_populated_layout(app: &mut InspectorApp) -> Result<(), String> {
    for size in [[800.0, 600.0], Layout::WINDOW] {
        let items = verify_layout(app, size);
        for label in [
            "HLS · clip.ts",
            "Needs credentials",
            "Paused",
            "0:30",
            "2/2",
        ] {
            let rect = items
                .iter()
                .find(|item| item.text == label)
                .ok_or_else(|| format!("missing {label}"))?
                .rect;
            let font = if matches!(label, "Needs credentials" | "Paused") {
                crate::style::fonts::control()
            } else {
                crate::style::fonts::data()
            };
            let width = app.context.fonts_mut(|f| {
                f.layout_no_wrap(label.to_owned(), font, egui::Color32::PLACEHOLDER)
                    .mesh_bounds
                    .width()
            });
            assert!(rect.width() + 1.0 >= width, "clipped {label} at {size:?}");
        }
        assert!(!items.iter().any(|item| item.text.contains('%')));
        let progress = items
            .iter()
            .find(|item| item.text == "0/2")
            .ok_or("missing paused segment count")?;
        let hover = super::support::hover_text(app, size, progress.rect.center());
        assert!(hover.iter().any(|item| item.text == "0%"));
        let _ = super::support::render_frame(app, size, vec![egui::Event::PointerGone]);
    }
    Ok(())
}

#[test]
fn inline_errors_preserve_typing_and_focus_across_download_fields() -> TestResult {
    use super::support::render_frame;
    let size = Layout::WINDOW;
    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let settings = Settings::at(temp.path());
    let mut policy = settings.media_downloads();
    policy.directory = temp.path().to_owned();
    settings.save_media_downloads(&policy)?;
    app.dialogs = Dialogs::with_settings(settings.clone());
    let text = app.language().downloads();
    choose(&mut app, size, text.title)?;
    choose(&mut app, size, text.preferences)?;
    let select_all = egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    let mut previous = None;
    for (label, invalid, error, valid, suffix) in [
        (
            "example.org, example.net",
            "bad domain",
            text.bad_domains,
            "good",
            ".example",
        ),
        (
            "ads.example.org",
            "https://bad",
            text.bad_domains,
            "blocked",
            ".example",
        ),
        (
            temp.path().to_str().ok_or("test directory")?,
            "relative",
            text.bad_directory,
            "/tmp",
            "/media",
        ),
    ] {
        choose(&mut app, size, label)?;
        let focused = app.context.memory(egui::Memory::focused);
        assert!(focused.is_some());
        assert_ne!(focused, previous);
        previous = focused;
        let _ = render_frame(&mut app, size, vec![select_all.clone()]);
        for c in invalid.chars() {
            let _ = render_frame(&mut app, size, vec![egui::Event::Text(c.to_string())]);
        }
        let drawn = render_settled(&mut app, size);
        assert!(drawn.iter().any(|item| item.text == error));
        assert_eq!(app.context.memory(egui::Memory::focused), focused);
        assert!(drawn.iter().any(|item| item.text == invalid));
        let _ = render_frame(&mut app, size, vec![select_all.clone()]);
        let _ = render_frame(&mut app, size, vec![egui::Event::Text(valid.to_owned())]);
        let drawn = render_settled(&mut app, size);
        assert!(!drawn.iter().any(|item| item.text == error));
        assert_eq!(app.context.memory(egui::Memory::focused), focused);
        let _ = render_frame(&mut app, size, vec![egui::Event::Text(suffix.to_owned())]);
    }
    choose(&mut app, size, "Save")?;
    let saved = settings.media_downloads();
    assert_eq!(saved.allow_domains, ["good.example"]);
    assert_eq!(saved.exclude_domains, ["blocked.example"]);
    assert_eq!(saved.directory, std::path::Path::new("/tmp/media"));
    Ok(())
}
