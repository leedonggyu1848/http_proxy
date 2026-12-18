//! Shared widgets for manual HLS and DASH downloads.

use eframe::egui::{self, RichText};

use http_inspector_app::exchange::ByteSize;
use http_inspector_app::media::Status;

use crate::i18n::Language;
use crate::style::tokens::{Layout, Radius, StrokeWidth, ThemeTokens, TypeScale};

pub(in crate::dialogs) const fn queue_label(status: Status, lang: Language) -> &'static str {
    match status {
        Status::Paused => lang.downloads().paused,
        Status::Cancelling => lang.downloads().cancelling,
        _ => lang.hls().seg_queued,
    }
}

pub(in crate::dialogs) fn auth_prompt(ui: &mut egui::Ui, lang: Language) {
    let text = lang.downloads();
    ui.label(format!("{} · {}", text.title, text.auth));
}

pub(in crate::dialogs) fn primary_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
) -> egui::Response {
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

pub(in crate::dialogs) fn header_col(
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

pub(in crate::dialogs) fn paint_row_cell(ui: &egui::Ui, selection_bar: bool, last: bool) {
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

/// Spinner, progress bar, and one monospace detail text on a wrapping row.
pub(in crate::dialogs) fn progress_row(
    ui: &mut egui::Ui,
    phase: &str,
    completed: usize,
    total: usize,
    downloaded: u64,
) {
    let fraction = if total == 0 {
        0.0
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a segment ratio only determines the visual width of the progress bar"
        )]
        {
            (completed as f32 / total as f32).clamp(0.0, 1.0)
        }
    };
    let detail = format!(
        "{phase} {completed}/{total} · {}",
        ByteSize::new(downloaded)
    );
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
        ui.label(RichText::new(detail).monospace().size(TypeScale::STATUS));
    });
}
