//! Segment section: summary line and per-segment table of the selected variant.

use eframe::egui::{self, RichText};
use http_inspector_app::hls::{MediaDownloadPlan, SegmentStatus};

use crate::dialogs::media::segments::{SegmentRow, SegmentTable};
use crate::i18n::{self, Language, domain};
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, TypeScale};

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

    Some(i18n::dialogs::hls::live_segments_summary(
        lang,
        statuses.into(),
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

    let table = SegmentTable {
        segments: &media.segments,
        statuses: live_statuses,
        segment: hls.col_segment,
        duration: hls.col_duration,
        max_rows: 8,
        max_height: Layout::HLS_SEGMENTS_HEIGHT,
    };
    ui.push_id("hls-segments-table", |ui| {
        table.show(
            ui,
            lang,
            |index, plan| {
                let segment = &plan.segment;
                SegmentRow {
                    number: (index + 1).to_string(),
                    name: segment
                        .url
                        .last_path_segment()
                        .unwrap_or(segment.raw_uri.as_str()),
                    hover: segment.url.as_str().into(),
                    duration: format!("{:.1}s", segment.duration_secs),
                    cached: plan.is_cached(),
                }
            },
            |_, _, message| domain::localize_hls_segment_failure(lang, message),
        );
    });
}
