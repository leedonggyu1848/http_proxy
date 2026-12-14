//! The `Save bodies…` dialog and the progress of a running bulk save.

use crate::i18n::{self, Language};
use crate::style::fonts;
use crate::style::tokens::{Layout, ThemeTokens};
use std::io;
use std::path::Path;
use std::time::Duration;

use eframe::egui;
use http_inspector_app::exchange::Exchange;
use http_inspector_app::storage::{BODIES_FOLDER_PREFIX, new_folder_path};
use http_inspector_app::storage::{BulkBodyFormat, BulkLayout, BulkRun, BulkSides, BulkSummary};
use http_inspector_ui_model::target_view::middle_ellipsis_path;

use crate::InspectorApp;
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

/// Destination preview and validation state for the bulk save dialog.
struct SaveTarget {
    path_display: String,
    error: Option<&'static str>,
}

impl SaveTarget {
    fn from_save(save: &SaveControls, lang: Language) -> Self {
        let raw = save.directory_text().trim();
        let error = save.directory_error(lang);
        let path_display = if error.is_some() {
            raw.to_owned()
        } else {
            let folder = Path::new(raw).join(format!("{BODIES_FOLDER_PREFIX}-<time>"));
            format!("{}{}", folder.display(), std::path::MAIN_SEPARATOR)
        };
        Self {
            path_display,
            error,
        }
    }

    const fn can_save(&self) -> bool {
        self.error.is_none()
    }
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
        target: &SaveTarget,
        lang: Language,
    ) -> Option<BulkAction> {
        let choice = self.dialog.as_mut()?;
        let mut confirmed = None;
        let viewport = context.content_rect();
        let max_width = Layout::BODY_EXPORT_WIDTH.fit(viewport.width());
        let max_scroll_height = Layout::BODY_EXPORT_HEIGHT.fit(viewport.height());
        let modal = egui::Modal::new(egui::Id::unique("save-bodies")).show(context, |ui| {
            ui.set_max_width(max_width);
            ui.heading(lang.bulk_save().heading);
            egui::ScrollArea::vertical()
                .max_height(max_scroll_height)
                .show(ui, |ui| choice_options(ui, choice, counts, target, lang));
            confirmed = confirm_buttons(ui, target.can_save(), lang);
        });
        if modal.should_close() {
            confirmed = Some(false);
        }
        confirmed.map(|confirmed| {
            if confirmed {
                BulkAction::Save(*choice)
            } else {
                BulkAction::Close
            }
        })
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
    target: &SaveTarget,
    lang: Language,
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
    save_to_row(ui, target, lang);
    ui.horizontal_wrapped(|ui| {
        ui.weak(text.empty_skipped);
        ui.weak("·");
        ui.label(egui::RichText::new(MANIFEST_FILENAME).font(fonts::data()))
            .on_hover_text(text.tooltips.manifest_hint);
    });
    ui.label(privacy_notice(lang));
}

fn save_to_row(ui: &mut egui::Ui, target: &SaveTarget, lang: Language) {
    let label = lang.bulk_save().save_to;
    ui.horizontal(|ui| {
        ui.label(label);
        if let Some(reason) = target.error {
            let error_color = ThemeTokens::for_theme(ui.ctx().theme()).status.error;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(reason)
                        .font(fonts::input_error())
                        .color(error_color),
                );
                if !target.path_display.is_empty() {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        elided_path_label(ui, &target.path_display, Some(error_color));
                    });
                }
            });
        } else {
            elided_path_label(ui, &target.path_display, None);
        }
    });
}

fn elided_path_label(ui: &mut egui::Ui, full_path: &str, color: Option<egui::Color32>) {
    let font = fonts::data();
    let char_width = ui.fonts_mut(|fonts| fonts.glyph_width(&font, 'M')).max(1.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Available width and glyph width are nonnegative and UI-sized"
    )]
    let max_chars = (ui.available_width().max(0.0) / char_width) as usize;
    let display = middle_ellipsis_path(full_path, max_chars);
    let mut text = egui::RichText::new(display).font(font);
    if let Some(color) = color {
        text = text.color(color);
    }
    ui.add(egui::Label::new(text).truncate())
        .on_hover_text(full_path);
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
    pub(crate) fn show_bulk_save(&mut self, context: &egui::Context) -> Option<BulkAction> {
        let counts = ScopeCounts {
            all: self.session.records().len(),
            filtered: self.filtered_records().len(),
            selected: usize::from(self.requests.selected.is_some()),
        };
        let lang = self.language();
        let target = SaveTarget::from_save(&self.dialogs.save, lang);
        self.session
            .body_saving
            .bulk
            .show(context, counts, &target, lang)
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

    fn render_dialog(target: &SaveTarget, lang: Language) -> Vec<egui::epaint::ClippedShape> {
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
                let _ = controls.show(ui.ctx(), counts, target, lang);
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
    fn save_target_shows_folder_preview_for_existing_directory() {
        let dir = std::env::temp_dir();
        let mut save = SaveControls::new();
        save.set_directory(dir.display().to_string());

        let target = SaveTarget::from_save(&save, Language::English);
        let expected = format!(
            "{}{}",
            dir.join(format!("{BODIES_FOLDER_PREFIX}-<time>")).display(),
            std::path::MAIN_SEPARATOR
        );
        assert_eq!(target.path_display, expected);
        assert_eq!(target.error, None);
        assert!(target.can_save());
    }

    #[test]
    fn save_target_reports_error_for_missing_directory() {
        let missing = std::env::temp_dir().join("http-inspector-missing-bulk-save-dir");
        let mut save = SaveControls::new();
        save.set_directory(missing.display().to_string());

        for lang in [Language::English, Language::Korean] {
            let target = SaveTarget::from_save(&save, lang);
            assert_eq!(target.path_display, missing.display().to_string());
            assert_eq!(target.error, Some(lang.save().directory_invalid_short));
            assert!(!target.can_save());
        }

        save.set_directory(String::new());
        let empty = SaveTarget::from_save(&save, Language::English);
        assert_eq!(empty.path_display, "");
        assert_eq!(
            empty.error,
            Some(Language::English.save().directory_invalid_short)
        );
        assert!(!empty.can_save());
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
            let valid = SaveTarget {
                path_display: format!("/tmp/{BODIES_FOLDER_PREFIX}-<time>/"),
                error: None,
            };
            let shapes = render_dialog(&valid, lang);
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

            let invalid = SaveTarget {
                path_display: "/no/such/folder".to_owned(),
                error: Some(lang.save().directory_invalid_short),
            };
            let shapes = render_dialog(&invalid, lang);
            assert!(
                shapes
                    .iter()
                    .any(|s| has_text(&s.shape, lang.save().directory_invalid_short))
            );
        }
    }

    fn collect_text_bounds(shape: &egui::Shape, min_x: &mut f32, max_x: &mut f32) {
        match shape {
            egui::Shape::Text(text) => {
                let rect = text.visual_bounding_rect();
                if rect.is_finite() && rect.width() > 0.0 {
                    *min_x = min_x.min(rect.min.x);
                    *max_x = max_x.max(rect.max.x);
                }
            }
            egui::Shape::Vec(items) => {
                for item in items {
                    collect_text_bounds(item, min_x, max_x);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn long_destination_path_elides_middle_and_keeps_final_folder_within_modal_width() {
        let long_segments = "nested-save-directory-segment/".repeat(6);
        let full_path = format!("/very/long/{long_segments}{BODIES_FOLDER_PREFIX}-<time>/");
        let max_modal_width = Layout::BODY_EXPORT_WIDTH.fit(640.0);
        for lang in [Language::English, Language::Korean] {
            let target = SaveTarget {
                path_display: full_path.clone(),
                error: None,
            };
            let shapes = render_dialog(&target, lang);
            let tail = format!("{BODIES_FOLDER_PREFIX}-<time>/");
            assert!(
                shapes
                    .iter()
                    .any(|s| has_text(&s.shape, &tail) && has_text(&s.shape, "…")),
                "{lang:?}: expected middle-elided path keeping {tail}"
            );
            let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
            for clipped in &shapes {
                collect_text_bounds(&clipped.shape, &mut min_x, &mut max_x);
            }
            assert!(
                max_x - min_x <= max_modal_width + 2.0,
                "{lang:?}: rendered dialog text width {} exceeded {max_modal_width}",
                max_x - min_x
            );
        }
    }
}
