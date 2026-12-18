//! Segment tables share scrolling, number alignment and status colors. The
//! caller supplies display-safe names, URLs and localized failure details.

use std::borrow::Cow;

use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder, TableRow};
use http_inspector_app::hls::SegmentStatus;

use super::widgets::header_col;
use crate::i18n::Language;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, TypeScale};
use crate::workbench::table_rows::paint_row_cell;

pub(in crate::dialogs) struct SegmentTable<'a, T> {
    pub(in crate::dialogs) segments: &'a [T],
    pub(in crate::dialogs) statuses: Option<&'a [SegmentStatus]>,
    pub(in crate::dialogs) segment: &'static str,
    pub(in crate::dialogs) duration: &'static str,
    pub(in crate::dialogs) max_rows: u8,
    pub(in crate::dialogs) max_height: f32,
}

pub(in crate::dialogs) struct SegmentRow<'a> {
    pub(in crate::dialogs) number: String,
    pub(in crate::dialogs) name: &'a str,
    pub(in crate::dialogs) hover: Cow<'a, str>,
    pub(in crate::dialogs) duration: String,
    pub(in crate::dialogs) cached: bool,
}

impl<'a, T> SegmentTable<'a, T> {
    pub(in crate::dialogs) fn show(
        &self,
        ui: &mut egui::Ui,
        lang: Language,
        describe: impl Fn(usize, &'a T) -> SegmentRow<'a>,
        failure: impl Fn(&T, Option<u16>, &str) -> String,
    ) {
        let segments = self.segments;
        let palette = Palette::of(ui);
        let cols = Layout::HLS_SEGMENT_COLUMNS;
        let visible = u8::try_from(segments.len())
            .unwrap_or(u8::MAX)
            .clamp(1, self.max_rows);
        let height = (f32::from(visible) * Layout::TABLE_ROW_HEIGHT).min(self.max_height);
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        TableBuilder::new(ui)
            .striped(false)
            .vscroll(segments.len() > usize::from(self.max_rows))
            .auto_shrink([false, false])
            .min_scrolled_height(height)
            .max_scroll_height(height)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(cols.index))
            .column(Column::remainder().at_least(cols.name_min))
            .column(Column::exact(cols.duration))
            .column(Column::exact(cols.status))
            .header(Layout::TABLE_HEADER_HEIGHT, |mut header| {
                header_col(&mut header, "#", true, Space::MD, false);
                header_col(&mut header, self.segment, false, Space::S, false);
                header_col(&mut header, self.duration, true, Space::MD, false);
                header_col(&mut header, lang.shared().status, false, Space::S, true);
            })
            .body(|body| {
                body.rows(Layout::TABLE_ROW_HEIGHT, segments.len(), |mut row| {
                    let index = row.index();
                    let Some(segment) = segments.get(index) else {
                        return;
                    };
                    let data = describe(index, segment);
                    let live = self.statuses.and_then(|slice| slice.get(index));
                    let (label, color, tooltip) =
                        segment_status_cell(data.cached, live, &palette, lang, |code, message| {
                            failure(segment, code, message)
                        });
                    data.show(&mut row, &palette, label, color, tooltip);
                });
            });
    }
}

impl SegmentRow<'_> {
    fn show(
        self,
        row: &mut TableRow<'_, '_>,
        palette: &Palette,
        label: String,
        color: egui::Color32,
        tooltip: Option<String>,
    ) {
        number_cell(row, self.number, palette);
        row.col(|ui| {
            paint_row_cell(ui, false, false);
            ui.add_space(Space::S);
            ui.add(
                egui::Label::new(RichText::new(self.name).monospace().size(TypeScale::DATA))
                    .truncate(),
            )
            .on_hover_text(self.hover.as_ref());
        });
        number_cell(row, self.duration, palette);
        row.col(|ui| {
            paint_row_cell(ui, false, true);
            ui.add_space(Space::S);
            let label = RichText::new(label)
                .monospace()
                .size(TypeScale::DATA)
                .color(color);
            let response = ui.add(egui::Label::new(label).truncate());
            if let Some(tip) = tooltip {
                response.on_hover_text(tip);
            }
        });
    }
}

fn number_cell(row: &mut TableRow<'_, '_>, text: String, palette: &Palette) {
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(Space::MD);
            ui.label(
                RichText::new(text)
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            );
        });
    });
}

fn segment_status_cell(
    cached: bool,
    live: Option<&SegmentStatus>,
    palette: &Palette,
    lang: Language,
    failure: impl FnOnce(Option<u16>, &str) -> String,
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
            (label, color, Some(failure(*status, message)))
        }
        None if cached => (hls.seg_cached.to_owned(), palette.text, None),
        None => (hls.seg_missing.to_owned(), palette.secondary, None),
    }
}
