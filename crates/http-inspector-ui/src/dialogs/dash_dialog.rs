//! Modal dialog for inspecting a captured static MPEG-DASH MPD and downloading
//! selected video and audio representations into a local MP4 file.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Key, RichText};
use http_inspector_app::dash::{
    self, DashDownloadOutcome, DashDownloadPlan, DashInspectError, DashSelection,
    DashSelectionError, DashSessionPlan, DashStartError, DashTrackKind, SegmentStatus,
};
use http_inspector_app::exchange::{Exchange, RecordId};
use http_inspector_app::media::{Job, JobId, MediaManager, Status};
use http_inspector_app::storage::Storage;

use super::background_task::{BackgroundTask, TaskPoll};
use super::hls_dialog::widgets::{auth_prompt, primary_button, queue_label};
use super::manual_auth::{ManualInput, ManualScope};
use super::save::{SaveControls, SaveMenuAction};
use crate::i18n::{Language, domain};
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, TypeScale};

const POLL_INTERVAL: Duration = Duration::from_millis(100);

mod progress;
mod segments;
mod tracks;

use progress::{render_outcome_line, render_progress_row};
use segments::{SegmentTrack, SegmentView, render_segments_section, safe_url_display};
use tracks::{render_audio_table, render_video_table};

const fn manual_scope(lang: Language) -> ManualScope {
    ManualScope {
        id: "dash",
        invalid: lang.dash().manual_invalid,
        unavailable: lang.dash().manual_unavailable,
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum DashAction {
    SelectPrimary(usize),
    SelectAudio(Option<usize>),
    Refresh,
    Download,
    CancelDownload,
    Close,
    SaveMenu(SaveMenuAction),
}

enum DashInspectFailure {
    Inspect(DashInspectError),
    WorkerDisconnected,
    Io(io::Error),
}

impl DashInspectFailure {
    fn localized(&self, lang: Language) -> String {
        match self {
            Self::Inspect(error) => domain::dash_inspect_error(lang, error).to_owned(),
            Self::WorkerDisconnected => lang.dash().worker_disconnected.to_owned(),
            Self::Io(error) => error.to_string(),
        }
    }
}

struct InspectedDash {
    session: DashSessionPlan,
    selection: DashSelection,
    plan: Result<DashDownloadPlan, DashSelectionError>,
}

struct ActiveDownload {
    selection: DashSelection,
    id: JobId,
}

struct FinishedDownload {
    selection: DashSelection,
    // Busy jobs with manual credentials need a fresh submission in Downloads.
    outcome: Option<DashDownloadOutcome>,
    track_statuses: Vec<Vec<SegmentStatus>>,
}

#[derive(Default)]
pub(crate) struct DashDialog {
    source_record_id: Option<RecordId>,
    inspecting: Option<BackgroundTask<Result<InspectedDash, DashInspectError>>>,
    session: Option<DashSessionPlan>,
    selection: Option<DashSelection>,
    plan: Option<DashDownloadPlan>,
    inspect_error: Option<DashInspectFailure>,
    selection_error: Option<DashSelectionError>,
    segment_track: SegmentTrack,
    download: Option<ActiveDownload>,
    last_result: Option<FinishedDownload>,
    manual: ManualInput,
}

impl DashDialog {
    pub(crate) const fn is_open(&self) -> bool {
        self.source_record_id.is_some()
    }

    pub(crate) const fn source_record_id(&self) -> Option<RecordId> {
        self.source_record_id
    }

    pub(crate) const fn is_downloading(&self) -> bool {
        self.download.is_some()
    }

    /// Starts background inspection of `manifest_record` against the current session `records`.
    pub(crate) fn open(
        &mut self,
        manifest_record: Exchange,
        records: Vec<Exchange>,
        storage: Storage,
        context: &egui::Context,
    ) {
        let same_record = self.source_record_id == Some(manifest_record.id());
        let previous_selection = if same_record { self.selection } else { None };
        self.source_record_id = Some(manifest_record.id());
        self.inspect_error = None;
        self.selection_error = None;
        self.manual.clear();
        if !same_record {
            self.session = None;
            self.selection = None;
            self.plan = None;
            self.download = None;
            self.last_result = None;
            self.segment_track = SegmentTrack::Primary;
        } else if !self.is_downloading() {
            self.last_result = None;
        }
        let task = BackgroundTask::start("dash-inspect", context, move || {
            let result = dash::inspect_captured(&manifest_record, &storage).map(|session| {
                let selection = previous_selection
                    .filter(|&sel| session.manifest.validate_selection(sel).is_ok())
                    .unwrap_or(session.default_selection);
                let plan = dash::build_plan(&session, selection, &records, &storage);
                InspectedDash {
                    session,
                    selection,
                    plan,
                }
            });
            Ok(result)
        });
        self.inspecting = Some(task);
    }

    /// Detach the dialog. The download remains available in Downloads.
    pub(crate) fn close(&mut self) {
        self.download = None;
        self.source_record_id = None;
        self.inspecting = None;
        self.session = None;
        self.selection = None;
        self.plan = None;
        self.inspect_error = None;
        self.selection_error = None;
        self.segment_track = SegmentTrack::Primary;
        self.last_result = None;
        self.manual.clear();
    }

    /// Drops any typed credentials without changing anything else.
    pub(crate) fn discard_manual(&mut self) {
        self.manual.clear();
    }

    /// Switches the selected video/muxed representation when idle.
    pub(crate) fn select_primary(&mut self, index: usize, records: &[Exchange], storage: &Storage) {
        if self.download.is_some() || self.inspecting.is_some() {
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(rep) = session.manifest.representations.get(index) else {
            return;
        };
        if rep.kind == DashTrackKind::Audio {
            return;
        }
        let previous = self.selection.unwrap_or(session.default_selection);
        let prev_muxed = session
            .manifest
            .representations
            .get(previous.primary)
            .is_some_and(|r| r.kind == DashTrackKind::Muxed);
        let audio = if rep.kind == DashTrackKind::Muxed {
            None
        } else if prev_muxed && previous.audio.is_none() {
            session.default_selection.audio
        } else {
            previous.audio
        };
        self.apply_selection(
            DashSelection {
                primary: index,
                audio,
            },
            records,
            storage,
        );
    }

    /// Switches the selected audio representation (or `None` for video-only) when idle.
    pub(crate) fn select_audio(
        &mut self,
        audio: Option<usize>,
        records: &[Exchange],
        storage: &Storage,
    ) {
        if self.download.is_some() || self.inspecting.is_some() {
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let current = self.selection.unwrap_or(session.default_selection);
        let primary_muxed = session
            .manifest
            .representations
            .get(current.primary)
            .is_some_and(|r| r.kind == DashTrackKind::Muxed);
        if primary_muxed {
            return;
        }
        if let Some(audio_idx) = audio
            && session
                .manifest
                .representations
                .get(audio_idx)
                .is_none_or(|r| r.kind != DashTrackKind::Audio)
        {
            return;
        }
        self.apply_selection(
            DashSelection {
                primary: current.primary,
                audio,
            },
            records,
            storage,
        );
    }

    fn apply_selection(&mut self, next: DashSelection, records: &[Exchange], storage: &Storage) {
        if self.selection == Some(next) {
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        self.manual.clear();
        self.selection = Some(next);
        match dash::build_plan(session, next, records, storage) {
            Ok(plan) => {
                if plan.audio.is_none() {
                    self.segment_track = SegmentTrack::Primary;
                }
                self.plan = Some(plan);
                self.selection_error = None;
            }
            Err(error) => {
                self.plan = None;
                self.selection_error = Some(error);
            }
        }
    }

    fn can_start(&self) -> bool {
        !self.is_downloading()
            && self.inspecting.is_none()
            && !self.last_result.as_ref().is_some_and(|last| {
                Some(last.selection) == self.selection && last.outcome.is_none()
            })
    }

    /// Starts downloading the currently planned representations into `output_directory`.
    pub(crate) fn start_download(
        &mut self,
        output_directory: PathBuf,
        storage: &Storage,
        proxy_addr: Option<SocketAddr>,
        context: &egui::Context,
        manager: &mut MediaManager,
    ) {
        // Typed credentials leave the dialog first, regardless of what happens next.
        let auth = self.manual.take_auth();
        if !self.can_start() {
            return;
        }
        let Some(plan) = self
            .plan
            .as_ref()
            .filter(|plan| is_plan_ready(plan))
            .cloned()
        else {
            return;
        };
        let Some(selection) = self.selection else {
            return;
        };
        let wake = super::background_task::wake(context);
        let started = manager.start_dash(plan, output_directory, proxy_addr, storage, wake, auth);
        match started {
            Ok(id) => {
                let quality = self
                    .session
                    .as_ref()
                    .and_then(|session| session.manifest.representations.get(selection.primary))
                    .and_then(|representation| representation.height);
                manager.set_quality(id, quality);
                self.last_result = None;
                self.download = Some(ActiveDownload { selection, id });
                self.poll_download(manager);
            }
            Err(DashStartError::Credentials(error)) => {
                let current = self.manual_origin();
                self.manual.follow(current);
                self.manual.reject(error);
            }
            Err(DashStartError::Download(error)) => {
                self.last_result = Some(FinishedDownload {
                    selection,
                    outcome: Some(DashDownloadOutcome::Failed(error)),
                    track_statuses: Vec::new(),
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
                self.inspect_error = Some(DashInspectFailure::WorkerDisconnected);
                self.session = None;
                self.selection = None;
                self.plan = None;
                return;
            }
        };
        self.inspecting = None;
        self.manual.clear();
        match result {
            Ok(Ok(inspected)) => {
                self.session = Some(inspected.session);
                self.selection = Some(inspected.selection);
                match inspected.plan {
                    Ok(plan) => {
                        if plan.audio.is_none() {
                            self.segment_track = SegmentTrack::Primary;
                        }
                        self.plan = Some(plan);
                        self.selection_error = None;
                    }
                    Err(error) => {
                        self.plan = None;
                        self.selection_error = Some(error);
                    }
                }
                self.inspect_error = None;
                if !self.is_downloading() {
                    self.last_result = None;
                }
            }
            Ok(Err(error)) => {
                self.inspect_error = Some(DashInspectFailure::Inspect(error));
                self.session = None;
                self.selection = None;
                self.plan = None;
                self.selection_error = None;
            }
            Err(error) => {
                self.inspect_error = Some(DashInspectFailure::Io(error));
                self.session = None;
                self.selection = None;
                self.plan = None;
                self.selection_error = None;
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
            selection: active.selection,
            outcome: job.dash_outcome().cloned(),
            track_statuses: job.dash_progress().map_or_else(Vec::new, |progress| {
                progress
                    .tracks
                    .iter()
                    .map(|track| track.statuses.clone())
                    .collect()
            }),
        });
        self.download = None;
    }

    fn segment_statuses_for_track<'a>(
        &'a self,
        track: SegmentTrack,
        job: Option<&'a Job>,
    ) -> Option<&'a [SegmentStatus]> {
        let idx = match track {
            SegmentTrack::Primary => 0,
            SegmentTrack::Audio => 1,
        };
        if let Some(active) = &self.download
            && self.selection == Some(active.selection)
        {
            return job?
                .dash_progress()?
                .tracks
                .get(idx)
                .map(|t| t.statuses.as_slice());
        }
        if let Some(finished) = &self.last_result
            && self.selection == Some(finished.selection)
        {
            return finished
                .track_statuses
                .get(idx)
                .filter(|statuses| !statuses.is_empty())
                .map(Vec::as_slice);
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
    ) -> Vec<DashAction> {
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

        let modal = egui::Modal::new(egui::Id::unique("dash-media-dialog")).show(context, |ui| {
            ui.set_width(width);
            ui.set_max_height(max_height);
            ui.spacing_mut().item_spacing.y = Space::SM;

            ui.heading(lang.dash().heading);
            if let Some(session) = &self.session {
                let palette = Palette::of(ui);
                let safe_url = safe_url_display(
                    session.source_url.as_str(),
                    session.source_url.authority(),
                    session.source_url.path(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(&safe_url)
                            .monospace()
                            .size(TypeScale::STATUS)
                            .color(palette.secondary),
                    )
                    .truncate(),
                )
                .on_hover_text(safe_url);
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
                    save.directory_field(ui, lang, "dash-download-directory")
                        .into_iter()
                        .map(DashAction::SaveMenu),
                );
            }
            if let Some(footer_action) = self.render_footer(ui, lang) {
                actions.push(footer_action);
            }
        });

        let escaped = escape_enabled
            && (modal.should_close() || context.input(|input| input.key_pressed(Key::Escape)));
        if escaped {
            actions.push(DashAction::Close);
        }
        actions
    }

    fn handle_keyboard(&self, context: &egui::Context) -> Option<DashAction> {
        if self.download.is_some()
            || self.inspecting.is_some()
            || context.egui_wants_keyboard_input()
        {
            return None;
        }
        let session = self.session.as_ref()?;
        let selection = self.selection?;
        let primaries: Vec<usize> = session
            .manifest
            .primary_candidates()
            .map(|(index, _)| index)
            .collect();
        if primaries.len() < 2 {
            return None;
        }
        let position = primaries
            .iter()
            .position(|&index| index == selection.primary)?;
        let last = primaries.len().saturating_sub(1);
        context.input(|input| {
            if input.key_pressed(Key::ArrowUp) && position > 0 {
                primaries
                    .get(position - 1)
                    .copied()
                    .map(DashAction::SelectPrimary)
            } else if input.key_pressed(Key::ArrowDown) && position < last {
                primaries
                    .get(position + 1)
                    .copied()
                    .map(DashAction::SelectPrimary)
            } else {
                None
            }
        })
    }

    /// Origin the inputs apply to: the selected manifest's HTTPS origin while idle and downloadable.
    fn manual_origin(&self) -> Option<String> {
        if !self.can_start() {
            return None;
        }
        self.plan
            .as_ref()
            .filter(|plan| is_plan_ready(plan))
            .and_then(dash::manual_origin)
    }

    fn render_manual(&mut self, ui: &mut egui::Ui, lang: Language) {
        if self.manual.is_shown() {
            self.manual.show(ui, manual_scope(lang));
            return;
        }
        let plain_http = !self.is_downloading()
            && self.inspecting.is_none()
            && self.plan.as_ref().is_some_and(|plan| {
                is_plan_ready(plan)
                    && plan.missing_count > 0
                    && plan.manifest_url.as_str().starts_with("http://")
            });
        if plain_http {
            let palette = Palette::of(ui);
            ui.add(
                egui::Label::new(
                    RichText::new(lang.dash().manual_https_only).color(palette.secondary),
                )
                .wrap(),
            );
        } else if self.manual.is_unavailable() {
            ManualInput::show_unavailable(ui, manual_scope(lang));
        }
    }

    fn render_body(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        job: Option<&Job>,
    ) -> Vec<DashAction> {
        if self.inspecting.is_some() && self.session.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(lang.dash().inspecting_manifest);
            });
            return Vec::new();
        }
        if let Some(error) = &self.inspect_error {
            let palette = Palette::of(ui);
            ui.add(
                egui::Label::new(RichText::new(error.localized(lang)).color(palette.error)).wrap(),
            );
            return Vec::new();
        }
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        let selection = self.selection.unwrap_or(session.default_selection);
        let locked = self.is_downloading() || self.inspecting.is_some();
        let mut actions = Vec::new();

        if let Some(primary) =
            render_video_table(ui, &session.manifest, selection.primary, locked, lang)
        {
            actions.push(DashAction::SelectPrimary(primary));
        }
        let primary_muxed = session
            .manifest
            .representations
            .get(selection.primary)
            .is_some_and(|rep| rep.kind == DashTrackKind::Muxed);
        if !primary_muxed {
            ui.add_space(Space::XS);
            if let Some(audio) =
                render_audio_table(ui, &session.manifest, selection.audio, locked, lang)
            {
                actions.push(DashAction::SelectAudio(audio.as_option()));
            }
        }
        if let Some(plan) = &self.plan {
            ui.add_space(Space::XS);
            let view = SegmentView {
                duration_ms: session.manifest.duration_ms,
                active_track: self.segment_track,
                live_statuses: self.segment_statuses_for_track(self.segment_track, job),
                is_downloading: self.is_downloading(),
            };
            if let Some(switched) = render_segments_section(ui, plan, &view, lang) {
                self.segment_track = switched;
            }
        }
        self.render_status_line(ui, lang, job);
        actions
    }

    fn render_status_line(&self, ui: &mut egui::Ui, lang: Language, job: Option<&Job>) {
        if let Some(job) = job {
            ui.add_space(Space::XS);
            if let Some(progress) = job
                .dash_progress()
                .filter(|_| job.status == Status::Running)
            {
                render_progress_row(ui, progress, lang);
            } else {
                ui.label(queue_label(job.status, lang));
            }
            return;
        }
        if let Some(finished) = &self.last_result
            && self.selection == Some(finished.selection)
        {
            ui.add_space(Space::XS);
            if let Some(outcome) = &finished.outcome {
                render_outcome_line(ui, outcome, lang);
            } else {
                auth_prompt(ui, lang);
            }
            return;
        }
        if let Some(error) = self.selection_error {
            ui.add_space(Space::XS);
            let palette = Palette::of(ui);
            ui.add(
                egui::Label::new(
                    RichText::new(domain::dash_selection_error(lang, error)).color(palette.warning),
                )
                .wrap(),
            );
        }
    }

    fn render_footer(&self, ui: &mut egui::Ui, lang: Language) -> Option<DashAction> {
        let text = lang.dash();
        let can_download = self.plan.as_ref().is_some_and(is_plan_ready) && self.can_start();

        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let download_resp = primary_button(ui, text.download_mp4, can_download);
            if download_resp.clicked() {
                action = Some(DashAction::Download);
            }
            if self.is_downloading() {
                if ui.button(lang.shared().cancel).clicked() {
                    action = Some(DashAction::CancelDownload);
                }
            } else if ui
                .add_enabled(self.inspecting.is_none(), egui::Button::new(text.refresh))
                .clicked()
            {
                action = Some(DashAction::Refresh);
            }
            if ui.button(text.close).clicked() {
                action = Some(DashAction::Close);
            }
        });
        action
    }
}

fn is_plan_ready(plan: &DashDownloadPlan) -> bool {
    !plan.primary.segments.is_empty()
        && plan
            .audio
            .as_ref()
            .is_none_or(|audio| !audio.segments.is_empty())
}

#[cfg(test)]
mod tests;
