//! Segment section: summary line and per-segment table of the selected variant.

use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};
use http_inspector_core::hls::{MediaDownloadPlan, SegmentPlan, SegmentStatus};

use super::widgets::{header_col, paint_row_cell};
use crate::ui::i18n::{self, Language, domain};
use crate::ui::style::theme::Palette;
use crate::ui::style::tokens::{Layout, Space, TypeScale};

pub(super) fn segments_summary_text(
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

pub(super) fn render_segments_section(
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
