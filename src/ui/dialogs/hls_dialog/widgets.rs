//! Shared HLS dialog widgets: the primary button and table cell painting.

use eframe::egui::{self, RichText};

use crate::ui::style::tokens::{Layout, Radius, StrokeWidth, ThemeTokens, TypeScale};

pub(super) fn primary_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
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

pub(super) fn header_col(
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

pub(super) fn paint_row_cell(ui: &egui::Ui, selection_bar: bool, last: bool) {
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
