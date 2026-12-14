//! Showing the byte range of a `206` response and merging range responses.

use crate::app::AppAction;
use crate::app::state::{RangeMergeError, SessionError};
use crate::dialogs::body_saving::privacy_notice;
use crate::dialogs::save::SaveControls;
use crate::i18n::{self, Language, domain};
use crate::style::theme::Palette;
use crate::style::tokens::Layout;
use crate::workbench::controls;
use std::time::Duration;

use eframe::egui;
use http_inspector_app::exchange::Exchange;
use http_inspector_app::storage::{RangePlan, Storage};

use crate::InspectorApp;

use super::background_task::{BackgroundTask, TaskPoll};

/// Gaps listed in the dialog before the rest are counted.
const SHOWN_GAPS: usize = 8;

#[derive(Clone, Copy)]
pub(crate) enum RangeAction {
    CancelPlanning,
    Confirm(bool),
}

/// The `Merge ranges…` request and the dialog that confirms it.
#[derive(Default)]
pub(super) struct MergeControls {
    /// A plan being made on a background thread.
    planning: Option<BackgroundTask<Option<RangePlan>>>,
    plan: Option<RangePlan>,
}

impl MergeControls {
    /// Reports whether the dialog is open or about to open.
    pub(super) const fn is_open(&self) -> bool {
        self.planning.is_some() || self.plan.is_some()
    }
}

/// Adds the byte range and `Merge ranges…` to a response save menu.
/// Returns whether the menu should close.
pub(super) fn menu_items(ui: &mut egui::Ui, record: &Exchange, lang: Language) -> bool {
    let Some(range) = Storage::response_range(record) else {
        return false;
    };
    let text = lang.range_merge();
    ui.separator();
    ui.weak(range_text(range.start(), range.end(), range.total(), lang));
    ui.add(controls::menu_item(text.menu_item))
        .on_hover_text(text.tooltips.menu_item_hint)
        .clicked()
}

fn range_text(start: u64, end: u64, total: Option<u64>, lang: Language) -> String {
    i18n::dialogs::range_merge::range_text(lang, start, end, total)
}

fn gap_lines(plan: &RangePlan, lang: Language) -> Vec<String> {
    let mut lines: Vec<String> = plan
        .gaps_with_lengths()
        .take(SHOWN_GAPS)
        .map(|(first, last, length)| {
            i18n::dialogs::range_merge::missing_gap(lang, first, last, length)
        })
        .collect();
    if plan.gaps().len() > SHOWN_GAPS {
        let more = plan.gaps().len() - SHOWN_GAPS;
        lines.push(i18n::dialogs::range_merge::more_gaps(lang, more));
    }
    lines
}

/// Shows the plan and collects directory edits before the save decision.
fn dialog(
    context: &egui::Context,
    plan: &RangePlan,
    save: &SaveControls,
    lang: Language,
) -> Vec<AppAction> {
    let text = lang.range_merge();
    let shared = lang.shared();
    let mut choice = None;
    let mut actions = Vec::new();
    let viewport = context.content_rect();
    let max_width = Layout::BODY_EXPORT_WIDTH.fit(viewport.width());
    let max_scroll_height = Layout::BODY_EXPORT_HEIGHT.fit(viewport.height());
    let modal = egui::Modal::new(egui::Id::unique("merge-ranges")).show(context, |ui| {
        ui.set_max_width(max_width);
        ui.heading(text.heading);
        egui::ScrollArea::vertical()
            .max_height(max_scroll_height)
            .show(ui, |ui| {
                ui.label(i18n::dialogs::range_merge::plan_text(lang, plan));
                let palette = Palette::of(ui);
                if plan.validator().is_none() {
                    ui.colored_label(palette.warning, text.missing_validator_warning);
                }
                for line in gap_lines(plan, lang) {
                    ui.colored_label(palette.warning, line);
                }
                if let Some(reason) = domain::range_plan_incomplete_reason(lang, plan) {
                    let note = i18n::dialogs::range_merge::partial_file_note(lang, &reason);
                    ui.colored_label(palette.warning, note);
                }
                ui.label(lang.save().save_directory);
                actions.extend(
                    save.directory_field(ui, lang, "range-merge-directory")
                        .into_iter()
                        .map(AppAction::SaveMenu),
                );
                ui.label(privacy_notice(lang));
            });
        ui.horizontal_wrapped(|ui| {
            let save_label = if plan.is_complete() {
                shared.save
            } else {
                text.save_incomplete
            };
            if ui
                .add_enabled(save.directory().is_ok(), egui::Button::new(save_label))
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
        choice = Some(false);
    }
    actions.extend(choice.map(|save| AppAction::Range(RangeAction::Confirm(save))));
    actions
}

impl InspectorApp {
    pub(crate) fn show_range_merge(&self, context: &egui::Context) -> Vec<AppAction> {
        let lang = self.language();
        let merge = &self.session.body_saving.merge;
        if merge.planning.is_some() {
            let modal = egui::Modal::new(egui::Id::unique("plan-ranges")).show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(lang.range_merge().checking_ranges);
                });
                ui.button(lang.shared().cancel).clicked()
            });
            return (modal.should_close() || modal.inner)
                .then_some(AppAction::Range(RangeAction::CancelPlanning))
                .into_iter()
                .collect();
        }
        merge.plan.as_ref().map_or_else(Vec::new, |plan| {
            dialog(context, plan, &self.dialogs.save, lang)
        })
    }

    pub(crate) fn apply_range_action(&mut self, action: RangeAction) {
        match action {
            RangeAction::CancelPlanning => self.session.body_saving.merge.planning = None,
            RangeAction::Confirm(save) => self.finish_range_merge(save),
        }
    }

    fn finish_range_merge(&mut self, save: bool) {
        let Some(plan) = self.session.body_saving.merge.plan.take() else {
            return;
        };
        if !save {
            return;
        }
        let directory = match self.dialogs.save.directory() {
            Ok(directory) => directory,
            Err(error) => {
                self.report_error(SessionError::RangeMerge(RangeMergeError::Directory(error)));
                return;
            }
        };
        let storage = self.session.body_saving.storage();
        if !storage.is_available() {
            self.report_error(SessionError::RangeMerge(RangeMergeError::SavingUnavailable));
            return;
        }
        match storage.merge_ranges(plan, directory) {
            Ok(receiver) => self
                .session
                .body_saving
                .track(BackgroundTask::track(receiver)),
            Err(error) => self.report_error(SessionError::RangeMerge(RangeMergeError::Io(error))),
        }
    }
}

impl InspectorApp {
    /// Starts planning a merge for `record` on a background thread.
    pub(crate) fn start_range_plan(&mut self, record: &Exchange) {
        let storage = self.session.body_saving.storage();
        if !storage.is_available() {
            return;
        }
        let candidates = self.session.records().iter();
        match storage.plan_ranges(record, candidates) {
            Ok(Some(receiver)) => {
                self.session.body_saving.merge.planning = Some(BackgroundTask::track(receiver));
            }
            Ok(None) => {}
            Err(error) => self.report_error(SessionError::RangeMerge(RangeMergeError::Io(error))),
        }
    }

    /// Collects the merge plan when the worker has finished.
    pub(crate) fn poll_range_plan(&mut self, context: &egui::Context) {
        let Some(task) = self.session.body_saving.merge.planning.as_ref() else {
            return;
        };
        let result = match task.poll() {
            TaskPoll::Ready(result) => result,
            TaskPoll::Pending => {
                context.request_repaint_after(Duration::from_millis(100));
                return;
            }
            TaskPoll::Disconnected => {
                self.session.body_saving.merge.planning = None;
                self.report_error(SessionError::RangeMerge(RangeMergeError::WorkerStopped));
                return;
            }
        };
        self.session.body_saving.merge.planning = None;
        match result {
            Ok(plan) => self.session.body_saving.merge.plan = plan,
            Err(error) => self.report_error(SessionError::RangeMerge(RangeMergeError::Io(error))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_ranges() {
        assert_eq!(
            range_text(0, 99, Some(1000), Language::English),
            "206 range: bytes 0-99 of 1000"
        );
        assert_eq!(
            range_text(5, 9, None, Language::English),
            "206 range: bytes 5-9 of unknown"
        );
        assert_eq!(
            range_text(0, 99, Some(1000), Language::Korean),
            "206 범위: 0-99 / 전체 1000바이트"
        );
        assert_eq!(
            range_text(5, 9, None, Language::Korean),
            "206 범위: 5-9 / 전체 알 수 없음"
        );
    }
}
