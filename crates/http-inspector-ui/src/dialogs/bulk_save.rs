//! The `Save bodies…` dialog and the progress of a running bulk save.

use crate::i18n::{self, Language};
use crate::style::fonts;
use crate::style::tokens::Layout;
use std::io;
use std::time::Duration;

use eframe::egui;
use http_inspector_app::exchange::Exchange;
use http_inspector_app::storage::{BODIES_FOLDER_PREFIX, new_folder_path};
use http_inspector_app::storage::{BulkBodyFormat, BulkLayout, BulkRun, BulkSides, BulkSummary};

use crate::InspectorApp;
use crate::app::AppAction;
use crate::dialogs::body_saving::privacy_notice;
use crate::dialogs::result_notice::{self, ResultNotice};
use crate::dialogs::save::{SaveControls, localize_directory_error};

const MANIFEST_FILENAME: &str = "manifest.json";

/// Which requests a bulk save covers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BulkScope {
    All,
    Filtered,
    Selected,
}

/// Choices made in the dialog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BulkChoice {
    pub(super) scope: BulkScope,
    pub(super) sides: BulkSides,
    pub(super) format: BulkBodyFormat,
    pub(super) layout: BulkLayout,
}

impl Default for BulkChoice {
    fn default() -> Self {
        Self {
            scope: BulkScope::Filtered,
            sides: BulkSides::Responses,
            format: BulkBodyFormat::Decoded,
            layout: BulkLayout::Flat,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum BulkAction {
    Close,
    Save(BulkChoice),
}

/// How many requests each scope covers, shown next to the choices.
#[derive(Clone, Copy, Debug)]
pub(super) struct ScopeCounts {
    pub(crate) all: usize,
    pub(crate) filtered: usize,
    pub(super) selected: usize,
}

enum BulkFailure {
    Directory(io::Error),
    Unavailable,
    Io(String),
}

impl BulkFailure {
    fn localized(&self, lang: Language) -> String {
        match self {
            Self::Directory(err) => localize_directory_error(err, lang),
            Self::Unavailable => lang.bulk_save().unavailable.to_owned(),
            Self::Io(detail) => detail.clone(),
        }
    }
}

/// Outcome of the most recent bulk save.
enum BulkResult {
    Finished(BulkSummary),
    Failed(BulkFailure),
}

/// The bulk save dialog, the running save and its last result.
#[derive(Default)]
pub(super) struct BulkControls {
    dialog: Option<BulkChoice>,
    last_choice: Option<BulkChoice>,
    running: Option<BulkRun>,
    result: Option<ResultNotice<BulkResult>>,
}

impl BulkControls {
    /// Opens the dialog unless a bulk save is already running.
    pub(super) fn open(&mut self) {
        if self.running.is_none() {
            self.dialog = Some(self.last_choice.unwrap_or_default());
        }
    }

    pub(super) const fn is_open(&self) -> bool {
        self.dialog.is_some()
    }

    /// Shows the form and reports what the user chose.
    fn show(
        &mut self,
        context: &egui::Context,
        counts: ScopeCounts,
        save: &SaveControls,
        lang: Language,
    ) -> Vec<AppAction> {
        let Some(choice) = self.dialog.as_mut() else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        let mut confirmed = None;
        let viewport = context.content_rect();
        let max_width = Layout::BODY_EXPORT_WIDTH.fit(viewport.width());
        let max_scroll_height = Layout::BODY_EXPORT_HEIGHT.fit(viewport.height());
        let modal = egui::Modal::new(egui::Id::unique("save-bodies")).show(context, |ui| {
            ui.set_max_width(max_width);
            ui.heading(lang.bulk_save().heading);
            egui::ScrollArea::vertical()
                .max_height(max_scroll_height)
                .show(ui, |ui| {
                    choice_options(ui, choice, counts, save, lang, &mut actions);
                });
            confirmed = confirm_buttons(ui, save.directory().is_ok(), lang);
        });
        if modal.should_close() {
            confirmed = Some(false);
        }
        actions.extend(confirmed.map(|confirmed| {
            if confirmed {
                AppAction::BulkSave(BulkAction::Save(*choice))
            } else {
                AppAction::BulkSave(BulkAction::Close)
            }
        }));
        actions
    }

    const fn finish(&mut self, action: BulkAction) -> Option<BulkChoice> {
        self.dialog = None;
        if let BulkAction::Save(choice) = action {
            self.last_choice = Some(choice);
            Some(choice)
        } else {
            None
        }
    }

    /// Collects a finished save; call once per frame.
    pub(super) fn poll(&mut self, context: &egui::Context) {
        let Some(running) = self.running.as_ref() else {
            return;
        };
        match running.try_finish() {
            Some(Ok(summary)) => {
                self.set_result(BulkResult::Finished(summary));
                self.running = None;
            }
            Some(Err(error)) => {
                self.set_result(BulkResult::Failed(BulkFailure::Io(error.to_string())));
                self.running = None;
            }
            None => context.request_repaint_after(Duration::from_millis(200)),
        }
    }

    pub(super) const fn has_progress(&self) -> bool {
        self.running.is_some()
    }

    /// Shows progress with a Cancel button in the status bar.
    pub(super) fn progress(&self, ui: &mut egui::Ui, lang: Language) -> bool {
        if let Some(running) = self.running.as_ref() {
            let progress = running.progress();
            ui.label("·");
            #[expect(
                clippy::cast_precision_loss,
                reason = "The fraction only sizes a progress bar"
            )]
            let fraction = progress.done as f32 / progress.total.max(1) as f32;
            ui.add(
                egui::ProgressBar::new(fraction)
                    .desired_width(Layout::BULK_PROGRESS_WIDTH)
                    .text(format!("{}/{}", progress.done, progress.total)),
            );
            ui.label(i18n::dialogs::bulk_save::saving_progress(
                lang,
                progress.bytes,
            ));
            if progress.cancelled {
                ui.weak(lang.bulk_save().cancelling);
                return false;
            }
            return ui.small_button(lang.shared().cancel).clicked();
        }
        false
    }

    pub(super) const fn has_notice(&self) -> bool {
        self.result.is_some()
    }

    pub(super) fn expire_notice(&mut self) {
        result_notice::expire(&mut self.result);
    }

    pub(super) fn dismiss_notice(&mut self) {
        self.result = None;
    }

    pub(super) fn notice(&self, ui: &mut egui::Ui, lang: Language) -> bool {
        let Some(notice) = &self.result else {
            return false;
        };
        let (text, tone) = match notice.body() {
            BulkResult::Finished(summary) => (
                i18n::dialogs::bulk_save::summary_text(lang, summary),
                if summary.failed() > 0 {
                    Some(crate::style::tokens::Tone::Danger)
                } else if summary.incomplete() > 0 || summary.cancelled() {
                    Some(crate::style::tokens::Tone::Warning)
                } else {
                    None
                },
            ),
            BulkResult::Failed(error) => {
                let detail = error.localized(lang);
                let text = i18n::dialogs::bulk_save::failed(lang, &detail);
                (text, Some(crate::style::tokens::Tone::Danger))
            }
        };
        notice.show(ui, text, tone, lang)
    }

    fn set_result(&mut self, result: BulkResult) {
        let sticky = match &result {
            BulkResult::Finished(summary) => {
                summary.failed() > 0 || summary.incomplete() > 0 || summary.cancelled()
            }
            BulkResult::Failed(_) => true,
        };
        self.result = Some(ResultNotice::new(result, sticky));
    }

    pub(super) fn cancel(&self) {
        if let Some(running) = self.running.as_ref() {
            running.cancel();
        }
    }

    fn start(&mut self, started: io::Result<BulkRun>) {
        self.result = None;
        match started {
            Ok(running) => self.running = Some(running),
            Err(error) => {
                self.set_result(BulkResult::Failed(BulkFailure::Io(error.to_string())));
            }
        }
    }
}

fn choice_options(
    ui: &mut egui::Ui,
    choice: &mut BulkChoice,
    counts: ScopeCounts,
    save: &SaveControls,
    lang: Language,
    actions: &mut Vec<AppAction>,
) {
    let text = lang.bulk_save();
    ui.label(text.requests_label);
    ui.horizontal_wrapped(|ui| {
        let filtered_label = i18n::dialogs::bulk_save::scope_filtered(lang, counts.filtered);
        let all_label = i18n::dialogs::bulk_save::scope_all(lang, counts.all);
        ui.radio_value(&mut choice.scope, BulkScope::Filtered, filtered_label);
        ui.radio_value(&mut choice.scope, BulkScope::All, all_label);
        ui.add_enabled_ui(counts.selected > 0, |ui| {
            ui.radio_value(
                &mut choice.scope,
                BulkScope::Selected,
                text.selected_request,
            );
        });
    });
    ui.label(text.bodies_label);
    ui.horizontal_wrapped(|ui| {
        ui.radio_value(&mut choice.sides, BulkSides::Responses, text.responses);
        ui.radio_value(&mut choice.sides, BulkSides::Requests, text.requests);
        ui.radio_value(&mut choice.sides, BulkSides::Both, text.both);
    });
    ui.label(text.format_label);
    ui.horizontal_wrapped(|ui| {
        ui.radio_value(&mut choice.format, BulkBodyFormat::Decoded, text.decoded)
            .on_hover_text(text.tooltips.decoded_hint);
        ui.radio_value(
            &mut choice.format,
            BulkBodyFormat::AsReceived,
            text.as_received,
        )
        .on_hover_text(text.tooltips.as_received_hint);
    });
    ui.label(text.folders_label);
    ui.horizontal_wrapped(|ui| {
        ui.radio_value(&mut choice.layout, BulkLayout::Flat, text.one_folder);
        ui.radio_value(
            &mut choice.layout,
            BulkLayout::HostPath,
            text.host_path_folders,
        );
    });
    ui.label(text.save_to);
    actions.extend(
        save.directory_field(ui, lang, "bulk-save-directory")
            .into_iter()
            .map(AppAction::SaveMenu),
    );
    ui.horizontal_wrapped(|ui| {
        ui.weak(text.empty_skipped);
        ui.weak("·");
        ui.label(egui::RichText::new(MANIFEST_FILENAME).font(fonts::data()))
            .on_hover_text(text.tooltips.manifest_hint);
    });
    ui.label(privacy_notice(lang));
}

fn confirm_buttons(ui: &mut egui::Ui, can_save: bool, lang: Language) -> Option<bool> {
    let shared = lang.shared();
    let mut confirmed = None;
    ui.horizontal_wrapped(|ui| {
        if save_button(ui, can_save, lang).clicked() {
            confirmed = Some(true);
        }
        if ui.button(shared.cancel).clicked() {
            confirmed = Some(false);
        }
    });
    confirmed
}

fn save_button(ui: &mut egui::Ui, can_save: bool, lang: Language) -> egui::Response {
    ui.add_enabled(can_save, egui::Button::new(lang.shared().save))
}

impl InspectorApp {
    /// Shows the `Save bodies…` dialog and reports the user action.
    pub(crate) fn show_bulk_save(&mut self, context: &egui::Context) -> Vec<AppAction> {
        let counts = ScopeCounts {
            all: self.session.records().len(),
            filtered: self.filtered_records().len(),
            selected: usize::from(self.requests.selected.is_some()),
        };
        let lang = self.language();
        self.session
            .body_saving
            .bulk
            .show(context, counts, &self.dialogs.save, lang)
    }

    pub(crate) fn apply_bulk_action(&mut self, action: BulkAction) {
        if let Some(choice) = self.session.body_saving.bulk.finish(action) {
            self.save_bulk(choice);
        }
    }

    fn save_bulk(&mut self, choice: BulkChoice) {
        let directory = match self.dialogs.save.directory() {
            Ok(directory) => directory,
            Err(error) => {
                self.session
                    .body_saving
                    .bulk
                    .set_result(BulkResult::Failed(BulkFailure::Directory(error)));
                return;
            }
        };
        let storage = self.session.body_saving.storage().clone();
        if !storage.is_available() {
            self.session
                .body_saving
                .bulk
                .set_result(BulkResult::Failed(BulkFailure::Unavailable));
            return;
        }
        let records: Vec<&Exchange> = match choice.scope {
            BulkScope::All => self.session.records().iter().collect(),
            BulkScope::Filtered => self.filtered_records(),
            BulkScope::Selected => self
                .session
                .records()
                .iter()
                .filter(|record| Some(record.id()) == self.requests.selected)
                .collect(),
        };
        let folder = new_folder_path(&directory, BODIES_FOLDER_PREFIX);
        let started =
            storage.save_all(&records, choice.sides, choice.format, choice.layout, folder);
        self.session.body_saving.bulk.start(started);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_text(shape: &egui::Shape, needle: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text().contains(needle),
            egui::Shape::Vec(items) => items.iter().any(|item| has_text(item, needle)),
            _ => false,
        }
    }

    fn render_dialog(save: &SaveControls, lang: Language) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
        let mut controls = BulkControls::default();
        controls.open();
        let counts = ScopeCounts {
            all: 3,
            filtered: 2,
            selected: 1,
        };
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 420.0));
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let _ = controls.show(ui.ctx(), counts, save, lang);
            });
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        shapes
    }

    #[test]
    fn reopening_remembers_the_confirmed_choice_after_a_cancellation() {
        let choice = BulkChoice {
            sides: BulkSides::Both,
            ..BulkChoice::default()
        };
        let mut controls = BulkControls::default();
        controls.open();
        assert_eq!(controls.finish(BulkAction::Save(choice)), Some(choice));
        assert!(!controls.is_open());

        controls.open();
        assert_eq!(controls.dialog, Some(choice));
        controls.dialog = Some(BulkChoice::default());
        assert_eq!(controls.finish(BulkAction::Close), None);
        assert!(!controls.is_open());

        controls.open();
        assert_eq!(controls.dialog, Some(choice));
    }

    #[test]
    fn save_button_enabled_tracks_directory_validity() {
        let ctx = egui::Context::default();
        let mut enabled_state = (false, true);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                enabled_state.0 = save_button(ui, true, Language::English).enabled();
                enabled_state.1 = save_button(ui, false, Language::English).enabled();
            });
        });
        output.textures_delta.clear();
        assert!(enabled_state.0);
        assert!(!enabled_state.1);
    }

    #[test]
    fn dialog_renders_destination_manifest_privacy_and_error_states() {
        for lang in [Language::English, Language::Korean] {
            let mut save = SaveControls::new();
            save.set_directory(std::env::temp_dir().display().to_string());
            let shapes = render_dialog(&save, lang);
            assert!(
                shapes
                    .iter()
                    .any(|s| has_text(&s.shape, lang.bulk_save().save_to))
            );
            assert!(
                shapes
                    .iter()
                    .any(|s| has_text(&s.shape, lang.bulk_save().empty_skipped))
            );
            assert!(shapes.iter().any(|s| has_text(&s.shape, MANIFEST_FILENAME)));
            assert!(
                shapes
                    .iter()
                    .any(|s| has_text(&s.shape, privacy_notice(lang)))
            );

            save.set_directory(String::new());
            let shapes = render_dialog(&save, lang);
            assert!(
                shapes
                    .iter()
                    .any(|s| has_text(&s.shape, lang.save().directory_invalid_short))
            );
        }
    }
}
