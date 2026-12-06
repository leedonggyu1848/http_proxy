//! Pane-height (24pt) segmented control with monospace labels and optional
//! status left ticks (D4, D15, D25).

use eframe::egui::{self, Role};

use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth, ThemeTokens, Tone, tone_color};
use crate::workbench::controls;

/// One segment inside a pane-height segmented control.
pub(super) struct SegmentItem<'a> {
    pub(super) text: &'a str,
    pub(super) tone: Option<Tone>,
}

/// Total horizontal width [`pane_segmented`] needs for `items`.
pub(super) fn segmented_width(ui: &egui::Ui, items: &[SegmentItem<'_>]) -> f32 {
    items
        .iter()
        .map(|item| {
            let text_w = ui
                .painter()
                .layout_no_wrap(item.text.to_owned(), fonts::data(), Palette::of(ui).text)
                .size()
                .x;
            let tick_w = if item.tone.is_some() {
                Layout::TICK_WIDTH + Space::XS
            } else {
                0.0
            };
            2.0f32.mul_add(Space::SM, tick_w + text_w)
        })
        .sum()
}

/// Renders a 24pt segmented control and returns the newly clicked index, if any.
pub(super) fn pane_segmented(
    ui: &mut egui::Ui,
    label: &str,
    current: usize,
    items: &[SegmentItem<'_>],
) -> Option<usize> {
    controls::tab_list(ui, label, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let palette = Palette::of(ui);
        let stroke = egui::Stroke::new(StrokeWidth::STRUCTURAL, palette.borders.control);
        let mut chosen = None;
        let mut outline: Option<egui::Rect> = None;
        let last = items.len().saturating_sub(1);

        for (index, item) in items.iter().enumerate() {
            let selected = index == current;
            let corners = segment_corners(index == 0, index == last);
            let response = paint_segment(ui, selected, item, corners);
            if index > 0 {
                ui.painter()
                    .vline(response.rect.left(), response.rect.y_range(), stroke);
            }
            outline = Some(outline.map_or(response.rect, |rect| rect.union(response.rect)));
            if response.clicked() && !selected {
                chosen = Some(index);
            }
        }
        if let Some(rect) = outline {
            ui.painter()
                .rect_stroke(rect, Radius::CONTROL, stroke, egui::StrokeKind::Inside);
        }
        chosen
    })
}

fn paint_segment(
    ui: &mut egui::Ui,
    selected: bool,
    item: &SegmentItem<'_>,
    corners: egui::CornerRadius,
) -> egui::Response {
    let palette = Palette::of(ui);
    let galley = ui
        .painter()
        .layout_no_wrap(item.text.to_owned(), fonts::data(), palette.text);
    let tick_lead = if item.tone.is_some() {
        Layout::TICK_WIDTH + Space::XS
    } else {
        0.0
    };
    let size = egui::vec2(
        2.0f32.mul_add(Space::SM, tick_lead + galley.size().x),
        Layout::PANE_BUTTON_HEIGHT,
    );
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(Role::Tab, ui.is_enabled(), selected, item.text)
    });
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.clear_toggled();
        node.set_selected(selected);
    });

    if ui.is_rect_visible(rect) {
        let tokens = ThemeTokens::for_theme(ui.ctx().theme());
        if selected {
            ui.painter()
                .rect_filled(rect, corners, palette.surfaces.selected);
            let inset = rect.shrink2(egui::vec2(Space::XS, 0.0));
            let bar = egui::Rect::from_x_y_ranges(
                inset.x_range(),
                (rect.bottom() - Layout::SELECTION_BAR_WIDTH)..=rect.bottom(),
            );
            ui.painter().rect_filled(bar, 0.0, tokens.accent.primary);
        } else if response.hovered() {
            ui.painter()
                .rect_filled(rect, corners, palette.surfaces.hover);
        }
        if let Some(tone) = item.tone {
            let tick_rect = egui::Rect::from_min_size(
                egui::pos2(
                    rect.left() + Space::SM,
                    rect.center().y - Layout::TICK_HEIGHT / 2.0,
                ),
                egui::vec2(Layout::TICK_WIDTH, Layout::TICK_HEIGHT),
            );
            ui.painter()
                .rect_filled(tick_rect, Radius::PANE, tone_color(tone, ui.ctx().theme()));
        }
        let color = if selected || response.hovered() {
            palette.text
        } else {
            palette.secondary
        };
        let text_pos = egui::pos2(
            rect.left() + Space::SM + tick_lead,
            rect.center().y - galley.size().y / 2.0,
        );
        ui.painter().galley(text_pos, galley, color);
        if response.has_focus() {
            controls::paint_focus_ring(ui, rect.shrink(StrokeWidth::FOCUS_RING));
        }
    }
    response
}

const fn segment_corners(first: bool, last: bool) -> egui::CornerRadius {
    let left = if first { Radius::CONTROL } else { 0 };
    let right = if last { Radius::CONTROL } else { 0 };
    egui::CornerRadius {
        nw: left,
        sw: left,
        ne: right,
        se: right,
    }
}
