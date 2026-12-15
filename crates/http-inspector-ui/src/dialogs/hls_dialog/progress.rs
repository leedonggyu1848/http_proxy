//! Download progress row and final outcome line.

use eframe::egui::{self, RichText};
use http_inspector_app::exchange::ByteSize;
use http_inspector_app::hls::{
    HlsDownloadError, HlsDownloadOutcome, HlsDownloadPhase, HlsDownloadProgress,
};

use crate::i18n::{self, Language, domain};
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Radius, StrokeWidth, ThemeTokens, TypeScale};

pub(super) fn render_progress_row(
    ui: &mut egui::Ui,
    progress: &HlsDownloadProgress,
    lang: Language,
) {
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
        HlsDownloadPhase::Converting => hls.phase_converting,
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

pub(super) fn render_outcome_line(ui: &mut egui::Ui, outcome: &HlsDownloadOutcome, lang: Language) {
    let palette = Palette::of(ui);
    match outcome {
        HlsDownloadOutcome::Completed(summary) => {
            let file_name = summary
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("output.mp4");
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
