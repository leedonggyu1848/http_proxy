//! Modal dialog for inspecting a captured HLS playlist and downloading MPEG-TS and fMP4 segments.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Key, RichText};
use http_inspector_app::exchange::{Exchange, RecordId};
use http_inspector_app::hls::{
    self, HlsDownloadOutcome, HlsInspectError, HlsSessionPlan, HlsVariantEntry, ManualStartError,
    SegmentStatus,
};
use http_inspector_app::media::{Job, JobId, MediaManager, Status};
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
pub(super) mod widgets;

use super::manual_auth::{ManualInput, ManualScope};
use progress::{render_outcome_line, render_progress_row};
use segments::render_segments_section;
use variants::render_variants_table;
use widgets::{auth_prompt, primary_button, queue_label};

const fn manual_scope(lang: Language) -> ManualScope {
    ManualScope {
        id: "hls",
        invalid: lang.hls().manual_invalid,
        unavailable: lang.hls().manual_unavailable,
    }
}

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
    manual: ManualInput,
}

struct ActiveDownload {
    variant_index: usize,
    id: JobId,
}

struct FinishedDownload {
    variant_index: usize,
    // Busy jobs with manual credentials need a fresh submission in Downloads.
    outcome: Option<HlsDownloadOutcome>,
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
        self.manual.clear();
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

    /// Detach the dialog. The download remains available in Downloads.
    pub(crate) fn close(&mut self) {
        self.download = None;
        self.source_record_id = None;
        self.inspecting = None;
        self.plan = None;
        self.inspect_error = None;
        self.last_result = None;
        self.selected_variant = 0;
        self.manual.clear();
    }

    /// Drops any typed credentials without changing anything else.
    pub(crate) fn discard_manual(&mut self) {
        self.manual.clear();
    }

    /// Switches the selected quality variant when no download is active.
    pub(crate) fn select_variant(&mut self, index: usize) {
        if self.download.is_some() {
            return;
        }
        if let Some(plan) = &self.plan
            && index < plan.variants.len()
        {
            if index != self.selected_variant {
                self.manual.clear();
            }
            self.selected_variant = index;
        }
    }

    fn can_start(&self) -> bool {
        !self.is_downloading()
            && self.inspecting.is_none()
            && !self.last_result.as_ref().is_some_and(|last| {
                last.variant_index == self.selected_variant && last.outcome.is_none()
            })
    }

    /// Starts downloading the currently selected variant into `output_directory`.
    pub(crate) fn start_download(
        &mut self,
        output_directory: PathBuf,
        storage: &Storage,
        proxy_addr: Option<SocketAddr>,
        context: &egui::Context,
        manager: &mut MediaManager,
    ) {
        // The typed values leave the dialog first, whatever happens next.
        let auth = self.manual.take_auth();
        if !self.can_start() {
            return;
        }
        let Some(media_plan) = self
            .selected_entry()
            .and_then(HlsVariantEntry::media)
            .filter(|media| media.can_download())
            .cloned()
        else {
            return;
        };
        let wake = super::background_task::wake(context);
        // Non-blank values that do not match the plan fail closed in the app layer.
        let started = manager.start_hls(
            media_plan,
            output_directory,
            proxy_addr,
            storage,
            wake,
            auth,
        );
        match started {
            Ok(id) => {
                let quality = self
                    .selected_entry()
                    .and_then(|entry| entry.resolution.as_deref())
                    .and_then(|resolution| resolution.split_once(['x', 'X']))
                    .and_then(|(_, height)| height.parse().ok());
                manager.set_quality(id, quality);
                self.last_result = None;
                self.download = Some(ActiveDownload {
                    variant_index: self.selected_variant,
                    id,
                });
                self.poll_download(manager);
            }
            Err(ManualStartError::Credentials(error)) => {
                // Bind the emptied inputs to the plan on screen now, so the next
                // render's origin sync keeps the rejection.
                let current = self.manual_origin();
                self.manual.follow(current);
                self.manual.reject(error);
            }
            Err(ManualStartError::Download(error)) => {
                self.last_result = Some(FinishedDownload {
                    variant_index: self.selected_variant,
                    outcome: Some(HlsDownloadOutcome::Failed(error)),
                    segment_statuses: Vec::new(),
                });
            }
        }
    }

    /// Cancels an active download without closing the dialog.
    pub(crate) fn cancel_download(&mut self, manager: &mut MediaManager) {
        self.manual.clear();
        if let Some(active) = &self.download {
            manager.cancel(active.id);
        }
    }

    /// Advances background inspection and download progress.
    pub(crate) fn poll(&mut self, context: &egui::Context, manager: &MediaManager) {
        self.poll_inspection(context);
        self.poll_download(manager);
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
                self.manual.clear();
                self.inspect_error = Some(HlsInspectFailure::WorkerDisconnected);
                self.plan = None;
                return;
            }
        };
        self.inspecting = None;
        self.manual.clear();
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

    fn poll_download(&mut self, manager: &MediaManager) {
        let Some(active) = &self.download else {
            return;
        };
        let Some(job) = manager.job(active.id) else {
            self.download = None;
            return;
        };
        if job.status.active() {
            return;
        }
        self.last_result = Some(FinishedDownload {
            variant_index: active.variant_index,
            outcome: job.hls_outcome().cloned(),
            segment_statuses: job
                .hls_progress()
                .map_or_else(Vec::new, |progress| progress.segment_statuses.clone()),
        });
        self.download = None;
    }

    fn selected_entry(&self) -> Option<&HlsVariantEntry> {
        self.plan
            .as_ref()
            .and_then(|plan| plan.variants.get(self.selected_variant))
    }

    fn segment_statuses_for_selected<'a>(
        &'a self,
        job: Option<&'a Job>,
    ) -> Option<&'a [SegmentStatus]> {
        if let Some(active) = &self.download
            && active.variant_index == self.selected_variant
        {
            return job?
                .hls_progress()
                .map(|progress| progress.segment_statuses.as_slice());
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
        &mut self,
        context: &egui::Context,
        escape_enabled: bool,
        save: &SaveControls,
        lang: Language,
        manager: &MediaManager,
    ) -> Vec<HlsAction> {
        if !self.is_open() {
            return Vec::new();
        }
        self.manual.follow(self.manual_origin());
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
            let job = self
                .download
                .as_ref()
                .and_then(|active| manager.job(active.id));
            actions.extend(self.render_body(ui, lang, job));
            ui.separator();
            self.render_manual(ui, lang);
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
        if self.download.is_some() || context.egui_wants_keyboard_input() {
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

    /// Origin the inputs apply to: the selected playlist, only while idle and downloadable.
    fn manual_origin(&self) -> Option<String> {
        if !self.can_start() {
            return None;
        }
        self.selected_entry()
            .and_then(HlsVariantEntry::media)
            .and_then(hls::manual_origin)
    }

    fn render_manual(&mut self, ui: &mut egui::Ui, lang: Language) {
        if self.manual.is_shown() {
            self.manual.show(ui, manual_scope(lang));
            return;
        }
        let plain_http = !self.is_downloading()
            && self.inspecting.is_none()
            && self
                .selected_entry()
                .and_then(HlsVariantEntry::media)
                .is_some_and(|media| {
                    media.can_download()
                        && media.missing_count > 0
                        && media.playlist.url.as_str().starts_with("http://")
                });
        if plain_http {
            let palette = Palette::of(ui);
            ui.add(
                egui::Label::new(
                    RichText::new(lang.hls().manual_https_only).color(palette.secondary),
                )
                .wrap(),
            );
        } else if self.manual.is_unavailable() {
            ManualInput::show_unavailable(ui, manual_scope(lang));
        }
    }

    fn render_body(
        &self,
        ui: &mut egui::Ui,
        lang: Language,
        job: Option<&Job>,
    ) -> Option<HlsAction> {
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
                    self.segment_statuses_for_selected(job),
                    self.is_downloading(),
                    lang,
                );
            }
            self.render_status_line(ui, entry, lang, job);
        }
        action
    }

    fn render_status_line(
        &self,
        ui: &mut egui::Ui,
        entry: &HlsVariantEntry,
        lang: Language,
        job: Option<&Job>,
    ) {
        if let Some(job) = job {
            ui.add_space(Space::XS);
            if let Some(progress) = job.hls_progress().filter(|_| job.status == Status::Running) {
                render_progress_row(ui, progress, lang);
            } else {
                ui.label(queue_label(job.status, lang));
            }
            return;
        }
        if let Some(finished) = &self.last_result
            && finished.variant_index == self.selected_variant
        {
            ui.add_space(Space::XS);
            if let Some(outcome) = &finished.outcome {
                render_outcome_line(ui, outcome, lang);
            } else {
                auth_prompt(ui, lang);
            }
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
            && self.can_start();

        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let download_resp = primary_button(ui, text.download_mp4, can_download);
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
