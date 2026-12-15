//! Modal dialog for inspecting a captured HLS playlist and downloading MPEG-TS and fMP4 segments.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Key, RichText};
use http_inspector_app::exchange::{Exchange, RecordId};
use http_inspector_app::hls::{
    self, HlsDownload, HlsDownloadOutcome, HlsDownloadProgress, HlsInspectError, HlsSessionPlan,
    HlsVariantEntry, SegmentStatus,
};
use http_inspector_app::storage::Storage;

use super::background_task::{BackgroundTask, TaskPoll};
use super::save::{SaveControls, SaveMenuAction};
use crate::i18n::{Language, domain};
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, TypeScale};

const POLL_INTERVAL: Duration = Duration::from_millis(100);

mod progress;
mod segments;
mod variants;
mod widgets;

use progress::{render_outcome_line, render_progress_row};
use segments::render_segments_section;
use variants::render_variants_table;
use widgets::primary_button;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum HlsAction {
    SelectVariant(usize),
    Refresh,
    Download,
    CancelDownload,
    Close,
    SaveMenu(SaveMenuAction),
}

enum HlsInspectFailure {
    Inspect(HlsInspectError),
    WorkerDisconnected,
    Io(io::Error),
}

impl HlsInspectFailure {
    fn localized(&self, lang: Language) -> String {
        match self {
            Self::Inspect(error) => domain::hls_inspect_error(lang, error),
            Self::WorkerDisconnected => lang.hls().worker_disconnected.to_owned(),
            Self::Io(error) => error.to_string(),
        }
    }
}

#[derive(Default)]
pub(crate) struct HlsDialog {
    source_record_id: Option<RecordId>,
    inspecting: Option<BackgroundTask<Result<HlsSessionPlan, HlsInspectError>>>,
    plan: Option<HlsSessionPlan>,
    inspect_error: Option<HlsInspectFailure>,
    selected_variant: usize,
    download: Option<ActiveDownload>,
    last_result: Option<FinishedDownload>,
}

struct ActiveDownload {
    variant_index: usize,
    handle: HlsDownload,
    progress: HlsDownloadProgress,
}

struct FinishedDownload {
    variant_index: usize,
    outcome: HlsDownloadOutcome,
    segment_statuses: Vec<SegmentStatus>,
}

impl HlsDialog {
    pub(crate) const fn is_open(&self) -> bool {
        self.source_record_id.is_some()
    }

    pub(crate) const fn source_record_id(&self) -> Option<RecordId> {
        self.source_record_id
    }

    pub(crate) const fn is_downloading(&self) -> bool {
        self.download.is_some()
    }

    /// Starts background inspection of `playlist_record` against the current session `records`.
    pub(crate) fn open(
        &mut self,
        playlist_record: Exchange,
        records: Vec<Exchange>,
        storage: Storage,
        context: &egui::Context,
    ) {
        let same_record = self.source_record_id == Some(playlist_record.id());
        let previous_variant = same_record.then_some(self.selected_variant);
        self.source_record_id = Some(playlist_record.id());
        self.inspect_error = None;
        if !same_record {
            self.plan = None;
            self.download = None;
            self.last_result = None;
            self.selected_variant = 0;
        } else if !self.is_downloading() {
            self.last_result = None;
        }
        let task = BackgroundTask::start("hls-inspect", context, move || {
            Ok(hls::inspect_captured(&playlist_record, &records, &storage))
        });
        self.inspecting = Some(task);
        if let Some(index) = previous_variant {
            self.selected_variant = index;
        }
    }

    /// Closes the dialog and cancels any in-flight download.
    pub(crate) fn close(&mut self) {
        if let Some(active) = self.download.take() {
            active.handle.cancel();
        }
        self.source_record_id = None;
        self.inspecting = None;
        self.plan = None;
        self.inspect_error = None;
        self.last_result = None;
        self.selected_variant = 0;
    }

    /// Switches the selected quality variant when no download is active.
    pub(crate) const fn select_variant(&mut self, index: usize) {
        if self.download.is_some() {
            return;
        }
        if let Some(plan) = &self.plan
            && index < plan.variants.len()
        {
            self.selected_variant = index;
        }
    }

    /// Starts downloading the currently selected variant into `output_directory`.
    pub(crate) fn start_download(
        &mut self,
        output_directory: PathBuf,
        storage: &Storage,
        proxy_addr: Option<SocketAddr>,
        context: &egui::Context,
    ) {
        if self.download.is_some() {
            return;
        }
        let Some(media_plan) = self
            .selected_entry()
            .and_then(HlsVariantEntry::media)
            .cloned()
        else {
            return;
        };
        let wake = super::background_task::wake(context);
        match hls::start_download(media_plan, output_directory, proxy_addr, storage, wake) {
            Ok(handle) => {
                let progress = handle.progress();
                self.last_result = None;
                self.download = Some(ActiveDownload {
                    variant_index: self.selected_variant,
                    handle,
                    progress,
                });
            }
            Err(error) => {
                self.last_result = Some(FinishedDownload {
                    variant_index: self.selected_variant,
                    outcome: HlsDownloadOutcome::Failed(error),
                    segment_statuses: Vec::new(),
                });
            }
        }
    }

    /// Cancels an active download without closing the dialog.
    pub(crate) fn cancel_download(&self) {
        if let Some(active) = &self.download {
            active.handle.cancel();
        }
    }

    /// Advances background inspection and download progress.
    pub(crate) fn poll(&mut self, context: &egui::Context) {
        self.poll_inspection(context);
        self.poll_download(context);
    }

    fn poll_inspection(&mut self, context: &egui::Context) {
        let Some(task) = self.inspecting.as_ref() else {
            return;
        };
        let result = match task.poll() {
            TaskPoll::Pending => {
                context.request_repaint_after(POLL_INTERVAL);
                return;
            }
            TaskPoll::Ready(result) => result,
            TaskPoll::Disconnected => {
                self.inspecting = None;
                self.inspect_error = Some(HlsInspectFailure::WorkerDisconnected);
                self.plan = None;
                return;
            }
        };
        self.inspecting = None;
        match result {
            Ok(Ok(plan)) => {
                let keep_selection =
                    self.plan.is_some() && self.selected_variant < plan.variants.len();
                if !keep_selection {
                    self.selected_variant = plan.default_variant;
                }
                self.plan = Some(plan);
                self.inspect_error = None;
                if !self.is_downloading() {
                    self.last_result = None;
                }
            }
            Ok(Err(error)) => {
                self.inspect_error = Some(HlsInspectFailure::Inspect(error));
                self.plan = None;
            }
            Err(error) => {
                self.inspect_error = Some(HlsInspectFailure::Io(error));
                self.plan = None;
            }
        }
    }

    fn poll_download(&mut self, context: &egui::Context) {
        let Some(active) = self.download.as_mut() else {
            return;
        };
        active.progress = active.handle.progress();
        if let Some(outcome) = active.handle.try_finish() {
            let progress = active.handle.progress();
            let variant_index = active.variant_index;
            self.download = None;
            self.last_result = Some(FinishedDownload {
                variant_index,
                outcome,
                segment_statuses: progress.segment_statuses,
            });
            context.request_repaint();
        } else {
            context.request_repaint_after(POLL_INTERVAL);
        }
    }

    fn selected_entry(&self) -> Option<&HlsVariantEntry> {
        self.plan
            .as_ref()
            .and_then(|plan| plan.variants.get(self.selected_variant))
    }

    fn segment_statuses_for_selected(&self) -> Option<&[SegmentStatus]> {
        if let Some(active) = &self.download
            && active.variant_index == self.selected_variant
        {
            return Some(&active.progress.segment_statuses);
        }
        if let Some(finished) = &self.last_result
            && finished.variant_index == self.selected_variant
            && !finished.segment_statuses.is_empty()
        {
            return Some(&finished.segment_statuses);
        }
        None
    }

    /// Renders the modal dialog when open and returns any user action.
    pub(crate) fn show(
        &self,
        context: &egui::Context,
        escape_enabled: bool,
        save: &SaveControls,
        lang: Language,
    ) -> Vec<HlsAction> {
        if !self.is_open() {
            return Vec::new();
        }
        let mut actions = self
            .handle_keyboard(context)
            .into_iter()
            .collect::<Vec<_>>();
        let viewport = context.content_rect();
        let width = Layout::HLS_DIALOG_WIDTH.fit(viewport.width());
        let max_height = Layout::HLS_DIALOG_HEIGHT.fit(viewport.height());

        let modal = egui::Modal::new(egui::Id::unique("hls-media-dialog")).show(context, |ui| {
            ui.set_width(width);
            ui.set_max_height(max_height);
            ui.spacing_mut().item_spacing.y = Space::SM;

            ui.heading(lang.hls().heading);
            if let Some(plan) = &self.plan {
                let palette = Palette::of(ui);
                ui.add(
                    egui::Label::new(
                        RichText::new(plan.source_url.as_str())
                            .monospace()
                            .size(TypeScale::STATUS)
                            .color(palette.secondary),
                    )
                    .truncate(),
                )
                .on_hover_text(plan.source_url.as_str());
            }

            ui.separator();
            actions.extend(self.render_body(ui, lang));
            ui.separator();
            if self.is_downloading() {
                save.directory_summary(ui, lang);
            } else {
                ui.label(lang.save().save_directory);
                actions.extend(
                    save.directory_field(ui, lang, "hls-download-directory")
                        .into_iter()
                        .map(HlsAction::SaveMenu),
                );
            }
            if let Some(footer_action) = self.render_footer(ui, lang) {
                actions.push(footer_action);
            }
        });

        let escaped = escape_enabled
            && (modal.should_close() || context.input(|input| input.key_pressed(Key::Escape)));
        if escaped {
            actions.push(HlsAction::Close);
        }
        actions
    }

    fn handle_keyboard(&self, context: &egui::Context) -> Option<HlsAction> {
        if self.download.is_some() {
            return None;
        }
        let plan = self.plan.as_ref()?;
        if !plan.is_master || plan.variants.len() < 2 {
            return None;
        }
        let last = plan.variants.len().saturating_sub(1);
        context.input(|input| {
            if input.key_pressed(Key::ArrowUp) && self.selected_variant > 0 {
                Some(HlsAction::SelectVariant(self.selected_variant - 1))
            } else if input.key_pressed(Key::ArrowDown) && self.selected_variant < last {
                Some(HlsAction::SelectVariant(self.selected_variant + 1))
            } else {
                None
            }
        })
    }

    fn render_body(&self, ui: &mut egui::Ui, lang: Language) -> Option<HlsAction> {
        if self.inspecting.is_some() && self.plan.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(lang.hls().inspecting_playlist);
            });
            return None;
        }
        if let Some(error) = &self.inspect_error {
            let palette = Palette::of(ui);
            ui.add(
                egui::Label::new(RichText::new(error.localized(lang)).color(palette.error)).wrap(),
            );
            return None;
        }
        let plan = self.plan.as_ref()?;
        let mut action = None;

        if plan.is_master {
            if let Some(selected) = render_variants_table(
                ui,
                &plan.variants,
                self.selected_variant,
                self.is_downloading(),
                lang,
            ) {
                action = Some(HlsAction::SelectVariant(selected));
            }
            ui.add_space(Space::XS);
        }

        if let Some(entry) = self.selected_entry() {
            if let Some(media) = entry.media() {
                render_segments_section(
                    ui,
                    media,
                    self.segment_statuses_for_selected(),
                    self.is_downloading(),
                    lang,
                );
            }
            self.render_status_line(ui, entry, lang);
        }
        action
    }

    fn render_status_line(&self, ui: &mut egui::Ui, entry: &HlsVariantEntry, lang: Language) {
        if let Some(active) = &self.download {
            ui.add_space(Space::XS);
            render_progress_row(ui, &active.progress, lang);
            return;
        }
        if let Some(finished) = &self.last_result
            && finished.variant_index == self.selected_variant
        {
            ui.add_space(Space::XS);
            render_outcome_line(ui, &finished.outcome, lang);
            return;
        }
        if let Some(reason) = entry.blocked_reason() {
            ui.add_space(Space::XS);
            let palette = Palette::of(ui);
            ui.add(
                egui::Label::new(
                    RichText::new(domain::hls_blocked_reason(lang, &reason)).color(palette.warning),
                )
                .wrap(),
            );
        }
    }

    fn render_footer(&self, ui: &mut egui::Ui, lang: Language) -> Option<HlsAction> {
        let text = lang.hls();
        let can_download = self
            .selected_entry()
            .is_some_and(HlsVariantEntry::can_download)
            && !self.is_downloading()
            && self.inspecting.is_none();

        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let label = if self
                .selected_entry()
                .and_then(HlsVariantEntry::media)
                .is_some_and(|plan| plan.playlist.init_map.is_some())
            {
                text.download_mp4
            } else {
                text.download_ts
            };
            let download_resp = primary_button(ui, label, can_download);
            if download_resp.clicked() {
                action = Some(HlsAction::Download);
            }
            if self.is_downloading() {
                if ui.button(lang.shared().cancel).clicked() {
                    action = Some(HlsAction::CancelDownload);
                }
            } else if ui
                .add_enabled(self.inspecting.is_none(), egui::Button::new(text.refresh))
                .clicked()
            {
                action = Some(HlsAction::Refresh);
            }
            if ui.button(text.close).clicked() {
                action = Some(HlsAction::Close);
            }
        });
        action
    }
}

#[cfg(test)]
mod tests;
