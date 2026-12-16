//! Saving captured bodies to files from the session body store.

use crate::i18n::{self, Language, domain};
use crate::style::tokens::Layout;
use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;
use http_inspector_app::exchange::{BodySide, Exchange, RecordId};
use http_inspector_app::settings::{MAX_LIMIT_MIB, SaveError, Settings};
use http_inspector_app::storage::{
    DEFAULT_LIMIT_MIB, SaveBody, SaveFormat, SavedBody, Storage, StoreInitError, StoredBody,
};

use crate::AppAction;
use crate::style::theme::Palette;
use crate::style::tokens::Tone;
use crate::workbench::controls;
use crate::workbench::status::StatusItem;
use crate::workbench::text;

use super::background_task::{BackgroundTask, TaskPoll};
use super::result_notice::{self, ResultNotice};
use super::save::{SaveControls, SaveMenuAction};

pub(super) const fn privacy_notice(lang: Language) -> &'static str {
    lang.body_saving().privacy_notice
}

/// A save waiting for the user to confirm a warning.
struct Confirmation {
    record: Exchange,
    side: BodySide,
    format: SaveFormat,
    stored: StoredBody,
    show_privacy: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum InitError {
    NoCacheDirectory,
    Open(String),
}

impl InitError {
    fn localized(&self, lang: Language) -> String {
        match self {
            Self::NoCacheDirectory => lang.body_saving().tooltips.init_no_cache_dir.to_owned(),
            Self::Open(detail) => i18n::dialogs::body_saving::init_open_failed(lang, detail),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
enum BodySaveFailure {
    Directory(String, bool),
    Init(InitError),
    NotStored,
    NoResponse,
    WorkerStopped,
    Other(String),
}

impl BodySaveFailure {
    fn from_dir_error(error: &io::Error) -> Self {
        Self::Directory(
            error.to_string(),
            http_inspector_app::storage::is_missing_directory(error),
        )
    }

    fn localized(&self, lang: Language) -> String {
        let text = lang.body_saving();
        match self {
            Self::Directory(_, true) => lang.save().missing_directory.to_owned(),
            Self::Directory(detail, false) | Self::Other(detail) => detail.clone(),
            Self::Init(err) => err.localized(lang),
            Self::NotStored => text.not_stored.to_owned(),
            Self::NoResponse => text.no_response.to_owned(),
            Self::WorkerStopped => text.worker_stopped.to_owned(),
        }
    }
}

/// Reason saving the body store limit setting failed.
#[derive(Clone, Debug, Eq, PartialEq)]
enum LimitSaveError {
    DirectoryUnavailable,
    Io(String),
}

impl LimitSaveError {
    fn localized(&self, lang: Language) -> String {
        let text = lang.body_saving();
        match self {
            Self::DirectoryUnavailable => text.limit_dir_unavailable.to_owned(),
            Self::Io(detail) => detail.clone(),
        }
    }
}

impl From<SaveError> for LimitSaveError {
    fn from(error: SaveError) -> Self {
        match error {
            SaveError::DirectoryUnavailable => Self::DirectoryUnavailable,
            SaveError::Write(error) => Self::Io(error.to_string()),
        }
    }
}

/// Outcome of the most recent single-body save attempt.
#[derive(Debug, Eq, PartialEq)]
enum SaveStatus {
    Saved(SavedBody),
    Failed(BodySaveFailure),
}

/// Body store settings and the state of body saves.
pub(crate) struct BodySaving {
    storage: Storage,
    init_error: Option<InitError>,
    limit_mib: u64,
    settings: Settings,
    settings_error: Option<LimitSaveError>,
    pending: Option<BackgroundTask<SavedBody>>,
    status: Option<ResultNotice<SaveStatus>>,
    confirmation: Option<Confirmation>,
    privacy_acknowledged: bool,
    /// The `Save bodies…` dialog and a running bulk save.
    pub(super) bulk: crate::dialogs::bulk_save::BulkControls,
    /// The `Merge ranges…` dialog.
    pub(super) merge: crate::dialogs::range_merge::MergeControls,
}

impl BodySaving {
    /// Opens this session's body store with the saved limit.
    pub(crate) fn open() -> Self {
        let settings = Settings::from_environment();
        let limit_mib = settings.body_store_limit_mib().unwrap_or(DEFAULT_LIMIT_MIB);
        let storage = Storage::open(limit_mib);
        let init_error = storage.init_error().map(|error| match error {
            StoreInitError::NoCacheDirectory => InitError::NoCacheDirectory,
            StoreInitError::Open(detail) => InitError::Open(detail.clone()),
        });
        Self {
            storage,
            init_error,
            limit_mib,
            settings,
            settings_error: None,
            pending: None,
            status: None,
            confirmation: None,
            privacy_acknowledged: false,
            bulk: crate::dialogs::bulk_save::BulkControls::default(),
            merge: crate::dialogs::range_merge::MergeControls::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn without_store() -> Self {
        Self::with_storage(Storage::unavailable())
    }

    #[cfg(test)]
    pub(crate) fn with_storage(storage: Storage) -> Self {
        Self {
            storage,
            init_error: None,
            limit_mib: DEFAULT_LIMIT_MIB,
            settings: Settings::unavailable(),
            settings_error: None,
            pending: None,
            status: None,
            confirmation: None,
            privacy_acknowledged: false,
            bulk: crate::dialogs::bulk_save::BulkControls::default(),
            merge: crate::dialogs::range_merge::MergeControls::default(),
        }
    }

    /// Reports whether a body save is running or waiting for confirmation;
    /// another save cannot start until it finishes.
    pub(crate) const fn is_busy(&self) -> bool {
        self.pending.is_some() || self.confirmation.is_some() || self.merge.is_open()
    }

    pub(crate) const fn dialog_is_open(&self) -> bool {
        self.confirmation.is_some() || self.bulk.is_open() || self.merge.is_open()
    }

    /// Cancels any pending body-save confirmation or range-merge dialog whose
    /// source record was explicitly deleted, preserving unrelated dialogs.
    pub(crate) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        if self
            .confirmation
            .as_ref()
            .is_some_and(|confirm| removed.contains(&confirm.record.id()))
        {
            self.confirmation = None;
        }
        self.merge.records_removed(removed);
    }

    /// Opens the `Save bodies…` dialog.
    pub(crate) fn open_bulk(&mut self) {
        self.bulk.open();
    }

    pub(crate) const fn storage(&self) -> &Storage {
        &self.storage
    }

    /// The `Save` menu in the header of one body section of the Body tab.
    pub(crate) fn menu(
        &self,
        ui: &mut egui::Ui,
        record: &Exchange,
        side: BodySide,
        save: &SaveControls,
        lang: Language,
    ) -> Option<AppAction> {
        let stored = self.storage.body(record.id(), side);
        let enabled = stored.is_some() && !self.is_busy();
        let shown = ui
            .add_enabled_ui(enabled, |ui| {
                controls::ghost_menu(
                    ui,
                    text::menu_label(lang.shared().save),
                    Layout::PANE_BUTTON_HEIGHT,
                    |ui| {
                        controls::ghost_style(ui);
                        if let Some(stored) = stored {
                            ui.weak(stored_text(&stored, lang));
                        }
                        ui.separator();
                        save.directory_summary(ui, lang);
                        if save.change_folder_item(ui, lang).clicked() {
                            ui.close();
                            return Some(AppAction::SaveMenu(SaveMenuAction::Browse));
                        }
                        ui.separator();
                        for format in [SaveFormat::Decoded, SaveFormat::AsReceived] {
                            let (label, hover) = format_text(format, lang);
                            if ui
                                .add(controls::menu_item(label))
                                .on_hover_text(hover)
                                .clicked()
                            {
                                ui.close();
                                return Some(AppAction::SaveBody(record.clone(), side, format));
                            }
                        }
                        if side == BodySide::Response
                            && super::range_merge::menu_items(ui, record, lang)
                        {
                            ui.close();
                            return Some(AppAction::PlanRanges(record.clone()));
                        }
                        None
                    },
                )
            })
            .inner;
        let _ = shown
            .response
            .on_disabled_hover_text(self.unavailable_text(lang));
        shown.inner.flatten()
    }

    fn unavailable_text(&self, lang: Language) -> String {
        let tips = &lang.body_saving().tooltips;
        if self.is_busy() {
            tips.busy_saving.to_owned()
        } else if let Some(error) = self.init_error.as_ref() {
            error.localized(lang)
        } else {
            tips.not_stored_hint.to_owned()
        }
    }

    /// Starts saving one body, asking first when it is incomplete or on the
    /// first save of the session.
    pub(crate) fn request(
        &mut self,
        record: &Exchange,
        side: BodySide,
        format: SaveFormat,
        directory: io::Result<PathBuf>,
    ) {
        // Starting another save would replace the pending receiver and lose
        // the running save's result, so callers disable their controls.
        if self.is_busy() {
            return;
        }
        self.status = None;
        let result = directory
            .map_err(|error| BodySaveFailure::from_dir_error(&error))
            .and_then(|directory| {
                if !self.storage.is_available() {
                    return Err(self
                        .init_error
                        .clone()
                        .map_or(BodySaveFailure::NotStored, BodySaveFailure::Init));
                }
                let stored = self
                    .storage
                    .body(record.id(), side)
                    .ok_or(BodySaveFailure::NotStored)?;
                let request = SaveBody::new(record, side, format, directory)
                    .ok_or(BodySaveFailure::NoResponse)?;
                Ok((request, stored))
            });
        match result {
            Ok((request, stored)) => {
                let is_incomplete = stored.incomplete_reason().is_some();
                if is_incomplete || !self.privacy_acknowledged {
                    self.confirmation = Some(Confirmation {
                        record: record.clone(),
                        side,
                        format,
                        stored,
                        show_privacy: !self.privacy_acknowledged,
                    });
                } else {
                    self.start(request);
                }
            }
            Err(error) => self.status = Some(ResultNotice::new(SaveStatus::Failed(error), true)),
        }
    }

    /// Shows the result of a save started elsewhere, such as a range merge.
    pub(super) fn track(&mut self, task: BackgroundTask<SavedBody>) {
        self.status = None;
        self.pending = Some(task);
    }

    fn start(&mut self, request: SaveBody) {
        if !self.storage.is_available() {
            return;
        }
        match self.storage.save_body(request) {
            Ok(receiver) => self.pending = Some(BackgroundTask::track(receiver)),
            Err(error) => {
                self.status = Some(ResultNotice::new(
                    SaveStatus::Failed(BodySaveFailure::Other(error.to_string())),
                    true,
                ));
            }
        }
    }

    /// Shows the pending confirmation without starting or cancelling a save.
    ///
    /// Returns directory edits before the confirm/cancel action so a focus-loss
    /// commit on clicking Save is applied before the save runs.
    pub(crate) fn show_confirmation(
        &self,
        ctx: &egui::Context,
        save: &SaveControls,
        lang: Language,
    ) -> Vec<AppAction> {
        let Some(confirmation) = self.confirmation.as_ref() else {
            return Vec::new();
        };
        let shared = lang.shared();
        let mut actions = Vec::new();
        let mut choice = None;
        let max_width = Layout::BODY_CONFIRM_WIDTH.fit(ctx.content_rect().width());
        let modal = egui::Modal::new(egui::Id::unique("confirm-body-save")).show(ctx, |ui| {
            ui.set_max_width(max_width);
            ui.heading(lang.body_saving().confirm_heading);
            if let Some(reason) = domain::stored_body_incomplete_reason(lang, &confirmation.stored)
            {
                let warning = i18n::dialogs::body_saving::incomplete_confirmation(lang, &reason);
                ui.colored_label(Palette::of(ui).warning, warning);
            }
            if confirmation.show_privacy {
                ui.label(privacy_notice(lang));
            }
            ui.label(lang.save().save_directory);
            actions.extend(
                save.directory_field(ui, lang, "confirm-body-save-directory")
                    .into_iter()
                    .map(AppAction::SaveMenu),
            );
            let can_save = save.directory().is_ok();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(can_save, egui::Button::new(shared.save))
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui.button(shared.cancel).clicked() {
                    choice = Some(false);
                }
            });
        });
        if modal.should_close() {
            actions.push(AppAction::ConfirmBodySave(false));
        } else if let Some(confirmed) = choice {
            actions.push(AppAction::ConfirmBodySave(confirmed));
        }
        actions
    }

    pub(crate) fn apply_confirmation(&mut self, confirmed: bool, directory: io::Result<PathBuf>) {
        if let Some(confirmation) = self.confirmation.take()
            && confirmed
        {
            match directory
                .map_err(|error| BodySaveFailure::from_dir_error(&error))
                .and_then(|directory| {
                    SaveBody::new(
                        &confirmation.record,
                        confirmation.side,
                        confirmation.format,
                        directory,
                    )
                    .ok_or(BodySaveFailure::NoResponse)
                }) {
                Ok(request) => {
                    self.privacy_acknowledged |= confirmation.show_privacy;
                    self.start(request);
                }
                Err(error) => {
                    self.status = Some(ResultNotice::new(SaveStatus::Failed(error), true));
                }
            }
        }
    }

    pub(crate) fn poll(&mut self, context: &egui::Context) {
        self.bulk.poll(context);
        if self.pending.is_some() {
            context.request_repaint_after(Duration::from_millis(100));
        }
        let Some(task) = self.pending.as_ref() else {
            return;
        };
        let status = match task.poll() {
            TaskPoll::Ready(Ok(saved)) => SaveStatus::Saved(saved),
            TaskPoll::Ready(Err(error)) => {
                SaveStatus::Failed(BodySaveFailure::Other(error.to_string()))
            }
            TaskPoll::Pending => return,
            TaskPoll::Disconnected => SaveStatus::Failed(BodySaveFailure::WorkerStopped),
        };
        self.pending = None;
        let sticky = match &status {
            SaveStatus::Saved(saved) => !saved.complete(),
            SaveStatus::Failed(_) => true,
        };
        self.status = Some(ResultNotice::new(status, sticky));
    }

    /// The body store limit inside the Settings menu.
    pub(crate) fn settings_menu(&self, ui: &mut egui::Ui, lang: Language) -> Option<u64> {
        let text = lang.body_saving();
        let max_width = Layout::BODY_SETTINGS_WIDTH.fit(ui.ctx().content_rect().width());
        ui.set_max_width(max_width);
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.label(text.body_store_limit);
            let mut limit = self.limit_mib;
            let changed = ui
                .add(
                    egui::DragValue::new(&mut limit)
                        .range(1..=MAX_LIMIT_MIB)
                        .suffix(" MiB"),
                )
                .on_hover_text(text.tooltips.limit_hint)
                .changed();
            if let Some(store) = self.storage.status() {
                ui.weak(i18n::dialogs::body_saving::store_usage_summary(
                    lang,
                    store.used_bytes,
                    &store.directory,
                ));
            }
            changed.then_some(limit)
        })
        .inner
    }

    pub(crate) fn set_limit(&mut self, limit_mib: u64) {
        self.limit_mib = limit_mib;
        self.storage.set_limit_mib(limit_mib);
        self.settings_error = self.save_settings().err();
    }

    fn save_settings(&self) -> Result<(), LimitSaveError> {
        self.settings
            .save_body_store_limit_mib(self.limit_mib)
            .map_err(LimitSaveError::from)
    }

    pub(crate) fn status_items(&self, lang: Language) -> Vec<StatusItem> {
        let mut items: Vec<_> = self
            .warnings(lang)
            .into_iter()
            .map(|warning| StatusItem::marked(Tone::Warning, warning.clone(), warning))
            .collect();
        if let Some(error) = self.init_error.as_ref() {
            let text = error.localized(lang);
            items.push(StatusItem::marked(Tone::Danger, text.clone(), text));
        } else if let Some(error) = self.settings_error.as_ref() {
            let detail = error.localized(lang);
            let text = i18n::dialogs::body_saving::limit_save_failed(lang, &detail);
            items.push(StatusItem::marked(Tone::Danger, text, detail));
        }
        if self.pending.is_some() {
            items.push(StatusItem::progress(
                lang.body_saving().saving_body.to_owned(),
            ));
        }
        items
    }

    pub(crate) const fn has_progress(&self) -> bool {
        self.bulk.has_progress()
    }

    pub(crate) fn bulk_progress(&self, ui: &mut egui::Ui, lang: Language) -> bool {
        self.bulk.progress(ui, lang)
    }

    pub(crate) const fn has_bulk_notice(&self) -> bool {
        self.bulk.has_notice()
    }

    pub(crate) fn bulk_notice(&self, ui: &mut egui::Ui, lang: Language) -> bool {
        self.bulk.notice(ui, lang)
    }

    pub(crate) fn dismiss_bulk_notice(&mut self) {
        self.bulk.dismiss_notice();
    }

    pub(crate) const fn has_notice(&self) -> bool {
        self.status.is_some()
    }

    pub(crate) fn expire_notice(&mut self) {
        result_notice::expire(&mut self.status);
        self.bulk.expire_notice();
    }

    pub(crate) fn dismiss_notice(&mut self) {
        self.status = None;
    }

    pub(crate) fn notice(&self, ui: &mut egui::Ui, lang: Language) -> bool {
        let Some(notice) = &self.status else {
            return false;
        };
        let (text, tone) = match notice.body() {
            SaveStatus::Saved(saved) => {
                let text = i18n::dialogs::body_saving::saved_body(
                    lang,
                    saved.path(),
                    saved.bytes(),
                    saved.complete(),
                );
                (text, (!saved.complete()).then_some(Tone::Warning))
            }
            SaveStatus::Failed(error) => {
                let detail = error.localized(lang);
                let text = i18n::dialogs::body_saving::save_failed(lang, &detail);
                (text, Some(Tone::Danger))
            }
        };
        notice.show(ui, text, tone, lang)
    }

    pub(crate) fn cancel_bulk(&self) {
        self.bulk.cancel();
    }

    fn warnings(&self, lang: Language) -> Vec<String> {
        let Some(store) = self.storage.status() else {
            return Vec::new();
        };
        let mut warnings = Vec::new();
        if let Some(error) = store.error {
            warnings.push(i18n::dialogs::body_saving::store_error_warning(
                lang, &error,
            ));
        }
        if store.limit_reached {
            warnings.push(i18n::dialogs::body_saving::limit_reached_warning(
                lang,
                store.limit_bytes,
            ));
        }
        if store.low_disk_space {
            warnings.push(i18n::dialogs::body_saving::low_disk_warning(
                lang,
                store.min_free_bytes,
            ));
        }
        warnings
    }
}

const fn format_text(format: SaveFormat, lang: Language) -> (&'static str, &'static str) {
    let text = lang.body_saving();
    match format {
        SaveFormat::Decoded => (text.decoded, text.tooltips.decoded_hint),
        SaveFormat::AsReceived => (text.as_received, text.tooltips.as_received_hint),
    }
}

fn stored_text(stored: &StoredBody, lang: Language) -> String {
    let incomplete = domain::stored_body_incomplete_reason(lang, stored);
    i18n::dialogs::body_saving::stored_summary(lang, stored.stored_bytes(), incomplete.as_deref())
}

#[cfg(test)]
mod tests;
