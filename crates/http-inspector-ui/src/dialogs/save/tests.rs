use super::directory_picker::linux_available as available;
use super::{
    BackgroundTask, BrowseSource, ResultNotice, SaveControls, SaveFailure, SaveMenuAction,
};
use crate::i18n::Language;
use eframe::egui;
use http_inspector_app::settings::Settings;
use std::io;

#[test]
fn folder_selection_replaces_the_typed_directory() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let mut save = SaveControls::new();
    save.set_directory("earlier".to_owned());
    let (sender, receiver) = std::sync::mpsc::channel();
    assert!(sender.send(Ok(Some(directory.path().to_owned()))).is_ok());
    save.picker = Some(BackgroundTask::track(receiver));
    let _ = save.poll();
    assert!(save.picker.is_none());
    assert_eq!(save.directory()?, directory.path());
    Ok(())
}

#[test]
fn har_folder_selection_changes_only_the_har_result() -> Result<(), Box<dyn std::error::Error>> {
    let settings_dir = tempfile::tempdir()?;
    let toolbar_dir = tempfile::tempdir()?;
    let har_dir = tempfile::tempdir()?;
    let settings = Settings::at(settings_dir.path());
    settings.save_save_directory(toolbar_dir.path())?;
    let mut save = SaveControls::with_settings(settings);
    let (sender, receiver) = std::sync::mpsc::channel();
    assert!(sender.send(Ok(Some(har_dir.path().to_owned()))).is_ok());
    save.picker = Some(BackgroundTask::track(receiver));
    save.picker_source = BrowseSource::HarPath;

    let result = save.poll();
    assert!(matches!(
        result,
        Some(result)
            if result.source == BrowseSource::HarPath
                && result.directory.as_deref() == Some(har_dir.path())
    ));
    assert_eq!(save.directory()?, toolbar_dir.path());
    assert_eq!(
        Settings::at(settings_dir.path()).save_directory(),
        Some(toolbar_dir.path().to_owned())
    );
    Ok(())
}

#[test]
fn hls_shared_folder_selection_updates_the_toolbar_directory() -> io::Result<()> {
    let settings_dir = tempfile::tempdir()?;
    let hls_dir = tempfile::tempdir()?;
    let mut save = SaveControls::with_settings(Settings::at(settings_dir.path()));
    let (sender, receiver) = std::sync::mpsc::channel();
    assert!(sender.send(Ok(Some(hls_dir.path().to_owned()))).is_ok());
    save.picker = Some(BackgroundTask::track(receiver));
    save.picker_source = BrowseSource::SaveDirectory;

    let result = save.poll();
    assert!(matches!(
        result,
        Some(result) if result.source == BrowseSource::SaveDirectory
    ));
    assert_eq!(save.directory()?, hls_dir.path());
    assert_eq!(
        Settings::at(settings_dir.path()).save_directory(),
        Some(hls_dir.path().to_owned())
    );
    Ok(())
}

#[test]
fn har_picker_failure_keeps_the_toolbar_directory() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let mut save = SaveControls::new();
    save.set_directory(directory.path().display().to_string());
    let result = save.finish_browse(
        BrowseSource::HarPath,
        Err(io::Error::other("picker failed")),
    );
    assert!(result.is_none());
    assert_eq!(save.directory()?, directory.path());
    Ok(())
}

#[test]
fn cancelling_or_failing_keeps_the_typed_directory() {
    let mut save = SaveControls::new();
    save.set_directory("earlier".to_owned());
    let _ = save.finish_browse(BrowseSource::SaveDirectory, Ok(None));
    assert_eq!(save.directory, "earlier");
    assert!(save.status.is_none());
    let _ = save.finish_browse(
        BrowseSource::SaveDirectory,
        Err(io::Error::other("picker failed")),
    );
    assert_eq!(save.directory, "earlier");
    assert!(matches!(
        save.status.as_ref().map(ResultNotice::body),
        Some(Err(SaveFailure::Io(_)))
    ));
}

#[test]
fn polling_reports_a_stopped_picker_even_without_a_save_task() {
    let mut save = SaveControls::new();
    let (task, starter) = BackgroundTask::deferred();
    save.picker = Some(task);
    drop(starter);
    let _ = save.poll();
    assert!(save.picker.is_none());
    assert!(matches!(
        save.status.as_ref().map(ResultNotice::body),
        Some(Err(SaveFailure::PickerStopped))
    ));
}

#[test]
fn directory_error_accepts_only_existing_folders() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let file = tempfile::NamedTempFile::new_in(directory.path())?;
    let mut save = SaveControls::new();
    for lang in [Language::English, Language::Korean] {
        for path in [
            String::new(),
            directory.path().join("missing").display().to_string(),
            file.path().display().to_string(),
        ] {
            save.set_directory(path);
            assert_eq!(
                save.directory_error(lang),
                Some(lang.save().directory_invalid_short)
            );
        }
        save.set_directory(directory.path().display().to_string());
        assert_eq!(save.directory_error(lang), None);
    }
    Ok(())
}

#[test]
fn linux_picker_needs_a_session_bus_or_zenity() {
    use std::ffi::OsStr;
    use std::path::Path;
    assert!(!available(None, None, None, |_| false, |_| false));
    assert!(!available(
        Some(OsStr::new("")),
        Some(OsStr::new("")),
        None,
        |_| true,
        |_| false
    ));
    assert!(available(
        Some(OsStr::new("unix:path=/run/user/1000/bus")),
        None,
        None,
        |_| false,
        |_| false
    ));
    assert!(available(
        None,
        Some(OsStr::new("/run/user/1000")),
        None,
        |path| path == Path::new("/run/user/1000/bus"),
        |_| false
    ));
    assert!(available(
        None,
        None,
        Some(OsStr::new("/empty:/usr/bin")),
        |_| false,
        |path| path == Path::new("/usr/bin/zenity")
    ));
    assert!(!available(
        None,
        Some(OsStr::new("/missing")),
        Some(OsStr::new("/empty")),
        |_| false,
        |_| false
    ));
}

fn has_text(shape: &egui::Shape, needle: &str) -> bool {
    match shape {
        egui::Shape::Text(text) => text.galley.text().contains(needle),
        egui::Shape::Vec(shapes) => shapes.iter().any(|shape| has_text(shape, needle)),
        _ => false,
    }
}

fn count_text(shape: &egui::Shape, needle: &str) -> usize {
    match shape {
        egui::Shape::Text(text) => usize::from(text.galley.text().contains(needle)),
        egui::Shape::Vec(shapes) => shapes.iter().map(|shape| count_text(shape, needle)).sum(),
        _ => 0,
    }
}

#[test]
fn directory_row_renders_localized_browse_and_invalid_reason() {
    for lang in [Language::English, Language::Korean] {
        let mut save = SaveControls::new();
        save.set_directory(String::new());
        let context = egui::Context::default();
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            let _ = save.menu_items(ui, false, lang);
        });
        output.textures_delta.clear();
        for label in [lang.save().browse, lang.save().directory_invalid_short] {
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| has_text(&shape.shape, label)),
                "missing label: {label}"
            );
        }
    }
}

#[test]
fn immediate_save_tooltips_show_the_current_folder_in_both_languages() {
    let mut save = SaveControls::new();
    save.set_directory("/tmp/http-inspector-save-target".to_owned());
    for lang in [Language::English, Language::Korean] {
        for description in [
            lang.save().tooltips.save_window_png,
            lang.save().tooltips.save_all_logs,
        ] {
            let tooltip = save.target_tooltip(description, lang);
            assert!(tooltip.contains(save.directory_text()));
            assert!(tooltip.contains(lang.save().current_directory));
            assert_eq!(tooltip.matches('.').count(), 0);
        }
    }
}

#[test]
fn map_save_to_missing_folder_reports_localized_error_without_creating_a_file()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let missing = root.path().join("missing");
    let mut save = SaveControls::new();
    save.set_directory(missing.display().to_string());
    save.save_text_file(&egui::Context::default(), "map", "txt", "map".to_owned());
    assert!(!save.is_busy());
    assert!(!missing.exists());
    for lang in [Language::English, Language::Korean] {
        let failure = save
            .status
            .as_ref()
            .map(ResultNotice::body)
            .and_then(|result| result.as_ref().err())
            .ok_or("expected missing directory failure")?;
        assert_eq!(failure.localized(lang), lang.save().missing_directory);
    }
    Ok(())
}

#[test]
fn browse_is_disabled_while_pending_or_unavailable() {
    let context = egui::Context::default();
    let mut save = SaveControls::new();
    for available in [false, true] {
        save.picker_available = available;
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(
                save.browse_button(ui, Language::English).enabled(),
                available
            );
        });
        output.textures_delta.clear();
    }
    let (task, starter) = BackgroundTask::deferred();
    save.picker = Some(task);
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        assert!(!save.browse_button(ui, Language::English).enabled());
    });
    output.textures_delta.clear();
    assert!(!save.start_browse(
        &context,
        &eframe::Frame::_new_kittest(),
        BrowseSource::HarPath,
    ));
    drop(starter);
    let _ = save.poll();
    assert!(matches!(
        save.status.as_ref().map(ResultNotice::body),
        Some(Err(SaveFailure::PickerStopped))
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn browse_without_a_parent_reports_failure_instead_of_opening_a_modal_dialog() {
    let mut save = SaveControls::new();
    assert!(!save.start_browse(
        &egui::Context::default(),
        &eframe::Frame::_new_kittest(),
        BrowseSource::HarPath,
    ));
    assert!(save.picker.is_none());
    assert!(matches!(
        save.status.as_ref().map(ResultNotice::body),
        Some(Err(SaveFailure::PickerStopped))
    ));
}

#[test]
fn a_finished_save_becomes_a_notice_and_a_new_save_clears_it() {
    let mut save = SaveControls::new();
    save.set_status(Ok(std::path::PathBuf::from("saved.png")));
    assert!(save.has_notice());
    save.expire_notice();
    assert!(save.has_notice());
    save.dismiss_notice();
    assert!(!save.has_notice());
    save.set_status(Ok(std::path::PathBuf::from("saved.png")));
    save.set_directory("/nonexistent-http-inspector-dir".to_owned());
    save.save_logs(&http_inspector_app::capture::Capture::detached());
    assert!(matches!(
        save.status.as_ref().map(ResultNotice::body),
        Some(Err(_))
    ));
}

#[test]
fn restores_existing_saved_directory_from_settings() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let settings_dir = root.path().join("settings");
    let target = tempfile::tempdir()?;
    let settings = Settings::at(&settings_dir);
    settings.save_save_directory(target.path())?;

    let save = SaveControls::with_settings(Settings::at(&settings_dir));
    assert_eq!(save.directory()?, target.path());
    assert!(!save.has_notice());
    Ok(())
}

#[test]
fn falls_back_silently_to_current_dir_when_saved_directory_is_missing()
-> Result<(), Box<dyn std::error::Error>> {
    let current = std::env::current_dir()?;
    let root = tempfile::tempdir()?;
    let file = tempfile::NamedTempFile::new_in(root.path())?;

    for invalid in [root.path().join("removed"), file.path().to_path_buf()] {
        let settings_dir = tempfile::tempdir()?;
        let settings = Settings::at(settings_dir.path());
        settings.save_save_directory(&invalid)?;

        let save = SaveControls::with_settings(Settings::at(settings_dir.path()));
        assert_eq!(save.directory()?, current);
        assert!(!save.has_notice());
    }
    Ok(())
}

#[test]
fn persists_on_change_and_browse_but_skips_edit_cancel_noop_and_invalid()
-> Result<(), Box<dyn std::error::Error>> {
    let settings_dir = tempfile::tempdir()?;
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let missing = first.path().join("missing");

    let mut save = SaveControls::with_settings(Settings::at(settings_dir.path()));
    let initial = save.directory_text().to_owned();

    // Committing the unchanged initial directory does not write a settings file.
    save.set_directory(initial);
    assert_eq!(Settings::at(settings_dir.path()).save_directory(), None);

    // Live editing updates memory without writing to settings.
    save.edit_directory(first.path().display().to_string());
    assert_eq!(save.directory()?, first.path());
    assert_eq!(Settings::at(settings_dir.path()).save_directory(), None);

    // Committing a changed existing directory persists it.
    save.set_directory(first.path().display().to_string());
    assert_eq!(
        Settings::at(settings_dir.path()).save_directory(),
        Some(first.path().to_path_buf())
    );
    assert!(!save.has_notice());

    // Cancelling Browse writes nothing and keeps the current directory.
    let _ = save.finish_browse(BrowseSource::SaveDirectory, Ok(None));
    assert_eq!(save.directory()?, first.path());
    assert_eq!(
        Settings::at(settings_dir.path()).save_directory(),
        Some(first.path().to_path_buf())
    );
    assert!(!save.has_notice());

    // Accepting a Browse selection persists the new directory.
    let _ = save.finish_browse(
        BrowseSource::SaveDirectory,
        Ok(Some(second.path().to_path_buf())),
    );
    assert_eq!(save.directory()?, second.path());
    assert_eq!(
        Settings::at(settings_dir.path()).save_directory(),
        Some(second.path().to_path_buf())
    );
    assert!(!save.has_notice());

    // Committing a missing directory does not overwrite the saved valid one.
    save.set_directory(missing.display().to_string());
    assert_eq!(
        Settings::at(settings_dir.path()).save_directory(),
        Some(second.path().to_path_buf())
    );
    assert!(!save.has_notice());
    Ok(())
}

#[test]
fn reports_persist_failure_without_blocking_saves() -> Result<(), Box<dyn std::error::Error>> {
    let blocker = tempfile::NamedTempFile::new()?;
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let writable_settings = tempfile::tempdir()?;

    let mut save = SaveControls::with_settings(Settings::at(blocker.path()));
    save.set_directory(first.path().display().to_string());
    assert_eq!(save.directory()?, first.path());
    assert!(matches!(
        save.status.as_ref().map(ResultNotice::body),
        Some(Err(SaveFailure::PersistDirectory(_)))
    ));
    assert!(save.destination("png")?.starts_with(first.path()));

    // A later successful write clears the persistence error notice.
    save.settings = Settings::at(writable_settings.path());
    save.set_directory(second.path().display().to_string());
    assert!(!save.has_notice());
    assert_eq!(
        Settings::at(writable_settings.path()).save_directory(),
        Some(second.path().to_path_buf())
    );
    Ok(())
}

fn run_directory_row(
    context: &egui::Context,
    save: &SaveControls,
    time: &mut f64,
    events: Vec<egui::Event>,
) -> (Vec<SaveMenuAction>, egui::Rect) {
    *time += 0.05;
    let input = egui::RawInput {
        time: Some(*time),
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(480.0, 240.0),
        )),
        events,
        ..Default::default()
    };
    let mut actions = Vec::new();
    let mut rect = egui::Rect::NOTHING;
    let mut output = context.run_ui(input, |ui| {
        rect = ui
            .scope(|ui| {
                actions.extend(save.directory_field(ui, Language::English, "save-directory"));
            })
            .response
            .rect;
    });
    output.textures_delta.clear();
    (actions, rect)
}

fn click_directory_row(
    context: &egui::Context,
    save: &SaveControls,
    time: &mut f64,
    pos: egui::Pos2,
) -> Vec<SaveMenuAction> {
    let mut actions = Vec::new();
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
        Vec::new(),
    ] {
        let (frame_actions, _) = run_directory_row(context, save, time, events);
        actions.extend(frame_actions);
    }
    actions
}

#[test]
fn directory_row_defers_commit_until_enter_or_focus_loss() -> Result<(), Box<dyn std::error::Error>>
{
    let target = tempfile::tempdir()?;
    let mut save = SaveControls::new();
    save.edit_directory(String::new());
    let context = egui::Context::default();
    let mut time = 0.1;

    let (_, row_rect) = run_directory_row(&context, &save, &mut time, Vec::new());
    let input_pos = egui::pos2(row_rect.left() + 20.0, row_rect.center().y);
    let _ = click_directory_row(&context, &save, &mut time, input_pos);

    // Typing emits EditDirectory, not Directory.
    let typed = target.path().display().to_string();
    let (actions, _) = run_directory_row(
        &context,
        &save,
        &mut time,
        vec![egui::Event::Text(typed.clone())],
    );
    assert_eq!(actions, vec![SaveMenuAction::EditDirectory(typed.clone())]);
    save.edit_directory(typed.clone());

    // Pressing Enter commits via SaveMenuAction::Directory.
    let (actions, _) = run_directory_row(
        &context,
        &save,
        &mut time,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(actions, vec![SaveMenuAction::Directory(typed)]);

    // Refocus and click outside to confirm focus-loss commit.
    let _ = click_directory_row(&context, &save, &mut time, input_pos);
    assert!(context.memory(|mem| mem.focused().is_some()));
    let actions = click_directory_row(&context, &save, &mut time, egui::pos2(400.0, 200.0));
    assert!(context.memory(|mem| mem.focused().is_none()));
    let expected = SaveMenuAction::Directory(save.directory_text().to_owned());
    assert_eq!(actions.first(), Some(&expected));
    assert!(actions.iter().all(|action| *action == expected));
    Ok(())
}

#[test]
fn directory_summary_elides_long_paths_and_reports_invalid_folder() {
    let long_missing = "/workspace/very/long/nested/directory/structure/for/body/captures/output";
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1_280.0, 820.0));
    let max_width = crate::style::tokens::Layout::SAVE_DIRECTORY_WIDTH.fit(viewport.width());
    for lang in [Language::English, Language::Korean] {
        let mut save = SaveControls::new();
        save.edit_directory(long_missing.to_owned());
        let context = egui::Context::default();
        let mut summary_width = 0.0;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ui| {
                summary_width = ui
                    .scope(|ui| save.directory_summary(ui, lang))
                    .response
                    .rect
                    .width();
            },
        );
        output.textures_delta.clear();
        assert!(
            summary_width <= max_width + 1.0,
            "summary width {summary_width} exceeded {max_width}"
        );
        for needle in [
            lang.save().current_directory,
            lang.save().directory_invalid_short,
            "…",
            "output",
        ] {
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| has_text(&shape.shape, needle)),
                "missing {needle:?} for {lang:?}"
            );
        }
        assert_eq!(
            output
                .shapes
                .iter()
                .map(|shape| count_text(&shape.shape, lang.save().directory_invalid_short))
                .sum::<usize>(),
            1,
            "invalid folder label should appear once for {lang:?}"
        );
    }
}

#[test]
fn change_folder_item_respects_picker_availability_and_pending() {
    let context = egui::Context::default();
    let mut save = SaveControls::new();
    for available in [false, true] {
        save.picker_available = available;
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(
                save.change_folder_item(ui, Language::English).enabled(),
                available
            );
        });
        output.textures_delta.clear();
    }
    let (task, _starter) = BackgroundTask::deferred();
    save.picker = Some(task);
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        assert!(!save.change_folder_item(ui, Language::English).enabled());
    });
    output.textures_delta.clear();
}
