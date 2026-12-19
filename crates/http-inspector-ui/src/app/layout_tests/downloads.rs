use super::support::{
    DrawnText, assert_no_text_overlap, click, press_key, render_settled, test_app,
};
use crate::app::{Dialogs, InspectorApp, Layout, MainView};
use crate::i18n::{Language, LanguageSettings};
use eframe::egui;
use http_inspector_app::media::Job;
use http_inspector_app::settings::{DownloadFormat, DownloadMode, MediaSettings, Settings};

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

fn all_formats() -> impl Iterator<Item = DownloadFormat> {
    DownloadFormat::STREAMS
        .into_iter()
        .chain(DownloadFormat::IMAGES)
        .chain(DownloadFormat::DOCUMENTS)
        .chain(DownloadFormat::MEDIA)
        .chain(DownloadFormat::FILES)
}

fn scroll_settings_to_end(app: &mut InspectorApp, size: [f32; 2]) {
    let _ = super::support::render_frame(
        app,
        size,
        vec![
            egui::Event::PointerMoved(egui::pos2(size[0] / 2.0, size[1] / 2.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Page,
                delta: egui::vec2(0.0, -5.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            },
        ],
    );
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
            for format in all_formats() {
                let label = format.label();
                assert!(
                    drawn.iter().any(|item| item.text == label),
                    "{label} at {size:?}"
                );
            }
            for label in [
                text.automatic,
                text.extensions,
                text.folder,
                lang.save().browse,
            ] {
                assert!(
                    drawn.iter().any(|item| item.text == label),
                    "{label} at {size:?}"
                );
            }
            choose(&mut app, size, "HLS")?;
            assert!(!drawn.iter().any(|item| item.text == text.minimum));
            choose(&mut app, size, text.more)?;
            if !verify_layout(&mut app, size)
                .iter()
                .any(|item| item.text == text.minimum)
            {
                scroll_settings_to_end(&mut app, size);
            }
            let drawn = verify_layout(&mut app, size);
            for label in [text.full, text.playback, text.record_live, text.minimum] {
                assert!(
                    drawn.iter().any(|item| item.text == label),
                    "{label} at {size:?}"
                );
            }
            choose(&mut app, size, text.playback)?;
            choose(&mut app, size, text.less)?;
            scroll_settings_to_end(&mut app, size);
            assert!(
                verify_layout(&mut app, size)
                    .iter()
                    .any(|item| item.text == text.allow)
            );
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
    available.save_media_downloads(&MediaSettings::default())?;
    for (settings, expected) in [
        (Settings::unavailable(), DownloadMode::Off),
        (available.clone(), DownloadMode::Playback),
    ] {
        app.dialogs = Dialogs::with_settings(settings);
        choose(&mut app, size, text.title)?;
        choose(&mut app, size, text.preferences)?;
        choose(&mut app, size, "DASH")?;
        choose(&mut app, size, text.more)?;
        choose(&mut app, size, text.playback)?;
        choose(&mut app, size, "Save")?;
        let items = verify_layout(&mut app, size);
        assert_eq!(app.dialogs.downloads.manager.settings().mode, expected);
        assert_eq!(
            items.iter().any(|item| item.text == text.save_failed),
            expected == DownloadMode::Off
        );
    }
    assert_eq!(available.media_downloads().mode, DownloadMode::Off);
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
        .is_some_and(|j| j.status().active())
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
            .map(Job::status),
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
        app.dialogs.downloads.manager.job(waiting).map(Job::status),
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
    settings.save_media_downloads(&MediaSettings::default())?;
    let mut policy = settings.media_downloads();
    policy.directory = temp.path().to_owned();
    settings.save_media_downloads(&policy)?;
    app.dialogs = Dialogs::with_settings(settings);
    choose(&mut app, size, "Downloads")?;
    choose(&mut app, size, "Auto-save · Off ▼")?;
    choose(&mut app, size, "Playback only")?;
    assert_eq!(
        app.dialogs.downloads.manager.settings().mode,
        DownloadMode::Playback
    );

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
            .map(Job::status),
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

fn window_focus(app: &InspectorApp) -> Option<egui::Id> {
    app.context.data(|data| {
        data.get_temp::<Option<egui::Id>>(egui::Id::unique("child-focus"))
            .flatten()
    })
}

#[test]
fn inline_errors_preserve_typing_and_focus_across_download_fields() -> TestResult {
    use super::support::render_frame;
    let size = Layout::WINDOW;
    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let settings = Settings::at(temp.path());
    settings.save_media_downloads(&MediaSettings::default())?;
    let mut policy = settings.media_downloads();
    policy.directory = temp.path().to_owned();
    settings.save_media_downloads(&policy)?;
    app.dialogs = Dialogs::with_settings(settings);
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
            "epub, log",
            "bad*ext",
            text.bad_extensions,
            ".epub",
            ", log",
        ),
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
        let focused = window_focus(&app);
        assert!(focused.is_some());
        assert_ne!(focused, previous);
        previous = focused;
        let _ = render_frame(&mut app, size, vec![select_all.clone()]);
        for c in invalid.chars() {
            let _ = render_frame(&mut app, size, vec![egui::Event::Text(c.to_string())]);
        }
        let drawn = render_settled(&mut app, size);
        assert!(drawn.iter().any(|item| item.text == error));
        assert_eq!(window_focus(&app), focused);
        assert!(drawn.iter().any(|item| item.text == invalid));
        let _ = render_frame(&mut app, size, vec![select_all.clone()]);
        let _ = render_frame(&mut app, size, vec![egui::Event::Text(valid.to_owned())]);
        let drawn = render_settled(&mut app, size);
        assert!(!drawn.iter().any(|item| item.text == error));
        assert_eq!(window_focus(&app), focused);
        let _ = render_frame(&mut app, size, vec![egui::Event::Text(suffix.to_owned())]);
    }
    choose(&mut app, size, "Save")?;
    let saved = app.dialogs.downloads.manager.settings();
    assert_eq!(saved.extra_extensions, [".epub", "log"]);
    assert!(saved.enabled());
    assert!(!saved.has_streams());
    assert_eq!(saved.allow_domains, ["good.example"]);
    assert_eq!(saved.exclude_domains, ["blocked.example"]);
    assert_eq!(saved.directory, std::path::Path::new("/tmp/media"));
    Ok(())
}

#[test]
fn format_checkboxes_save_only_the_selected_types_across_reopens() -> TestResult {
    use DownloadFormat::{Dash, Hls, Html, Jpeg};

    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let settings = Settings::at(temp.path());
    settings.save_media_downloads(&MediaSettings::default())?;
    let size = Layout::WINDOW;
    let text = app.language().downloads();
    let formats = [Jpeg, Html, Hls, Dash];
    // Start with just JPEG and HTML, then visit all sixteen combinations.
    let mut previous = std::collections::BTreeSet::new();
    app.dialogs = Dialogs::with_settings(settings);
    choose(&mut app, size, text.title)?;
    for mask in (3..16).chain(0..3) {
        choose(&mut app, size, text.preferences)?;
        let mut selected = std::collections::BTreeSet::new();
        for (bit, format) in formats.iter().copied().enumerate() {
            let checked = mask & (1 << bit) != 0;
            if checked {
                selected.insert(format);
            }
            if checked != previous.contains(&format) {
                choose(&mut app, size, format.label())?;
            }
        }
        choose(&mut app, size, "Save")?;
        let saved = app.dialogs.downloads.manager.settings();
        assert_eq!(saved.formats, selected);
        previous = selected;
        assert_eq!(saved.enabled(), mask != 0);

        if mask == 0 {
            assert_eq!(saved.mode, DownloadMode::Off);
            assert_eq!(saved.paused_mode, None);
        }
    }
    Ok(())
}

#[test]
fn quick_off_stops_files_and_preserves_selection() -> TestResult {
    let size = Layout::MIN_WINDOW;
    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let settings = Settings::at(temp.path());
    settings.save_media_downloads(&MediaSettings::default())?;
    app.dialogs = Dialogs::with_settings(settings);
    for label in ["Downloads", "Download settings", "JPEG", "HTML", "Save"] {
        choose(&mut app, size, label)?;
    }
    let initial = app.dialogs.downloads.manager.settings().clone();
    assert!(initial.enabled() && initial.has_files() && !initial.has_streams());
    verify_layout(&mut app, size);
    choose(&mut app, size, "Auto-save · Files only ▼")?;
    choose(&mut app, size, "Off")?;
    let paused = app.dialogs.downloads.manager.settings();
    assert_eq!(paused.mode, DownloadMode::Off);
    assert_eq!(paused.formats, initial.formats);
    assert!(!app.dialogs.downloads.manager.settings().enabled());
    choose(&mut app, size, "Auto-save · Off ▼")?;
    choose(&mut app, size, "Files only")?;
    assert_eq!(app.dialogs.downloads.manager.settings(), &initial);
    Ok(())
}

#[test]
fn resuming_files_only_preserves_playback_when_streams_return() -> TestResult {
    let size = Layout::WINDOW;
    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let settings = Settings::at(temp.path());
    settings.save_media_downloads(&MediaSettings::default())?;
    app.dialogs = Dialogs::with_settings(settings);
    for label in [
        "Downloads",
        "Download settings",
        "HLS",
        "JPEG",
        "More",
        "Playback only",
        "Save",
    ] {
        choose(&mut app, size, label)?;
    }
    let initial = app.dialogs.downloads.manager.settings().clone();
    assert_eq!(initial.mode, DownloadMode::Playback);
    for label in [
        "Download settings",
        "HLS",
        "Save",
        "Auto-save · Files only ▼",
        "Off",
        "Auto-save · Off ▼",
        "Files only",
    ] {
        choose(&mut app, size, label)?;
    }
    let files = app.dialogs.downloads.manager.settings();
    assert!(files.enabled());
    assert_eq!(files.formats, [DownloadFormat::Jpeg].into());
    for label in ["Download settings", "HLS", "Save"] {
        choose(&mut app, size, label)?;
    }
    assert_eq!(app.dialogs.downloads.manager.settings(), &initial);
    Ok(())
}

#[test]
fn every_format_can_be_selected_with_stream_playback() -> TestResult {
    let size = Layout::WINDOW;
    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let settings = Settings::at(temp.path());
    settings.save_media_downloads(&MediaSettings::default())?;
    app.dialogs = Dialogs::with_settings(settings);
    let text = app.language().downloads();
    choose(&mut app, size, text.title)?;
    choose(&mut app, size, text.preferences)?;
    for format in all_formats() {
        choose(&mut app, size, format.label())?;
    }
    choose(&mut app, size, text.more)?;
    choose(&mut app, size, text.playback)?;
    choose(&mut app, size, "Save")?;
    let saved = app.dialogs.downloads.manager.settings().clone();
    assert_eq!(saved.formats, all_formats().collect());
    assert_eq!(saved.mode, DownloadMode::Playback);
    let items = verify_layout(&mut app, Layout::MIN_WINDOW);
    assert!(
        items
            .iter()
            .any(|item| item.text == "Auto-save · Files + playback ▼")
    );
    choose(&mut app, size, text.preferences)?;
    choose(&mut app, size, text.automatic)?;
    choose(&mut app, size, "Save")?;
    assert_eq!(
        app.dialogs.downloads.manager.settings().mode,
        DownloadMode::Off
    );
    assert_eq!(
        app.dialogs.downloads.manager.settings().formats,
        saved.formats
    );
    choose(&mut app, size, text.preferences)?;
    choose(&mut app, size, text.automatic)?;
    choose(&mut app, size, "Save")?;
    assert_eq!(app.dialogs.downloads.manager.settings(), &saved);
    Ok(())
}

#[test]
fn re_enabling_auto_save_restores_playback_for_both_streams() -> TestResult {
    let size = Layout::WINDOW;
    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let settings = Settings::at(temp.path());
    settings.save_media_downloads(&MediaSettings::default())?;
    app.dialogs = Dialogs::with_settings(settings);
    for label in ["Downloads", "Auto-save · Off ▼", "Playback only"] {
        choose(&mut app, size, label)?;
    }
    let initial = app.dialogs.downloads.manager.settings().clone();
    assert_eq!(initial.mode, DownloadMode::Playback);
    assert_eq!(initial.formats, DownloadFormat::STREAMS.into());
    for expected in [DownloadMode::Off, DownloadMode::Playback] {
        for label in ["Download settings", "Auto-save", "Save"] {
            choose(&mut app, size, label)?;
        }
        let saved = app.dialogs.downloads.manager.settings();
        assert_eq!(saved.mode, expected);
        assert_eq!(saved.formats, initial.formats);
        assert_eq!(
            saved.paused_mode,
            (expected == DownloadMode::Off).then_some(DownloadMode::Playback)
        );
    }
    assert_eq!(app.dialogs.downloads.manager.settings(), &initial);
    Ok(())
}

fn capture_files(app: &mut InspectorApp) -> TestResult {
    use http::{HeaderValue, Method, StatusCode, header};
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};
    use std::time::{Duration, Instant};

    for (path, mime) in [
        ("index.html", "text/html"),
        ("photo.jpg", "image/jpeg"),
        ("excluded.png", "image/png"),
        ("invalid.html", "text/html"),
    ] {
        let mut fixture = ResponseFixture::new(StatusCode::OK)
            .header(header::CONTENT_TYPE, HeaderValue::from_static(mime));
        if path == "invalid.html" {
            fixture = fixture.header(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        let record =
            ExchangeBuilder::http(Method::GET, format!("http://cdn.test/{path}?token=private"))?
                .respond(fixture.body(b"example".to_vec(), BodyLifecycle::Complete))?;
        let _events = app.session.service.push_record(record);
    }
    app.dialogs.downloads.manager.capture(
        &app.session.service,
        4,
        app.session.body_saving.storage(),
        crate::dialogs::background_task::wake(&app.context),
    );
    let timeout = Instant::now() + Duration::from_secs(5);
    while app.dialogs.downloads.manager.jobs().len() < 3
        || app.dialogs.downloads.manager.active_count() > 0
    {
        assert!(Instant::now() < timeout);
        app.update(&app.context.clone());
    }
    assert_eq!(app.dialogs.downloads.manager.jobs().len(), 3);
    Ok(())
}

#[test]
fn captured_files_show_format_size_folder_and_decode_failure() -> TestResult {
    use http_inspector_app::exchange::ByteSize;

    let mut app = test_app(egui::Context::default());
    let temp = tempfile::tempdir()?;
    let settings = Settings::at(temp.path());
    settings.save_media_downloads(&MediaSettings::default())?;
    let mut policy = settings.media_downloads();
    policy.directory = temp.path().to_owned();
    settings.save_media_downloads(&policy)?;
    app.dialogs = Dialogs::with_settings(settings);
    let size = Layout::WINDOW;
    for label in ["Downloads", "Download settings", "JPEG", "HTML", "Save"] {
        choose(&mut app, size, label)?;
    }
    capture_files(&mut app)?;
    choose(&mut app, size, "Finished 2")?;
    let text = app.language().downloads();
    let items = verify_layout(&mut app, size);
    let html = items
        .iter()
        .find(|item| item.text.starts_with("HTML · "))
        .ok_or("missing HTML")?;
    assert!(items.iter().any(|item| item.text.starts_with("JPEG · ")));
    assert!(
        items
            .iter()
            .any(|item| item.text == ByteSize::new(7).to_string())
    );
    // The general layout helper drops one-pixel strokes such as em dashes.
    let time = app.context.input(|i| i.time);
    let output = super::support::run_app_frame(&mut app, size, time + 0.05, Vec::new());
    let dash = app.language().shared().not_observed;
    let placeholders = output
        .shapes
        .iter()
        .filter(|shape| {
            matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text() == dash
            && t.visual_bounding_rect().intersect(shape.clip_rect).is_positive())
        })
        .count();
    assert!(placeholders >= 8, "{placeholders} placeholders");
    assert!(!items.iter().any(|item| item.text.contains("private")));
    choose(&mut app, size, &html.text)?;
    let items = verify_layout(&mut app, size);
    assert!(items.iter().any(|item| item.text == text.open_folder));
    assert!(!items.iter().any(|item| item.text == text.open_file));
    choose(&mut app, size, "Failed 1")?;
    let failed = verify_layout(&mut app, size);
    let invalid = failed
        .iter()
        .find(|item| item.text.starts_with("HTML · "))
        .ok_or("missing invalid response")?;
    choose(&mut app, size, &invalid.text)?;
    let items = verify_layout(&mut app, size);
    assert!(items.iter().any(|item| item.text == text.decode_failed));
    assert!(items.iter().any(|item| item.text == text.retry));
    Ok(())
}

fn select_downloads(app: &mut InspectorApp, size: [f32; 2]) -> TestResult {
    use egui::{Event, Modifiers, PointerButton};
    let items = render_settled(app, size);
    let center = |prefix: &str| {
        items
            .iter()
            .find(|i| i.text.starts_with(prefix))
            .map(|i| i.rect.center())
            .ok_or("missing file")
    };
    let start = center("JPEG · ")?;
    let end = center("HTML · ")?;
    let button = |pos, button, pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for event in [
        Event::PointerMoved(start),
        button(start, PointerButton::Primary, true),
        Event::PointerMoved(end),
        button(end, PointerButton::Primary, false),
        button(end, PointerButton::Secondary, true),
        button(end, PointerButton::Secondary, false),
    ] {
        let _ = super::support::render_frame(app, size, vec![event]);
    }
    Ok(())
}

#[test]
fn drag_and_right_click_distinguish_history_from_files() -> TestResult {
    let size = Layout::WINDOW;
    for delete in [false, true] {
        let mut app = test_app(egui::Context::default());
        let temp = tempfile::tempdir()?;
        app.dialogs.downloads.manager.configure(MediaSettings {
            directory: temp.path().to_owned(),
            mode: DownloadMode::Full,
            formats: [DownloadFormat::Jpeg, DownloadFormat::Html].into(),
            ..MediaSettings::default()
        });
        choose(&mut app, size, "Downloads")?;
        capture_files(&mut app)?;
        let paths: Vec<_> = app
            .dialogs
            .downloads
            .manager
            .jobs()
            .iter()
            .filter_map(|job| job.path().map(std::path::Path::to_owned))
            .collect();
        assert_eq!(paths.len(), 2);
        choose(&mut app, size, "Finished 2")?;
        select_downloads(&mut app, size)?;
        if delete {
            choose(&mut app, size, "Delete files")?;
            choose(&mut app, size, "Cancel")?;
            assert!(paths.iter().all(|p| p.is_file()));
            select_downloads(&mut app, size)?;
            choose(&mut app, size, "Delete files")?;
            choose(&mut app, size, "Delete files")?;
        } else {
            choose(&mut app, size, "Remove from list")?;
        }
        let timeout = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while app.dialogs.downloads.manager.jobs().len() > 1 {
            assert!(std::time::Instant::now() < timeout);
            app.update(&app.context.clone());
        }
        assert!(paths.iter().all(|p| p.exists() != delete));
        assert!(
            app.dialogs
                .downloads
                .manager
                .jobs()
                .iter()
                .all(|j| j.path().is_none())
        );
    }
    Ok(())
}
