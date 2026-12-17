//! Download progress row and final outcome line for the DASH dialog.

use eframe::egui::{self, RichText};
use http_inspector_app::dash::{
    DashDownloadError, DashDownloadOutcome, DashDownloadPhase, DashDownloadProgress,
};
use http_inspector_app::exchange::ByteSize;

use super::super::hls_dialog::widgets::progress_row;
use crate::i18n::{self, Language, domain};
use crate::style::theme::Palette;

pub(super) fn render_progress_row(
    ui: &mut egui::Ui,
    progress: &DashDownloadProgress,
    lang: Language,
) {
    let total: usize = progress.tracks.iter().map(|track| track.total).sum();
    let completed: usize = progress.tracks.iter().map(|track| track.completed).sum();
    let fraction = if total == 0 {
        0.0
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "segment counts in a single DASH download fit comfortably in f32 precision"
        )]
        {
            (completed as f32 / total as f32).clamp(0.0, 1.0)
        }
    };
    let dash = lang.dash();
    let phase_label = match progress.phase {
        DashDownloadPhase::Downloading => dash.phase_downloading,
        DashDownloadPhase::Assembling => dash.phase_assembling,
        DashDownloadPhase::Muxing => dash.phase_muxing,
        DashDownloadPhase::Finished => dash.phase_finishing,
    };
    let detail = format!(
        "{phase_label} {completed}/{total} · {}",
        ByteSize::new(progress.downloaded_bytes),
    );
    progress_row(ui, fraction, detail);
}

pub(super) fn render_outcome_line(
    ui: &mut egui::Ui,
    outcome: &DashDownloadOutcome,
    lang: Language,
) {
    let palette = Palette::of(ui);
    match outcome {
        DashDownloadOutcome::Completed(summary) => {
            let file_name = summary
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("output.mp4");
            let text = i18n::dialogs::hls::saved_file(lang, file_name, summary.total_bytes);
            ui.add(egui::Label::new(RichText::new(text).color(palette.text)).wrap())
                .on_hover_text(summary.path.display().to_string());
        }
        DashDownloadOutcome::Cancelled => {
            ui.add(
                egui::Label::new(
                    RichText::new(lang.dash().download_cancelled).color(palette.warning),
                )
                .wrap(),
            );
        }
        DashDownloadOutcome::Failed(error) => {
            let color = match error {
                DashDownloadError::HttpStatus { status, .. } if *status < 500 => palette.warning,
                _ => palette.error,
            };
            ui.add(
                egui::Label::new(
                    RichText::new(domain::dash_download_error(lang, error)).color(color),
                )
                .wrap(),
            );
        }
    }
}
