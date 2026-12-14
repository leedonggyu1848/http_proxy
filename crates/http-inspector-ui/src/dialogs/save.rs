mod directory_picker;

#[cfg(test)]
mod tests;

use crate::i18n::{self, Language};
use crate::style::tokens::{Layout, Tone};
use crate::workbench::controls;
use crate::workbench::field::{self, Field};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui::{self, Color32};
use http_inspector_app::capture::Capture;
use http_inspector_app::exchange::Exchange;
use http_inspector_app::interop::har::HarOptions;
use http_inspector_app::storage;
use http_inspector_app::storage::{
    existing_directory, is_missing_directory, save_bytes_new, save_rgba_png, unique_file_path,
};

use super::background_task::{BackgroundTask, TaskPoll};
use super::result_notice::{self, ResultNotice};

enum SaveFailure {
    MissingDirectory,
    WorkerStopped,
    PickerStopped,
    Io(io::Error),
}

impl SaveFailure {
    fn from_io(error: io::Error) -> Self {
        if is_missing_directory(&error) {
            Self::MissingDirectory
        } else {
            Self::Io(error)
        }
    }

    fn localized(&self, lang: Language) -> String {
        let text = lang.save();
        match self {
            Self::PickerStopped => text.picker_stopped.to_owned(),
            Self::MissingDirectory => text.missing_directory.to_owned(),
            Self::WorkerStopped => text.worker_stopped.to_owned(),
            Self::Io(error) => error.to_string(),
        }
    }
}

/// Formats an I/O error returned by [`SaveControls::directory`] in the active UI language.
pub(crate) fn localize_directory_error(error: &io::Error, lang: Language) -> String {
    if is_missing_directory(error) {
        lang.save().missing_directory.to_owned()
    } else {
        error.to_string()
    }
}

type SaveCompletion = Result<PathBuf, SaveFailure>;

/// A `Save` menu item that opens a dialog owned by the app.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SaveMenuAction {
    Directory(String),
    Browse,
    SavePng,
    SaveLogs,
    ExportHar,
    SaveBodies,
}

pub(crate) struct SaveControls {
    directory: String,
    picker: Option<BackgroundTask<Option<PathBuf>>>,
    picker_available: bool,
    pending: Option<BackgroundTask<PathBuf>>,
    status: Option<ResultNotice<SaveCompletion>>,
}

impl SaveControls {
    pub(crate) fn new() -> Self {
        Self {
            directory: std::env::current_dir()
                .map_or_else(|_| String::new(), |path| path.display().to_string()),
            picker: None,
            picker_available: directory_picker::available(),
            pending: None,
            status: None,
        }
    }

    /// Shows the Save menu on the toolbar, with a spinner beside it while a
    /// save runs. Laid out right to left, so the menu comes first.
    pub(crate) fn menu(
        &self,
        ui: &mut egui::Ui,
        log_available: bool,
        lang: Language,
    ) -> Vec<SaveMenuAction> {
        let actions = ui
            .add_enabled_ui(self.pending.is_none(), |ui| {
                let label = crate::workbench::text::menu_label(lang.shared().save);
                controls::ghost_settings_menu(ui, label, Layout::TOOLBAR_BUTTON_HEIGHT, |ui| {
                    self.menu_items(ui, log_available, lang)
                })
                .inner
                .unwrap_or_default()
            })
            .inner;
        if self.pending.is_some() || self.picker.is_some() {
            ui.spinner();
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        actions
    }

    pub(crate) fn set_directory(&mut self, directory: String) {
        self.directory = directory;
    }

    pub(crate) fn directory_text(&self) -> &str {
        &self.directory
    }

    pub(crate) fn save_logs(&mut self, capture: &Capture) {
        self.status = None;
        match self
            .destination("log")
            .and_then(|path| capture.export_session_log(path))
        {
            Ok(Some(receiver)) => self.pending = Some(BackgroundTask::track(receiver)),
            Ok(None) => {}
            Err(error) => self.set_status(Err(SaveFailure::from_io(error))),
        }
    }

    /// Reports whether a save is still running.
    pub(crate) const fn is_busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Suggests a new file in the save directory, without checking it.
    pub(crate) fn suggested_path(&self, extension: &str) -> String {
        self.destination(extension)
            .map_or_else(|_| String::new(), |path| path.display().to_string())
    }

    /// Writes `records` as HAR to `path` on a worker thread.
    pub(crate) fn export_har(
        &mut self,
        context: &egui::Context,
        records: Vec<Exchange>,
        options: HarOptions,
        path: PathBuf,
    ) {
        self.status = None;
        self.pending = Some(BackgroundTask::start("export-har", context, move || {
            storage::export_har(records, &options, &path)
        }));
    }

    /// Writes `content` to a new, non-clobbering file inside the configured
    /// `Save directory` on a worker thread.
    pub(crate) fn save_text_file(
        &mut self,
        context: &egui::Context,
        prefix: &str,
        extension: &str,
        text: String,
    ) {
        self.status = None;
        let path = match self.destination_with_prefix(prefix, extension) {
            Ok(path) => path,
            Err(error) => {
                self.set_status(Err(SaveFailure::from_io(error)));
                return;
            }
        };
        self.pending = Some(BackgroundTask::start("save-url-map", context, move || {
            save_bytes_new(&path, text.as_bytes()).map(|()| path)
        }));
    }

    fn menu_items(
        &self,
        ui: &mut egui::Ui,
        log_available: bool,
        lang: Language,
    ) -> Vec<SaveMenuAction> {
        let text = lang.save();
        let mut actions = Vec::new();
        ui.label(text.save_directory);
        self.directory_row(ui, lang, &mut actions);
        if ui
            .button(text.save_window_png)
            .on_hover_text(text.tooltips.save_window_png)
            .clicked()
        {
            actions.push(SaveMenuAction::SavePng);
            ui.close();
        }
        if ui
            .add_enabled(log_available, egui::Button::new(text.save_all_logs))
            .on_hover_text(text.tooltips.save_all_logs)
            .clicked()
        {
            actions.push(SaveMenuAction::SaveLogs);
            ui.close();
        }
        if ui
            .button(text.export_har)
            .on_hover_text(text.tooltips.export_har)
            .clicked()
        {
            actions.push(SaveMenuAction::ExportHar);
            ui.close();
        }
        if ui
            .button(text.save_bodies)
            .on_hover_text(text.tooltips.save_bodies)
            .clicked()
        {
            actions.push(SaveMenuAction::SaveBodies);
            ui.close();
        }
        actions
    }

    fn set_status(&mut self, result: SaveCompletion) {
        let sticky = result.is_err();
        self.status = Some(ResultNotice::new(result, sticky));
    }

    /// Whether the last save result is still shown.
    pub(crate) const fn has_notice(&self) -> bool {
        self.status.is_some()
    }

    /// Hides a saved notice once it has run its course.
    pub(crate) fn expire_notice(&mut self) {
        result_notice::expire(&mut self.status);
    }

    pub(crate) fn dismiss_notice(&mut self) {
        self.status = None;
    }

    /// Shows the result of the last save in the toolbar notice area and
    /// reports dismissal.
    pub(crate) fn notice(&self, ui: &mut egui::Ui, lang: Language) -> bool {
        let Some(notice) = &self.status else {
            return false;
        };
        let (text, tone) = match notice.body() {
            Ok(path) => (i18n::dialogs::save::saved_path(lang, path), None),
            Err(error) => {
                let detail = error.localized(lang);
                (
                    i18n::dialogs::save::save_failed(lang, &detail),
                    Some(Tone::Danger),
                )
            }
        };
        notice.show(ui, text, tone, lang)
    }

    fn directory_row(&self, ui: &mut egui::Ui, lang: Language, actions: &mut Vec<SaveMenuAction>) {
        ui.horizontal(|ui| {
            let input_width = Layout::SAVE_DIRECTORY_WIDTH.fit(ui.ctx().content_rect().width());
            let mut directory = self.directory.clone();
            let field = Field::new(input_width)
                .hint(lang.save().existing_directory_hint)
                .error(self.directory_error(lang));
            if field::single_line(ui, &mut directory, field, |_| {}).changed() {
                actions.push(SaveMenuAction::Directory(directory));
            }
            if self.browse_button(ui, lang).clicked() {
                actions.push(SaveMenuAction::Browse);
            }
        });
    }

    fn browse_button(&self, ui: &mut egui::Ui, lang: Language) -> egui::Response {
        let tooltips = &lang.save().tooltips;
        ui.add_enabled(
            self.picker_available && self.picker.is_none(),
            controls::ghost(lang.save().browse, Layout::TOOLBAR_BUTTON_HEIGHT),
        )
        .on_hover_text(tooltips.browse)
        .on_disabled_hover_text(if self.picker_available {
            tooltips.browse
        } else {
            tooltips.browse_unavailable
        })
    }

    pub(crate) fn directory_error(&self, lang: Language) -> Option<&'static str> {
        self.directory()
            .err()
            .map(|_| lang.save().directory_invalid_short)
    }

    pub(crate) fn poll(&mut self) {
        self.poll_browse();
        let Some(task) = &self.pending else {
            return;
        };
        let result = match task.poll() {
            TaskPoll::Ready(Ok(path)) => Ok(path),
            TaskPoll::Ready(Err(error)) => Err(SaveFailure::from_io(error)),
            TaskPoll::Pending => return,
            TaskPoll::Disconnected => Err(SaveFailure::WorkerStopped),
        };
        self.pending = None;
        self.set_status(result);
    }

    /// Returns the chosen save directory when it exists.
    pub(crate) fn directory(&self) -> io::Result<PathBuf> {
        existing_directory(Path::new(&self.directory))
    }

    fn destination(&self, extension: &str) -> io::Result<PathBuf> {
        self.destination_with_prefix("http-inspector", extension)
    }

    fn destination_with_prefix(&self, prefix: &str, extension: &str) -> io::Result<PathBuf> {
        unique_file_path(Path::new(&self.directory), prefix, extension)
    }

    pub(crate) fn start_screenshot(&mut self, context: &egui::Context) {
        self.status = None;
        let path = match self.destination("png") {
            Ok(path) => path,
            Err(error) => {
                self.set_status(Err(SaveFailure::from_io(error)));
                return;
            }
        };
        let (task, starter) = BackgroundTask::deferred();
        self.pending = Some(task);
        let context = context.clone();
        context.clone().request_screenshot(move |image| {
            starter.start("save-window-png", &context, move || {
                let width = u32::try_from(image.size[0]).map_err(io::Error::other)?;
                let height = u32::try_from(image.size[1]).map_err(io::Error::other)?;
                let rgba: Vec<u8> = image.pixels.iter().flat_map(Color32::to_array).collect();
                save_rgba_png(&path, width, height, &rgba).map(|()| path)
            });
        });
    }
}
