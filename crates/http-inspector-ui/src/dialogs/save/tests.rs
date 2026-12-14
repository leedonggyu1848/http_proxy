use super::directory_picker::linux_available as available;
use super::{BackgroundTask, ResultNotice, SaveControls, SaveFailure};
use crate::i18n::Language;
use eframe::egui;
use std::io;

#[test]
fn folder_selection_replaces_the_typed_directory() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let mut save = SaveControls::new();
    save.set_directory("earlier".to_owned());
    let (sender, receiver) = std::sync::mpsc::channel();
    assert!(sender.send(Ok(Some(directory.path().to_owned()))).is_ok());
    save.picker = Some(BackgroundTask::track(receiver));
    save.poll();
    assert!(save.picker.is_none());
    assert_eq!(save.directory()?, directory.path());
    Ok(())
}

#[test]
fn cancelling_or_failing_keeps_the_typed_directory() {
    let mut save = SaveControls::new();
    save.set_directory("earlier".to_owned());
    save.finish_browse(Ok(None));
    assert_eq!(save.directory, "earlier");
    assert!(save.status.is_none());
    save.finish_browse(Err(io::Error::other("picker failed")));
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
    save.poll();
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
    save.start_browse(&context, &eframe::Frame::_new_kittest());
    drop(starter);
    save.poll();
    assert!(matches!(
        save.status.as_ref().map(ResultNotice::body),
        Some(Err(SaveFailure::PickerStopped))
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn browse_without_a_parent_reports_failure_instead_of_opening_a_modal_dialog() {
    let mut save = SaveControls::new();
    save.start_browse(&egui::Context::default(), &eframe::Frame::_new_kittest());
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
