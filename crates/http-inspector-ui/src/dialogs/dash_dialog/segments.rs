//! Segment section: track selector tabs, summary line, and per-segment table.

use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};
use http_inspector_app::dash::{
    DashDownloadPlan, DashSegmentPlan, DashSegmentRole, DashTrackKind, DashTrackPlan, SegmentStatus,
};

use super::super::hls_dialog::widgets::{header_col, paint_row_cell};
use crate::i18n::{self, Language, domain};
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, TypeScale};
use crate::workbench::controls;

/// Which track's planned or active segments are shown in the segment table.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SegmentTrack {
    #[default]
    Primary,
    Audio,
}

/// Formats a URL without query parameters or userinfo for screen and hover display.
#[must_use]
pub(super) fn safe_url_display(raw: &str, authority: &str, path: &str) -> String {
    let scheme = if raw.starts_with("https://") {
        "https"
    } else {
        "http"
    };
    format!("{scheme}://{authority}{path}")
}

pub(super) fn segments_summary_text(
    track: &DashTrackPlan,
    duration_ms: Option<u64>,
    live_statuses: Option<&[SegmentStatus]>,
    is_downloading: bool,
    lang: Language,
) -> Option<String> {
    if is_downloading {
        return None;
    }
    let Some(statuses) = live_statuses else {
        return Some(i18n::dialogs::dash::planned_segments_summary(
            lang,
            track.segments.len(),
            track.cached_count,
            track.missing_count,
            duration_ms,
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

/// Per-frame state passed to [`render_segments_section`].
pub(super) struct SegmentView<'a> {
    pub(super) duration_ms: Option<u64>,
    pub(super) active_track: SegmentTrack,
    pub(super) live_statuses: Option<&'a [SegmentStatus]>,
    pub(super) is_downloading: bool,
}

fn render_segments_header(
    ui: &mut egui::Ui,
    has_audio: bool,
    track: &DashTrackPlan,
    view: &SegmentView<'_>,
    lang: Language,
) -> Option<SegmentTrack> {
    let palette = Palette::of(ui);
    let dash = lang.dash();
    let mut switched = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(dash.segments)
                .size(TypeScale::PANEL_TITLE)
                .color(palette.secondary),
        );
        if has_audio {
            ui.add_space(Space::SM);
            controls::tab_list(ui, dash.segments, |ui| {
                if controls::text_tab(ui, view.active_track == SegmentTrack::Primary, dash.video)
                    .clicked()
                {
                    switched = Some(SegmentTrack::Primary);
                }
                if controls::text_tab(ui, view.active_track == SegmentTrack::Audio, dash.audio)
                    .clicked()
                {
                    switched = Some(SegmentTrack::Audio);
                }
            });
        }
        if let Some(summary) = segments_summary_text(
            track,
            view.duration_ms,
            view.live_statuses,
            view.is_downloading,
            lang,
        ) {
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
    switched
}

pub(super) fn render_segments_section(
    ui: &mut egui::Ui,
    plan: &DashDownloadPlan,
    view: &SegmentView<'_>,
    lang: Language,
) -> Option<SegmentTrack> {
    let palette = Palette::of(ui);
    let dash = lang.dash();
    let track = match (view.active_track, plan.audio.as_ref()) {
        (SegmentTrack::Audio, Some(audio)) => audio,
        _ => &plan.primary,
    };
    let switched = render_segments_header(ui, plan.audio.is_some(), track, view, lang);

    let cols = Layout::HLS_SEGMENT_COLUMNS;
    let visible_rows = u8::try_from(track.segments.len().clamp(1, 6)).unwrap_or(6);
    let needs_scroll = track.segments.len() > 6;
    let body_height =
        (f32::from(visible_rows) * Layout::TABLE_ROW_HEIGHT).min(Layout::DASH_SEGMENTS_HEIGHT);

    ui.push_id(("dash-segments-table", track.kind), |ui| {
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
                header_col(&mut header, dash.col_segment, false, Space::S, false);
                header_col(&mut header, dash.col_duration, true, Space::MD, false);
                header_col(&mut header, lang.shared().status, false, Space::S, true);
            })
            .body(|body| {
                body.rows(Layout::TABLE_ROW_HEIGHT, track.segments.len(), |mut row| {
                    let idx = row.index();
                    let Some(segment) = track.segments.get(idx) else {
                        return;
                    };
                    let live = view.live_statuses.and_then(|slice| slice.get(idx));
                    render_segment_row(&mut row, track.kind, segment, live, &palette, lang);
                });
            });
    });

    switched
}

fn render_segment_row(
    row: &mut egui_extras::TableRow<'_, '_>,
    track_kind: DashTrackKind,
    segment: &DashSegmentPlan,
    live_status: Option<&SegmentStatus>,
    palette: &Palette,
    lang: Language,
) {
    let dash = lang.dash();
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(Space::MD);
            let label = match segment.role {
                DashSegmentRole::Init => dash.init_segment.to_owned(),
                DashSegmentRole::Media(index) => (index + 1).to_string(),
            };
            ui.label(
                RichText::new(label)
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            );
        });
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.add_space(Space::S);
        let name = segment
            .url
            .last_path_segment()
            .unwrap_or_else(|| segment.url.path());
        let hover = safe_url_display(
            segment.url.as_str(),
            segment.url.authority(),
            segment.url.path(),
        );
        ui.add(egui::Label::new(RichText::new(name).monospace().size(TypeScale::DATA)).truncate())
            .on_hover_text(hover);
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(Space::MD);
            let duration = segment.duration_ms.map_or_else(
                || "—".to_owned(),
                |ms| {
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "segment duration in milliseconds fits in f64 display precision"
                    )]
                    let seconds = ms as f64 / 1000.0;
                    format!("{seconds:.1}s")
                },
            );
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
        let (label, color, tooltip) =
            segment_status_cell(track_kind, segment, live_status, palette, lang);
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
    track_kind: DashTrackKind,
    segment: &DashSegmentPlan,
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
        Some(SegmentStatus::Failed { status, .. }) => {
            let (label, color) = match status {
                Some(code) if *code >= 500 => (format!("HTTP {code}"), palette.error),
                Some(code) => (format!("HTTP {code}"), palette.warning),
                None => (hls.seg_failed.to_owned(), palette.error),
            };
            (
                label,
                color,
                Some(domain::dash_segment_failure(
                    lang,
                    track_kind,
                    segment.role,
                    *status,
                )),
            )
        }
        None => {
            if segment.is_cached() {
                (hls.seg_cached.to_owned(), palette.text, None)
            } else {
                (hls.seg_missing.to_owned(), palette.secondary, None)
            }
        }
    }
}
