//! Download progress row and final outcome line.

use eframe::egui::{self, RichText};
use http_inspector_app::exchange::ByteSize;
use http_inspector_app::hls::{
    HlsDownloadError, HlsDownloadOutcome, HlsDownloadPhase, HlsDownloadProgress,
};

use super::widgets::progress_row;
use crate::i18n::{self, Language, domain};
use crate::style::theme::Palette;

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
    let detail = format!(
        "{phase_label} {}/{} · {}",
        progress.completed_segments,
        progress.total_segments,
        ByteSize::new(progress.downloaded_bytes),
    );
    progress_row(ui, fraction, detail);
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
