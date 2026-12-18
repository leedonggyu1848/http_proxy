//! Segment section: track selector tabs, summary line, and per-segment table.

use eframe::egui::{self, RichText};
use http_inspector_app::dash::{DashDownloadPlan, DashSegmentRole, SegmentStatus};

use crate::dialogs::media::segments::{SegmentRow, SegmentTable};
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

/// Per-frame state passed to [`render_segments_section`].
pub(super) struct SegmentView<'a> {
    pub(super) duration_ms: Option<u64>,
    pub(super) active_track: SegmentTrack,
    pub(super) live_statuses: Option<&'a [SegmentStatus]>,
    pub(super) is_downloading: bool,
}

#[derive(Clone, Copy)]
struct PlannedCounts {
    total: usize,
    cached: usize,
    missing: usize,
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

fn segments_summary_text(
    counts: PlannedCounts,
    view: &SegmentView<'_>,
    lang: Language,
) -> Option<String> {
    if view.is_downloading {
        return None;
    }
    let Some(statuses) = view.live_statuses else {
        return Some(i18n::dialogs::dash::planned_segments_summary(
            lang,
            counts.total,
            counts.cached,
            counts.missing,
            view.duration_ms,
        ));
    };

    Some(i18n::dialogs::hls::live_segments_summary(
        lang,
        statuses.into(),
    ))
}

fn render_segments_header(
    ui: &mut egui::Ui,
    has_audio: bool,
    counts: PlannedCounts,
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
        if let Some(summary) = segments_summary_text(counts, view, lang) {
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
    let dash = lang.dash();
    let track = match (view.active_track, plan.audio.as_ref()) {
        (SegmentTrack::Audio, Some(audio)) => audio,
        _ => &plan.primary,
    };
    let counts = PlannedCounts {
        total: track.segments.len(),
        cached: track.cached_count,
        missing: track.missing_count,
    };
    let switched = render_segments_header(ui, plan.audio.is_some(), counts, view, lang);

    let table = SegmentTable {
        segments: &track.segments,
        statuses: view.live_statuses,
        segment: dash.col_segment,
        duration: dash.col_duration,
        max_rows: 6,
        max_height: Layout::DASH_SEGMENTS_HEIGHT,
    };
    ui.push_id(("dash-segments-table", track.kind), |ui| {
        table.show(
            ui,
            lang,
            |_, segment| {
                let number = match segment.role {
                    DashSegmentRole::Init => dash.init_segment.to_owned(),
                    DashSegmentRole::Media(index) => (index + 1).to_string(),
                    DashSegmentRole::Whole => "1".to_owned(),
                };
                let url = &segment.url;
                SegmentRow {
                    number,
                    name: url.last_path_segment().unwrap_or_else(|| url.path()),
                    hover: safe_url_display(url.as_str(), url.authority(), url.path()).into(),
                    duration: segment_duration(segment.duration_ms),
                    cached: segment.is_cached(),
                }
            },
            |segment, code, _| domain::dash_segment_failure(lang, track.kind, segment.role, code),
        );
    });
    switched
}

fn segment_duration(duration_ms: Option<u64>) -> String {
    let Some(ms) = duration_ms else {
        return "—".to_owned();
    };
    #[expect(
        clippy::cast_precision_loss,
        reason = "segment duration in milliseconds fits in f64 display precision"
    )]
    let seconds = ms as f64 / 1000.0;
    format!("{seconds:.1}s")
}
