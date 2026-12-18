//! Row navigation and painting shared by the workbench tables.

use eframe::egui::{self, Key, Modifiers};

use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Radius, StrokeWidth, ThemeTokens};

#[derive(Clone, Copy)]
pub(crate) struct ColumnSpan {
    pub(crate) left: f32,
    pub(crate) right: f32,
}

impl ColumnSpan {
    pub(crate) const fn width(self) -> f32 {
        self.right - self.left
    }
}

pub(crate) struct CellStyle {
    pub(crate) font: egui::FontId,
    pub(crate) color: egui::Color32,
}

/// Scrolls just far enough to expose a selected row.
pub(crate) fn target_scroll_offset(
    ctx: &egui::Context,
    scroll_id: egui::Id,
    index: usize,
    viewport_height: f32,
) -> Option<f32> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "table rows are capped at 20,000, exact in f32"
    )]
    let row_top = index as f32 * Layout::TABLE_ROW_HEIGHT;
    let row_bottom = row_top + Layout::TABLE_ROW_HEIGHT;
    let current =
        egui::scroll_area::State::load(ctx, scroll_id).map_or(0.0, |s| s.clamped_offset().y);
    if row_top < current {
        Some(row_top)
    } else if row_bottom > current + viewport_height {
        Some((row_bottom - viewport_height).max(0.0))
    } else {
        None
    }
}

/// Horizontal extent of a cell including half the column gap on each side,
/// so that neighboring bands join. The last band reaches the right edge.
fn cell_band(ui: &egui::Ui, last: bool) -> egui::Rect {
    let mut band = ui
        .max_rect()
        .expand2(egui::vec2(0.5 * ui.spacing().item_spacing.x, 0.0));
    if last {
        band.max.x = band.max.x.max(ui.clip_rect().right());
    }
    band
}

/// Header background on the chrome surface with the structural line below.
pub(crate) fn paint_header_cell(ui: &egui::Ui, last: bool) {
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    let band = cell_band(ui, last);
    let painter = ui.painter();
    painter.rect_filled(band, Radius::PANE, tokens.surfaces.chrome);
    painter.hline(
        band.x_range(),
        band.bottom() - StrokeWidth::STRUCTURAL / 2.0,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, tokens.borders.structural),
    );
}

/// The subtle line under a row and, in the first cell of the selected row,
/// the selection bar at its left edge.
pub(crate) fn paint_row_cell(ui: &egui::Ui, selection_bar: bool, last: bool) {
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    let band = cell_band(ui, last);
    let painter = ui.painter();
    painter.hline(
        band.x_range(),
        band.bottom() - StrokeWidth::STRUCTURAL / 2.0,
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

pub(crate) fn paint_row_background(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    selected: bool,
) {
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    let palette = Palette::of(ui);
    let painter = ui.painter();

    if selected {
        painter.rect_filled(rect, Radius::PANE, palette.surfaces.selected);
        let bar = egui::Rect::from_min_size(
            rect.left_top(),
            egui::vec2(Layout::SELECTION_BAR_WIDTH, rect.height()),
        );
        painter.rect_filled(bar, Radius::PANE, tokens.accent.primary);
    } else if response.hovered() {
        painter.rect_filled(rect, Radius::PANE, palette.surfaces.hover);
    }

    painter.hline(
        rect.x_range(),
        rect.bottom() - StrokeWidth::STRUCTURAL / 2.0,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, palette.borders.subtle),
    );

    if response.has_focus() {
        painter.rect_stroke(
            rect.shrink(StrokeWidth::FOCUS_RING / 2.0),
            Radius::PANE,
            egui::Stroke::new(StrokeWidth::FOCUS_RING, tokens.accent.secondary),
            egui::StrokeKind::Inside,
        );
    }
}

pub(crate) fn cell_clip(row_rect: egui::Rect, span: ColumnSpan) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(row_rect.left() + span.left, row_rect.top()),
        egui::pos2(row_rect.left() + span.right, row_rect.bottom()),
    )
}

fn layout_cell(
    ui: &egui::Ui,
    span: ColumnSpan,
    text: &str,
    style: &CellStyle,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(style.font.clone(), style.color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(span.width().max(1.0));
    ui.painter().layout_job(job)
}

pub(crate) fn paint_left(
    ui: &egui::Ui,
    row_rect: egui::Rect,
    span: ColumnSpan,
    text: &str,
    style: &CellStyle,
) -> bool {
    let galley = layout_cell(ui, span, text, style);
    let elided = galley.elided;
    let pos = egui::pos2(
        row_rect.left() + span.left,
        row_rect.center().y - galley.size().y / 2.0,
    );
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(cell_clip(row_rect, span)))
        .galley(pos, galley, style.color);
    elided
}

pub(crate) fn paint_right(
    ui: &egui::Ui,
    row_rect: egui::Rect,
    span: ColumnSpan,
    text: &str,
    style: &CellStyle,
) {
    let galley = layout_cell(ui, span, text, style);
    let pos = egui::pos2(
        row_rect.left() + span.right - galley.size().x,
        row_rect.center().y - galley.size().y / 2.0,
    );
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(cell_clip(row_rect, span)))
        .galley(pos, galley, style.color);
}

#[cfg(test)]
pub(crate) fn has_visible_text(output: &egui::FullOutput, expected: &str) -> bool {
    fn in_shape(shape: &egui::Shape, clip: egui::Rect, expected: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => {
                text.galley.text().contains(expected)
                    && text.visual_bounding_rect().intersect(clip).is_positive()
            }
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| in_shape(shape, clip, expected)),
            _ => false,
        }
    }

    output
        .shapes
        .iter()
        .any(|shape| in_shape(&shape.shape, shape.clip_rect, expected))
}

pub(crate) fn move_selection(
    key: Key,
    current: Option<usize>,
    len: usize,
    page: usize,
) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let index = match key {
        Key::ArrowUp => current.map_or(last, |index| index.saturating_sub(1)),
        Key::ArrowDown => current.map_or(0, |index| index.saturating_add(1)),
        Key::Home => 0,
        Key::End => last,
        Key::PageUp => current.map_or(last, |index| index.saturating_sub(page)),
        Key::PageDown => current.map_or(0, |index| index.saturating_add(page)),
        _ => return None,
    };
    Some(index.min(last))
}

/// Consumes navigation keys after the caller has established keyboard ownership.
/// The caller handles any other unmodified key it owns, such as Escape.
pub(crate) fn take_selection_keys(
    ui: &egui::Ui,
    current: Option<usize>,
    len: usize,
    page: usize,
    mut take_other: impl FnMut(Key) -> bool,
) -> Option<usize> {
    let mut selected = current;
    let mut moved_with_arrow = false;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers: Modifiers::NONE,
                ..
            } = *event
            {
                if let Some(index) = move_selection(key, selected, len, page) {
                    selected = Some(index);
                    moved_with_arrow |= matches!(key, Key::ArrowUp | Key::ArrowDown);
                    return false;
                }
                return !take_other(key);
            }
            true
        });
    });
    if moved_with_arrow {
        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    }
    selected.filter(|&index| Some(index) != current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_stays_within_rows_and_steps_by_page() {
        assert_eq!(move_selection(Key::ArrowDown, None, 0, 3), None);
        assert_eq!(move_selection(Key::End, None, 0, 3), None);
        assert_eq!(move_selection(Key::ArrowDown, None, 8, 3), Some(0));
        assert_eq!(move_selection(Key::ArrowUp, None, 8, 3), Some(7));
        assert_eq!(move_selection(Key::PageDown, None, 8, 3), Some(0));
        assert_eq!(move_selection(Key::PageUp, None, 8, 3), Some(7));
        assert_eq!(move_selection(Key::ArrowUp, Some(0), 8, 3), Some(0));
        assert_eq!(move_selection(Key::ArrowDown, Some(7), 8, 3), Some(7));
        assert_eq!(move_selection(Key::Home, Some(5), 8, 3), Some(0));
        assert_eq!(move_selection(Key::End, Some(0), 8, 3), Some(7));
        assert_eq!(move_selection(Key::PageUp, Some(5), 8, 3), Some(2));
        assert_eq!(move_selection(Key::PageUp, Some(2), 8, 3), Some(0));
        assert_eq!(move_selection(Key::PageDown, Some(3), 8, 3), Some(6));
        assert_eq!(move_selection(Key::PageDown, Some(6), 8, 3), Some(7));
        assert_eq!(move_selection(Key::Enter, Some(0), 8, 3), None);
        assert_eq!(move_selection(Key::Escape, Some(0), 8, 3), None);
    }
}
