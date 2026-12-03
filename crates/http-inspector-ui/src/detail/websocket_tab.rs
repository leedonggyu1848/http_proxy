//! The WebSocket tab: virtualized frame table with a fixed header and
//! keyboard navigation (D15, D21, D23).

use eframe::egui::{self, Key, Modifiers};
use http_inspector_app::exchange::{Exchange, Outcome, RecordId};
use http_inspector_ui_model::websocket_view::{FrameData, FrameRow, WebSocketView};

use crate::i18n::Language;
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth, ThemeTokens};

const ROW_LEAD: f32 = Layout::SELECTION_BAR_WIDTH + Space::S;

/// Returns whether `record` has an upgraded tunnel (so the WebSocket tab is shown).
pub(super) fn has_websocket(record: &Exchange) -> bool {
    matches!(
        record.outcome(),
        Outcome::Response(response) if response.upgrade().is_some()
    )
}

/// Per-pane selection, focus, and scroll state of the WebSocket frames table.
#[derive(Default)]
pub(super) struct WebSocketPanel {
    record: Option<RecordId>,
    selected_row: Option<usize>,
    focused_row: Option<egui::Id>,
    page_rows: usize,
}

impl WebSocketPanel {
    /// Returns whether a row in the WebSocket frames table currently holds focus.
    pub(super) fn has_focus(&self, ctx: &egui::Context) -> bool {
        self.focused_row
            .is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)))
    }

    /// Shows the WebSocket frames for `record` and returns any text copied from
    /// a row context menu.
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        record: &Exchange,
        shortcuts_allowed: bool,
        lang: Language,
    ) -> Option<String> {
        if self.record != Some(record.id()) {
            self.record = Some(record.id());
            self.selected_row = None;
            self.focused_row = None;
        }
        let view = WebSocketView::from_exchange(record, lang)?;
        if self.selected_row.is_some_and(|idx| idx >= view.rows.len()) {
            self.selected_row = None;
            self.focused_row = None;
        }

        let palette = Palette::of(ui);
        ui.spacing_mut().item_spacing.y = 0.0;
        if let Some(error) = &view.parse_error {
            notice_row(ui, error, palette.error);
        }
        if let Some(omitted) = view.omitted_notice(lang) {
            notice_row(ui, &omitted, palette.secondary);
        }

        if view.rows.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(lang.websocket().no_frames).weak()).wrap(),
                );
            });
            return None;
        }

        let scroll_to = if shortcuts_allowed {
            if self.has_focus(ui.ctx()) {
                self.apply_keyboard(ui, record.id(), view.rows.len())
            } else if self.focused_row.is_some() {
                // egui clears widget focus on Escape during begin_pass before
                // the panel runs; clear our selection when Escape caused it.
                if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
                    self.selected_row = None;
                    ui.ctx().request_repaint();
                }
                self.focused_row = None;
                None
            } else {
                None
            }
        } else {
            None
        };
        self.show_table(ui, record.id(), &view, scroll_to, lang)
    }

    fn apply_keyboard(&mut self, ui: &egui::Ui, record: RecordId, len: usize) -> Option<usize> {
        match handle_keyboard(ui, self.selected_row, len, self.page_rows.max(1)) {
            KeyNav::Select(next) => {
                self.selected_row = Some(next);
                let id = row_id(record, next);
                ui.memory_mut(|memory| memory.request_focus(id));
                self.focused_row = Some(id);
                ui.ctx().request_repaint();
                Some(next)
            }
            KeyNav::Clear => {
                if let Some(id) = self.focused_row.take() {
                    ui.memory_mut(|memory| memory.surrender_focus(id));
                }
                self.selected_row = None;
                ui.ctx().request_repaint();
                None
            }
            KeyNav::None => None,
        }
    }

    fn show_table(
        &mut self,
        ui: &mut egui::Ui,
        record: RecordId,
        view: &WebSocketView,
        scroll_to: Option<usize>,
        lang: Language,
    ) -> Option<String> {
        let scroll_gutter = ui.spacing().scroll.allocated_width();
        let cols = ColumnGeometry::for_width(ui.available_width(), scroll_gutter);
        let mut copied = None;

        egui::ScrollArea::horizontal()
            .id_salt(("details-ws-hscroll", record))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(cols.header_width);
                ui.spacing_mut().item_spacing.y = 0.0;
                paint_header(ui, &cols, lang);

                let vscroll_salt = ("details-ws-vscroll", record);
                let vscroll_id = ui.make_persistent_id(vscroll_salt);
                let viewport_height = ui.available_height().max(Layout::TABLE_ROW_HEIGHT);
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(vscroll_salt)
                    .auto_shrink([false, false])
                    .stick_to_bottom(view.live && self.selected_row.is_none());
                if let Some(index) = scroll_to
                    && let Some(offset) =
                        target_scroll_offset(ui.ctx(), vscroll_id, index, viewport_height)
                {
                    scroll = scroll.vertical_scroll_offset(offset).animated(false);
                }

                let output = scroll.show_rows(
                    ui,
                    Layout::TABLE_ROW_HEIGHT,
                    view.rows.len(),
                    |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for index in range {
                            let Some(row) = view.rows.get(index) else {
                                continue;
                            };
                            let id = row_id(record, index);
                            let selected = self.selected_row == Some(index);
                            let action = paint_row(ui, id, row, &cols, selected, lang);
                            if action.clicked {
                                self.selected_row = Some(index);
                                self.focused_row = Some(id);
                            }
                            if let Some(text) = action.copied {
                                copied = Some(text);
                            }
                        }
                    },
                );
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "Viewport height is nonnegative and UI-sized; a page counts full rows"
                )]
                let page_rows = (output.inner_rect.height() / Layout::TABLE_ROW_HEIGHT) as usize;
                self.page_rows = page_rows.max(1);
            });

        copied
    }
}

fn row_id(record: RecordId, index: usize) -> egui::Id {
    egui::Id::unique(("ws-frame-row", record, index))
}

/// Computes the new vertical scroll offset if `index` lies outside the current viewport.
fn target_scroll_offset(
    ctx: &egui::Context,
    scroll_id: egui::Id,
    index: usize,
    viewport_height: f32,
) -> Option<f32> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "Frame count is capped at 10,000, well within exact f32 integer range"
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

/// One-line notice strip painted directly on the pane surface with a subtle
/// bottom hairline (S1 exception, D8).
fn notice_row(ui: &mut egui::Ui, message: &str, color: egui::Color32) {
    let palette = Palette::of(ui);
    let response = egui::Frame::new()
        .fill(palette.surfaces.pane)
        .inner_margin(Layout::PANE_ROW_MARGIN)
        .show(ui, |ui| {
            ui.set_width((ui.available_width()).max(0.0));
            ui.add(
                egui::Label::new(
                    egui::RichText::new(message)
                        .font(fonts::control())
                        .color(color),
                )
                .truncate(),
            )
            .on_hover_text(message);
        })
        .response;
    ui.painter().hline(
        response.rect.x_range(),
        response.rect.bottom() - StrokeWidth::STRUCTURAL / 2.0,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, palette.borders.subtle),
    );
}

#[derive(Clone, Copy)]
struct ColumnSpan {
    left: f32,
    right: f32,
}

impl ColumnSpan {
    const fn width(self) -> f32 {
        self.right - self.left
    }
}

/// Horizontal column spans shared by the sticky header and every data row.
struct ColumnGeometry {
    time: ColumnSpan,
    direction: ColumnSpan,
    kind: ColumnSpan,
    size: ColumnSpan,
    data: ColumnSpan,
    row_width: f32,
    header_width: f32,
}

impl ColumnGeometry {
    fn for_width(available_width: f32, scroll_gutter: f32) -> Self {
        let cols = Layout::WEBSOCKET_COLUMNS;
        let gap = Space::SM;
        let time = ColumnSpan {
            left: ROW_LEAD,
            right: ROW_LEAD + cols.time,
        };
        let direction = ColumnSpan {
            left: time.right + gap,
            right: time.right + gap + cols.direction,
        };
        let kind = ColumnSpan {
            left: direction.right + gap,
            right: direction.right + gap + cols.kind,
        };
        let size = ColumnSpan {
            left: kind.right + gap,
            right: kind.right + gap + cols.size,
        };
        let data_left = size.right + gap;
        let min_row = data_left + cols.data_min + Space::SM;
        let row_width = (available_width - scroll_gutter).max(min_row);
        let header_width = row_width + scroll_gutter;
        let data = ColumnSpan {
            left: data_left,
            right: (row_width - Space::SM).max(data_left + cols.data_min),
        };
        Self {
            time,
            direction,
            kind,
            size,
            data,
            row_width,
            header_width,
        }
    }
}

/// Sticky table header on `surfaces.chrome` with a `borders.structural` line (D23).
fn paint_header(ui: &mut egui::Ui, cols: &ColumnGeometry, lang: Language) {
    let palette = Palette::of(ui);
    let text = lang.websocket();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(cols.header_width, Layout::TABLE_HEADER_HEIGHT),
        egui::Sense::hover(),
    );
    let painter = ui.painter();
    painter.rect_filled(rect, Radius::PANE, palette.surfaces.chrome);
    painter.hline(
        rect.x_range(),
        rect.bottom() - StrokeWidth::STRUCTURAL / 2.0,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, palette.borders.structural),
    );

    let style = CellStyle {
        font: fonts::column_header(),
        color: palette.secondary,
    };
    paint_right(ui, rect, cols.time, text.frame_time, &style);
    paint_left(ui, rect, cols.direction, text.frame_direction, &style);
    paint_left(ui, rect, cols.kind, text.frame_type, &style);
    paint_right(ui, rect, cols.size, text.frame_size, &style);
    paint_left(ui, rect, cols.data, text.frame_data, &style);
}

struct RowAction {
    clicked: bool,
    copied: Option<String>,
}

/// Paints one virtualized frame row: subtle row divider, selection fill + 2px
/// accent bar, monospace cells, accessibility label, and copy context menu.
fn paint_row(
    ui: &mut egui::Ui,
    id: egui::Id,
    row: &FrameRow,
    cols: &ColumnGeometry,
    selected: bool,
    lang: Language,
) -> RowAction {
    let (_, rect) = ui.allocate_space(egui::vec2(cols.row_width, Layout::TABLE_ROW_HEIGHT));
    let response = ui.interact(rect, id, egui::Sense::click());
    let clicked = response.clicked();
    if clicked {
        response.request_focus();
    }

    let direction = row.direction.label(lang);
    let data_text = row.data.display_text(lang);
    let accessible_name = format!(
        "{} · {} · {} · {} · {}",
        row.time, direction, row.kind_label, row.size_text, data_text
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::ListBoxOption,
            ui.is_enabled(),
            selected,
            accessible_name.clone(),
        )
    });
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.clear_toggled();
        node.set_selected(selected);
    });

    let mut copied = None;
    if let Some(payload) = copyable_payload(&row.data) {
        response.context_menu(|ui| {
            if ui.button(lang.shared().copy).clicked() {
                copied = Some(payload);
                ui.close();
            }
        });
    }

    if ui.is_rect_visible(rect) {
        paint_row_background(ui, rect, &response, selected);
        let elided = paint_row_cells(ui, rect, row, cols, direction, &data_text);
        if elided {
            response.on_hover_text(&data_text);
        }
    }

    RowAction { clicked, copied }
}

fn paint_row_background(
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

fn paint_row_cells(
    ui: &egui::Ui,
    rect: egui::Rect,
    row: &FrameRow,
    cols: &ColumnGeometry,
    direction: &str,
    data_text: &str,
) -> bool {
    let palette = Palette::of(ui);
    let base = CellStyle {
        font: fonts::data(),
        color: palette.text,
    };
    paint_right(ui, rect, cols.time, &row.time, &base);
    paint_left(ui, rect, cols.direction, direction, &base);
    paint_left(ui, rect, cols.kind, row.kind_label, &base);
    paint_right(ui, rect, cols.size, &row.size_text, &base);

    let data_style = CellStyle {
        font: fonts::data(),
        color: data_cell_color(row, &palette),
    };
    paint_left(ui, rect, cols.data, data_text, &data_style)
}

/// Only abnormal Close status codes receive a semantic color (S7, S8, D1, D2).
/// Non-text summaries (`Binary`, `Compressed`, `—`) use `text.secondary`.
const fn data_cell_color(row: &FrameRow, palette: &Palette) -> egui::Color32 {
    if row.tone.is_some() {
        return palette.status(row.tone);
    }
    match row.data {
        FrameData::BinarySummary | FrameData::Compressed | FrameData::Empty => palette.secondary,
        FrameData::Text(_) | FrameData::Close { .. } => palette.text,
    }
}

fn copyable_payload(data: &FrameData) -> Option<String> {
    match data {
        FrameData::Text(text) => Some(text.clone()),
        FrameData::Close { code, reason } => match (code, reason) {
            (Some(code), Some(reason)) => Some(format!("{code} {reason}")),
            (Some(code), None) => Some(code.to_string()),
            (None, Some(reason)) => Some(reason.clone()),
            (None, None) => None,
        },
        FrameData::BinarySummary | FrameData::Compressed | FrameData::Empty => None,
    }
}

struct CellStyle {
    font: egui::FontId,
    color: egui::Color32,
}

fn paint_left(
    ui: &egui::Ui,
    row_rect: egui::Rect,
    span: ColumnSpan,
    text: &str,
    style: &CellStyle,
) -> bool {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(style.font.clone(), style.color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(span.width().max(1.0));
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    let pos = egui::pos2(
        row_rect.left() + span.left,
        row_rect.center().y - galley.size().y / 2.0,
    );
    let clip = egui::Rect::from_min_max(
        egui::pos2(row_rect.left() + span.left, row_rect.top()),
        egui::pos2(row_rect.left() + span.right, row_rect.bottom()),
    );
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(clip))
        .galley(pos, galley, style.color);
    elided
}

fn paint_right(
    ui: &egui::Ui,
    row_rect: egui::Rect,
    span: ColumnSpan,
    text: &str,
    style: &CellStyle,
) {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(style.font.clone(), style.color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(span.width().max(1.0));
    let galley = ui.painter().layout_job(job);
    let pos = egui::pos2(
        row_rect.left() + span.right - galley.size().x,
        row_rect.center().y - galley.size().y / 2.0,
    );
    let clip = egui::Rect::from_min_max(
        egui::pos2(row_rect.left() + span.left, row_rect.top()),
        egui::pos2(row_rect.left() + span.right, row_rect.bottom()),
    );
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(clip))
        .galley(pos, galley, style.color);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KeyNav {
    None,
    Select(usize),
    Clear,
}

fn move_selection(key: Key, current: Option<usize>, len: usize, page: usize) -> Option<usize> {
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

fn handle_keyboard(ui: &egui::Ui, current: Option<usize>, len: usize, page: usize) -> KeyNav {
    let mut selected = current;
    let mut cleared = false;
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
                if key == Key::Escape {
                    cleared = true;
                    return false;
                }
                if let Some(index) = move_selection(key, selected, len, page) {
                    selected = Some(index);
                    moved_with_arrow |= matches!(key, Key::ArrowUp | Key::ArrowDown);
                    return false;
                }
            }
            true
        });
    });
    if moved_with_arrow {
        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    }
    if cleared {
        KeyNav::Clear
    } else if let Some(index) = selected.filter(|&index| Some(index) != current) {
        KeyNav::Select(index)
    } else {
        KeyNav::None
    }
}

#[cfg(test)]
mod tests;
