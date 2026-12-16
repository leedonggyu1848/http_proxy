//! Draws a terminal screen as a grid of monospace cells.
//!
//! Text keeps the workbench palette (D6, D8): the default color is
//! `text.primary`, ANSI red and yellow become `status.error` and
//! `status.warn`, dim text is `text.secondary`, and other colors are drawn
//! in the default color. Inverse video and non-default backgrounds stay
//! visible so full-screen programs can still mark their selection.

use eframe::egui;
use http_inspector_app::host::{Cell, Color, Screen, TerminalSize};

use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::StrokeWidth;

/// The size of one character cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CellMetrics {
    width: f32,
    height: f32,
}

impl CellMetrics {
    /// Cells of the data font in `ui`.
    pub(crate) fn of(ui: &egui::Ui) -> Self {
        let font = fonts::data();
        ui.fonts_mut(|fonts| Self {
            width: fonts.glyph_width(&font, 'M'),
            height: fonts.row_height(&font),
        })
    }

    /// The rows and columns that fit in `size`.
    pub(crate) fn grid(self, size: egui::Vec2) -> TerminalSize {
        TerminalSize::new(cells(size.y, self.height), cells(size.x, self.width))
    }

    pub(crate) const fn line_height(self) -> f32 {
        self.height
    }

    fn origin(self, rect: egui::Rect, row: u16, col: u16) -> egui::Pos2 {
        rect.min + egui::vec2(f32::from(col) * self.width, f32::from(row) * self.height)
    }

    fn rect(self, rect: egui::Rect, row: u16, col: u16, cols: u16) -> egui::Rect {
        egui::Rect::from_min_size(
            self.origin(rect, row, col),
            egui::vec2(f32::from(cols) * self.width, self.height),
        )
    }
}

/// Whole cells of `cell` that fit in `length`, within `u16`.
fn cells(length: f32, cell: f32) -> u16 {
    if cell <= 0.0 || !length.is_finite() {
        return 1;
    }
    let count = (length / cell).floor().clamp(1.0, f32::from(u16::MAX));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 1..=u16::MAX above"
    )]
    let count = count as u16;
    count
}

/// How a run of cells is drawn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Style {
    text: egui::Color32,
    fill: Option<egui::Color32>,
}

/// Paints `screen` into `rect`. The cursor is a filled block while
/// `focused` and an outline otherwise.
pub(crate) fn paint(
    ui: &egui::Ui,
    rect: egui::Rect,
    screen: &Screen,
    metrics: CellMetrics,
    focused: bool,
) {
    let canvas = Canvas {
        ui,
        rect,
        metrics,
        palette: Palette::of(ui),
    };
    let (rows, cols) = screen.size();
    for row in 0..rows.get() {
        canvas.row(screen, row, cols.get());
    }
    if !screen.hide_cursor() && screen.scrollback() == 0 {
        canvas.cursor(screen, focused);
    }
}

/// The cell grid of one frame.
struct Canvas<'a> {
    ui: &'a egui::Ui,
    rect: egui::Rect,
    metrics: CellMetrics,
    palette: Palette,
}

impl Canvas<'_> {
    fn fill(&self, row: u16, col: u16, cols: u16, color: egui::Color32) {
        self.ui
            .painter()
            .rect_filled(self.metrics.rect(self.rect, row, col, cols), 0.0, color);
    }

    fn text(&self, row: u16, col: u16, text: &str, color: egui::Color32) {
        let font = fonts::data();
        if matches!(text, "✔" | "✘" | "✓" | "✗")
            && !self.ui.fonts_mut(|fonts| fonts.has_glyphs(&font, text))
        {
            self.draw_mark(row, col, text, color);
            return;
        }
        self.ui.painter().text(
            self.metrics.origin(self.rect, row, col),
            egui::Align2::LEFT_TOP,
            text,
            font,
            color,
        );
    }

    fn draw_mark(&self, row: u16, col: u16, text: &str, color: egui::Color32) {
        let width = if matches!(text, "✔" | "✘") {
            StrokeWidth::ICON
        } else {
            StrokeWidth::STRUCTURAL
        };
        let stroke = egui::Stroke::new(width, color);
        let cell = self.metrics.rect(self.rect, row, col, 1);
        let side = cell.width().min(cell.height()) - width;
        let square = egui::Rect::from_center_size(cell.center(), egui::Vec2::splat(side));
        let painter = self.ui.painter();
        if matches!(text, "✔" | "✓") {
            let bend = square.left_bottom() + egui::vec2(side / 3.0, 0.0);
            painter.line_segment([square.left_center(), bend], stroke);
            painter.line_segment([bend, square.right_top()], stroke);
        } else {
            painter.line_segment([square.left_top(), square.right_bottom()], stroke);
            painter.line_segment([square.left_bottom(), square.right_top()], stroke);
        }
    }

    /// A run of cells in one style starting at `col`.
    fn run(&self, row: u16, col: u16, run: &str, style: Style) {
        if let Some(fill) = style.fill {
            let cols = u16::try_from(run.chars().count()).unwrap_or(u16::MAX);
            self.fill(row, col, cols, fill);
        }
        let text = run.trim_end();
        if !text.is_empty() {
            self.text(row, col, text, style.text);
        }
    }

    /// Paints one row as runs of same-style ASCII cells; other characters
    /// are placed one by one at their own column so wide glyphs keep the
    /// grid.
    fn row(&self, screen: &Screen, row: u16, cols: u16) {
        let mut run = String::new();
        let mut run_start = 0;
        let mut run_style: Option<Style> = None;
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                break;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let style = style(cell, &self.palette);
            let contents = cell.contents();
            if contents.len() <= 1 && !cell.is_wide() {
                if run_style != Some(style) {
                    if let Some(previous) = run_style {
                        self.run(row, run_start, &run, previous);
                    }
                    run.clear();
                    run_start = col;
                    run_style = Some(style);
                }
                run.push(contents.chars().next().unwrap_or(' '));
                continue;
            }
            if let Some(previous) = run_style.take() {
                self.run(row, run_start, &run, previous);
            }
            run.clear();
            if let Some(fill) = style.fill {
                self.fill(row, col, if cell.is_wide() { 2 } else { 1 }, fill);
            }
            self.text(row, col, contents, style.text);
        }
        if let Some(previous) = run_style {
            self.run(row, run_start, &run, previous);
        }
    }

    fn cursor(&self, screen: &Screen, focused: bool) {
        let (row, col) = screen.cursor_position();
        // vt100 may leave the cursor one column past the edge until the next write wraps.
        let col = col.min(screen.size().1.get() - 1);
        let col = if screen
            .cell(row, col)
            .is_some_and(Cell::is_wide_continuation)
        {
            col.saturating_sub(1)
        } else {
            col
        };
        let Some(cell) = screen.cell(row, col) else {
            return;
        };
        let cols = if cell.is_wide() { 2 } else { 1 };
        if focused {
            self.fill(row, col, cols, self.palette.text);
            if cell.has_contents() {
                self.text(row, col, cell.contents(), self.palette.surfaces.pane);
            }
        } else {
            self.ui.painter().rect_stroke(
                self.metrics.rect(self.rect, row, col, cols),
                0.0,
                egui::Stroke::new(StrokeWidth::STRUCTURAL, self.palette.secondary),
                egui::StrokeKind::Inside,
            );
        }
    }
}

fn style(cell: &Cell, palette: &Palette) -> Style {
    let text = foreground(cell, palette);
    let fill = (cell.bgcolor() != Color::Default).then_some(palette.surfaces.selected);
    if cell.inverse() {
        Style {
            text: palette.surfaces.pane,
            fill: Some(text),
        }
    } else {
        Style { text, fill }
    }
}

fn foreground(cell: &Cell, palette: &Palette) -> egui::Color32 {
    match cell.fgcolor() {
        Color::Idx(1 | 9) => palette.error,
        Color::Idx(3 | 11) => palette.warning,
        _ if cell.dim() => palette.secondary,
        _ => palette.text,
    }
}

#[cfg(test)]
mod tests;
