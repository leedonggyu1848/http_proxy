//! Variant table: one row per playlist variant with its media state.

use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};
use http_inspector_app::hls::{HlsBlockedReason, HlsVariantEntry, VariantMediaState};

use crate::dialogs::media::widgets::header_col;
use crate::i18n::Language;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, TypeScale};
use crate::workbench::table_rows::paint_row_cell;

const ROW_LEAD: f32 = Layout::SELECTION_BAR_WIDTH + Space::S;

pub(super) fn render_variants_table(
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
