//! Modal dialog for inspecting a captured HLS playlist and downloading MPEG-TS segments.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Key, RichText};
use egui_extras::{Column, TableBuilder};
use http_inspector_core::hls::{
    HlsBlockedReason, HlsDownloadConfig, HlsDownloadError, HlsDownloadHandle, HlsDownloadOutcome,
    HlsDownloadPhase, HlsDownloadProgress, HlsInspectError, HlsSessionPlan, HlsVariantEntry,
    MediaDownloadPlan, SegmentPlan, SegmentStatus, VariantMediaState, inspect_hls_session,
    start_hls_download,
};
use http_inspector_core::recording::BodyStore;
use http_inspector_exchange::{ByteSize, Exchange, RecordId};

use super::background_task::{BackgroundTask, TaskPoll};
use crate::ui::i18n::{self, Language, domain};
use crate::ui::style::theme::Palette;
use crate::ui::style::tokens::{Layout, Radius, Space, StrokeWidth, ThemeTokens, TypeScale};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const ROW_LEAD: f32 = Layout::SELECTION_BAR_WIDTH + Space::S;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HlsAction {
    SelectVariant(usize),
    Refresh,
    Download,
    CancelDownload,
    Close,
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
    handle: HlsDownloadHandle,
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
        body_store: Option<BodyStore>,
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
            Ok(inspect_hls_session(
                &playlist_record,
                &records,
                body_store.as_ref(),
            ))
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
        body_store: Option<BodyStore>,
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
        let config = HlsDownloadConfig::new(media_plan, output_directory, body_store)
            .with_proxy_addr(proxy_addr);
        let wake_ctx = context.clone();
        match start_hls_download(config, move || wake_ctx.request_repaint()) {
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
        lang: Language,
    ) -> Option<HlsAction> {
        if !self.is_open() {
            return None;
        }
        let mut action = self.handle_keyboard(context);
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
            if let Some(body_action) = self.render_body(ui, lang) {
                action = Some(body_action);
            }
            ui.separator();
            if let Some(footer_action) = self.render_footer(ui, lang) {
                action = Some(footer_action);
            }
        });

        let escaped = escape_enabled
            && (modal.should_close() || context.input(|input| input.key_pressed(Key::Escape)));
        action.or_else(|| escaped.then_some(HlsAction::Close))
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
            let download_resp = primary_button(ui, text.download_ts, can_download);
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

fn primary_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    let button = if enabled {
        let primary = tokens.primary_action;
        egui::Button::new(
            RichText::new(label)
                .size(TypeScale::CONTROL)
                .color(primary.text),
        )
        .fill(primary.fill)
        .stroke(egui::Stroke::new(StrokeWidth::STRUCTURAL, primary.stroke))
        .corner_radius(egui::CornerRadius::same(Radius::CONTROL))
    } else {
        egui::Button::new(RichText::new(label).size(TypeScale::CONTROL))
    };
    ui.add_enabled(enabled, button)
}

fn render_variants_table(
    ui: &mut egui::Ui,
    variants: &[HlsVariantEntry],
    selected: usize,
    locked: bool,
    lang: Language,
) -> Option<usize> {
    let palette = Palette::of(ui);
    let hls = lang.hls();
    ui.label(
        RichText::new(hls.media_playlists)
            .size(TypeScale::PANEL_TITLE)
            .color(palette.secondary),
    );

    let cols = Layout::HLS_VARIANT_COLUMNS;
    let mut clicked_row = None;
    let visible_rows = u8::try_from(variants.len().clamp(1, 4)).unwrap_or(4);
    let needs_scroll = variants.len() > 4;
    let body_height =
        (f32::from(visible_rows) * Layout::TABLE_ROW_HEIGHT).min(Layout::HLS_VARIANTS_HEIGHT);

    ui.push_id("hls-variants-table", |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        TableBuilder::new(ui)
            .striped(false)
            .vscroll(needs_scroll)
            .sense(egui::Sense::click())
            .auto_shrink([false, false])
            .min_scrolled_height(body_height)
            .max_scroll_height(body_height)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(cols.quality))
            .column(Column::exact(cols.bitrate))
            .column(Column::remainder().at_least(cols.playlist_min))
            .column(Column::exact(cols.status))
            .header(Layout::TABLE_HEADER_HEIGHT, |mut header| {
                header_col(&mut header, hls.col_quality, false, ROW_LEAD, false);
                header_col(&mut header, hls.col_bitrate, true, Space::MD, false);
                header_col(&mut header, hls.col_playlist, false, Space::S, false);
                header_col(&mut header, lang.shared().status, false, Space::S, true);
            })
            .body(|mut body| {
                body.ui_mut().style_mut().interaction.selectable_labels = false;
                body.rows(Layout::TABLE_ROW_HEIGHT, variants.len(), |mut row| {
                    let idx = row.index();
                    let Some(entry) = variants.get(idx) else {
                        return;
                    };
                    let is_selected = idx == selected;
                    row.set_selected(is_selected);
                    let cell_clicked =
                        render_variant_row(&mut row, entry, is_selected, &palette, lang);
                    if !locked && (row.response().clicked() || cell_clicked) {
                        clicked_row = Some(idx);
                    }
                });
            });
    });

    clicked_row
}

fn render_variant_row(
    row: &mut egui_extras::TableRow<'_, '_>,
    entry: &HlsVariantEntry,
    is_selected: bool,
    palette: &Palette,
    lang: Language,
) -> bool {
    let mut cell_clicked = false;
    row.col(|ui| {
        paint_row_cell(ui, is_selected, false);
        ui.add_space(ROW_LEAD);
        let resp = ui.add(
            egui::Label::new(
                RichText::new(&entry.quality_label)
                    .monospace()
                    .size(TypeScale::DATA),
            )
            .truncate()
            .sense(egui::Sense::click()),
        );
        cell_clicked |= resp.clicked();
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        cell_clicked |= ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(Space::MD);
                ui.add(
                    egui::Label::new(
                        RichText::new(&entry.bandwidth_label)
                            .monospace()
                            .size(TypeScale::DATA)
                            .color(palette.secondary),
                    )
                    .truncate()
                    .sense(egui::Sense::click()),
                )
                .clicked()
            })
            .inner;
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.add_space(Space::S);
        let resp = ui
            .add(
                egui::Label::new(
                    RichText::new(entry.playlist_url.path())
                        .monospace()
                        .size(TypeScale::DATA)
                        .color(palette.secondary),
                )
                .truncate()
                .sense(egui::Sense::click()),
            )
            .on_hover_text(entry.playlist_url.as_str());
        cell_clicked |= resp.clicked();
    });
    row.col(|ui| {
        paint_row_cell(ui, false, true);
        ui.add_space(Space::S);
        let (text, color) = variant_status_cell(entry, palette, lang);
        let resp = ui.add(
            egui::Label::new(
                RichText::new(text)
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(color),
            )
            .truncate()
            .sense(egui::Sense::click()),
        );
        cell_clicked |= resp.clicked();
    });
    cell_clicked
}

const fn variant_status_cell(
    entry: &HlsVariantEntry,
    palette: &Palette,
    lang: Language,
) -> (&'static str, egui::Color32) {
    let hls = lang.hls();
    match &entry.state {
        VariantMediaState::NotCaptured => (hls.status_not_captured, palette.secondary),
        VariantMediaState::Failed(_) => (hls.status_parse_error, palette.error),
        VariantMediaState::Ready(plan) => match &plan.blocked {
            None => (hls.status_ready, palette.text),
            Some(HlsBlockedReason::MissingChromeSegmentRequest) => {
                (hls.status_play_in_chrome, palette.secondary)
            }
            Some(HlsBlockedReason::Unsupported(_)) => (hls.status_unsupported, palette.secondary),
            Some(HlsBlockedReason::NoSegments) => (hls.status_no_segments, palette.secondary),
            Some(HlsBlockedReason::PlaylistNotCaptured) => {
                (hls.status_not_captured, palette.secondary)
            }
            Some(HlsBlockedReason::PlaylistParseFailed(_)) => {
                (hls.status_parse_error, palette.error)
            }
        },
    }
}

fn segments_summary_text(
    media: &MediaDownloadPlan,
    live_statuses: Option<&[SegmentStatus]>,
    is_downloading: bool,
    lang: Language,
) -> Option<String> {
    if is_downloading {
        return None;
    }
    let Some(statuses) = live_statuses else {
        return Some(i18n::dialogs::hls::planned_segments_summary(
            lang,
            media.segments.len(),
            media.cached_count,
            media.missing_count,
        ));
    };

    let mut cached = 0usize;
    let mut fetched = 0usize;
    let mut failed = 0usize;
    let mut cancelled = 0usize;
    let mut pending = 0usize;
    for status in statuses {
        match status {
            SegmentStatus::Cached => cached += 1,
            SegmentStatus::Done => fetched += 1,
            SegmentStatus::Failed { .. } => failed += 1,
            SegmentStatus::Cancelled => cancelled += 1,
            SegmentStatus::Queued | SegmentStatus::Downloading => pending += 1,
        }
    }

    Some(i18n::dialogs::hls::live_segments_summary(
        lang,
        i18n::dialogs::hls::LiveSegmentCounts {
            total: statuses.len(),
            cached,
            fetched,
            failed,
            cancelled,
            pending,
        },
    ))
}

fn render_segments_section(
    ui: &mut egui::Ui,
    media: &MediaDownloadPlan,
    live_statuses: Option<&[SegmentStatus]>,
    is_downloading: bool,
    lang: Language,
) {
    let palette = Palette::of(ui);
    let hls = lang.hls();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(hls.segments)
                .size(TypeScale::PANEL_TITLE)
                .color(palette.secondary),
        );
        if let Some(summary) = segments_summary_text(media, live_statuses, is_downloading, lang) {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(summary)
                        .monospace()
                        .size(TypeScale::STATUS)
                        .color(palette.secondary),
                );
            });
        }
    });

    let cols = Layout::HLS_SEGMENT_COLUMNS;
    let visible_rows = u8::try_from(media.segments.len().clamp(1, 8)).unwrap_or(8);
    let needs_scroll = media.segments.len() > 8;
    let body_height =
        (f32::from(visible_rows) * Layout::TABLE_ROW_HEIGHT).min(Layout::HLS_SEGMENTS_HEIGHT);

    ui.push_id("hls-segments-table", |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        TableBuilder::new(ui)
            .striped(false)
            .vscroll(needs_scroll)
            .auto_shrink([false, false])
            .min_scrolled_height(body_height)
            .max_scroll_height(body_height)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(cols.index))
            .column(Column::remainder().at_least(cols.name_min))
            .column(Column::exact(cols.duration))
            .column(Column::exact(cols.status))
            .header(Layout::TABLE_HEADER_HEIGHT, |mut header| {
                header_col(&mut header, "#", true, Space::MD, false);
                header_col(&mut header, hls.col_segment, false, Space::S, false);
                header_col(&mut header, hls.col_duration, true, Space::MD, false);
                header_col(&mut header, lang.shared().status, false, Space::S, true);
            })
            .body(|body| {
                body.rows(Layout::TABLE_ROW_HEIGHT, media.segments.len(), |mut row| {
                    let idx = row.index();
                    let Some(segment) = media.segments.get(idx) else {
                        return;
                    };
                    let live = live_statuses.and_then(|slice| slice.get(idx));
                    render_segment_row(&mut row, idx + 1, segment, live, &palette, lang);
                });
            });
    });
}

fn render_segment_row(
    row: &mut egui_extras::TableRow<'_, '_>,
    number: usize,
    plan: &SegmentPlan,
    live_status: Option<&SegmentStatus>,
    palette: &Palette,
    lang: Language,
) {
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(Space::MD);
            ui.label(
                RichText::new(number.to_string())
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            );
        });
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.add_space(Space::S);
        let name = plan
            .segment
            .url
            .last_path_segment()
            .unwrap_or(plan.segment.raw_uri.as_str());
        ui.add(egui::Label::new(RichText::new(name).monospace().size(TypeScale::DATA)).truncate())
            .on_hover_text(plan.segment.url.as_str());
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(Space::MD);
            let duration = format!("{:.1}s", plan.segment.duration_secs);
            ui.label(
                RichText::new(duration)
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            );
        });
    });
    row.col(|ui| {
        paint_row_cell(ui, false, true);
        ui.add_space(Space::S);
        let (label, color, tooltip) = segment_status_cell(plan, live_status, palette, lang);
        let resp = ui.add(
            egui::Label::new(
                RichText::new(label)
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(color),
            )
            .truncate(),
        );
        if let Some(tip) = tooltip {
            resp.on_hover_text(tip);
        }
    });
}

fn segment_status_cell(
    plan: &SegmentPlan,
    live: Option<&SegmentStatus>,
    palette: &Palette,
    lang: Language,
) -> (String, egui::Color32, Option<String>) {
    let hls = lang.hls();
    match live {
        Some(SegmentStatus::Cached) => (hls.seg_cached.to_owned(), palette.text, None),
        Some(SegmentStatus::Queued) => (hls.seg_queued.to_owned(), palette.secondary, None),
        Some(SegmentStatus::Downloading) => (hls.seg_downloading.to_owned(), palette.text, None),
        Some(SegmentStatus::Done) => (hls.seg_done.to_owned(), palette.text, None),
        Some(SegmentStatus::Cancelled) => (hls.seg_cancelled.to_owned(), palette.warning, None),
        Some(SegmentStatus::Failed { status, message }) => {
            let (label, color) = match status {
                Some(code) if *code >= 500 => (format!("HTTP {code}"), palette.error),
                Some(code) => (format!("HTTP {code}"), palette.warning),
                None => (hls.seg_failed.to_owned(), palette.error),
            };
            (
                label,
                color,
                Some(domain::localize_hls_segment_failure(lang, message)),
            )
        }
        None => {
            if plan.is_cached() {
                (hls.seg_cached.to_owned(), palette.text, None)
            } else {
                (hls.seg_missing.to_owned(), palette.secondary, None)
            }
        }
    }
}

fn render_progress_row(ui: &mut egui::Ui, progress: &HlsDownloadProgress, lang: Language) {
    let fraction = if progress.total_segments == 0 {
        0.0
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "segment counts in a single HLS playlist fit comfortably in f32 precision"
        )]
        {
            (progress.completed_segments as f32 / progress.total_segments as f32).clamp(0.0, 1.0)
        }
    };
    let hls = lang.hls();
    let phase_label = match progress.phase {
        HlsDownloadPhase::Downloading => hls.phase_downloading,
        HlsDownloadPhase::Merging => hls.phase_merging,
        HlsDownloadPhase::Finished => hls.phase_finishing,
    };
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    ui.horizontal_wrapped(|ui| {
        ui.spinner();
        let radius = egui::CornerRadius::same(Radius::MICRO);
        let resp = ui
            .scope(|ui| {
                ui.visuals_mut().extreme_bg_color = tokens.surfaces.chrome;
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_width(Layout::HLS_PROGRESS_WIDTH)
                        .fill(tokens.accent.primary)
                        .corner_radius(radius),
                )
            })
            .inner;
        ui.painter().rect_stroke(
            resp.rect,
            radius,
            egui::Stroke::new(StrokeWidth::STRUCTURAL, tokens.borders.control),
            egui::StrokeKind::Inside,
        );
        let detail = format!(
            "{phase_label} {}/{} · {}",
            progress.completed_segments,
            progress.total_segments,
            ByteSize::new(progress.downloaded_bytes),
        );
        ui.label(RichText::new(detail).monospace().size(TypeScale::STATUS));
    });
}

fn render_outcome_line(ui: &mut egui::Ui, outcome: &HlsDownloadOutcome, lang: Language) {
    let palette = Palette::of(ui);
    match outcome {
        HlsDownloadOutcome::Completed(summary) => {
            let file_name = summary
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("output.ts");
            let text = i18n::dialogs::hls::saved_file(lang, file_name, summary.total_bytes);
            ui.add(egui::Label::new(RichText::new(text).color(palette.text)).wrap())
                .on_hover_text(summary.path.display().to_string());
        }
        HlsDownloadOutcome::Cancelled => {
            ui.add(
                egui::Label::new(
                    RichText::new(lang.hls().download_cancelled).color(palette.warning),
                )
                .wrap(),
            );
        }
        HlsDownloadOutcome::Failed(error) => {
            let color = match error {
                HlsDownloadError::HttpStatus { status, .. } if *status < 500 => palette.warning,
                HlsDownloadError::NotReady(_) => palette.warning,
                _ => palette.error,
            };
            ui.add(
                egui::Label::new(
                    RichText::new(domain::hls_download_error(lang, error)).color(color),
                )
                .wrap(),
            );
        }
    }
}

fn header_col(
    header: &mut egui_extras::TableRow<'_, '_>,
    title: &str,
    numeric: bool,
    pad: f32,
    last: bool,
) {
    header.col(|ui| {
        paint_header_cell(ui, last);
        let secondary = ThemeTokens::for_theme(ui.ctx().theme()).text.secondary;
        let text = RichText::new(title)
            .size(TypeScale::COLUMN_HEADER)
            .color(secondary);
        if numeric {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pad > 0.0 {
                    ui.add_space(pad);
                }
                ui.label(text);
            });
        } else {
            if pad > 0.0 {
                ui.add_space(pad);
            }
            ui.label(text);
        }
    });
}

fn cell_band(ui: &egui::Ui, last: bool) -> egui::Rect {
    let mut band = ui.max_rect();
    if last {
        band.max.x = band.max.x.max(ui.clip_rect().right());
    }
    band
}

fn paint_header_cell(ui: &egui::Ui, last: bool) {
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    let band = cell_band(ui, last);
    let painter = ui.painter();
    painter.rect_filled(band, Radius::PANE, tokens.surfaces.chrome);
    painter.hline(
        band.x_range(),
        band.bottom() - 0.5,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, tokens.borders.structural),
    );
}

fn paint_row_cell(ui: &egui::Ui, selection_bar: bool, last: bool) {
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    let band = cell_band(ui, last);
    let painter = ui.painter();
    painter.hline(
        band.x_range(),
        band.bottom() - 0.5,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, tokens.borders.subtle),
    );
    if selection_bar {
        let cell = ui.max_rect();
        let bar = egui::Rect::from_min_size(
            cell.left_top(),
            egui::vec2(Layout::SELECTION_BAR_WIDTH, cell.height()),
        );
        painter.rect_filled(bar, Radius::PANE, tokens.accent.primary);
    }
}

#[cfg(test)]
mod tests;
