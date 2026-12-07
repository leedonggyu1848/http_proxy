//! Virtualized endpoint table for the Map detail pane (D1, D2, D4, D9, D15, D18, D21, D23).
//!
//! Lists every `(method, path)` endpoint under the selected URL map node with a
//! sticky header, fixed row height, selection bar, and keyboard navigation when
//! focused. Hidden when the selected node has one or zero endpoints.
//!
//! Privacy invariant: only HTTP methods, normalized relative path patterns, and
//! aggregated request/error counts are rendered here.

use eframe::egui::{self, Key, Modifiers};
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_ui_model::endpoint_view::{EndpointRow, relative_path};

use crate::i18n::Language;
use crate::requests::request_table::MethodTone;
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth, ThemeTokens, Tone, tone_color};

const ROW_LEAD: f32 = Layout::SELECTION_BAR_WIDTH + Space::S;

/// Focus and page-step state for the detail pane's endpoint table.
#[derive(Default)]
pub(super) struct EndpointTableState {
    focused_row: Option<egui::Id>,
    page_rows: usize,
}

impl EndpointTableState {
    pub(super) const fn clear(&mut self) {
        self.focused_row = None;
        self.page_rows = 0;
    }

    /// Surrenders keyboard focus if an endpoint row currently holds it.
    pub(super) fn clear_focus(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.focused_row.take()
            && ctx.memory(|memory| memory.has_focus(id))
        {
            ctx.memory_mut(|memory| memory.surrender_focus(id));
        }
    }

    /// Returns whether an endpoint table row currently holds keyboard focus.
    pub(super) fn has_focus(&self, ctx: &egui::Context) -> bool {
        self.focused_row
            .is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)))
    }
}

/// Frame-local inputs for rendering the endpoint table.
pub(super) struct TableContext<'a> {
    pub(super) scope: TableScope<'a>,
    pub(super) rows: &'a [EndpointRow],
    pub(super) selected: Option<usize>,
    pub(super) shortcuts_allowed: bool,
    pub(super) lang: Language,
}

pub(super) enum TableScope<'a> {
    Node(&'a ViewNodeKey),
    Hosts(&'a std::collections::BTreeSet<String>),
}

impl TableScope<'_> {
    fn id(&self) -> egui::Id {
        match self {
            Self::Node(key) => egui::Id::unique(("map-endpoint-node", key)),
            Self::Hosts(hosts) => egui::Id::unique(("map-endpoint-hosts", hosts)),
        }
    }

    fn display(&self, row: &EndpointRow) -> String {
        match self {
            Self::Node(key) => relative_path(key, &row.key),
            Self::Hosts(_) => row.key.display_url(),
        }
    }
}

/// Renders the virtualized endpoint table when `ctx.rows.len() > 1`.
/// Returns the newly selected row index if the user clicked or pressed a nav key.
pub(super) fn show(
    ui: &mut egui::Ui,
    ctx: &TableContext<'_>,
    state: &mut EndpointTableState,
) -> Option<usize> {
    if ctx.rows.is_empty() || (ctx.rows.len() == 1 && matches!(ctx.scope, TableScope::Node(_))) {
        state.clear_focus(ui.ctx());
        return None;
    }

    let (mut next_selection, scroll_to) = apply_keyboard(ui, ctx, state);
    let active = next_selection.or(ctx.selected);

    let scroll_gutter = if ctx.rows.len() > Layout::ENDPOINT_TABLE_MAX_ROWS {
        ui.spacing().scroll.allocated_width()
    } else {
        0.0
    };
    let cols = ColumnGeometry::for_width(ui.available_width(), scroll_gutter);

    ui.spacing_mut().item_spacing.y = 0.0;
    paint_header(ui, &cols, ctx.rows.len(), ctx.lang);

    #[expect(
        clippy::cast_precision_loss,
        reason = "ENDPOINT_TABLE_MAX_ROWS is a small constant (8)"
    )]
    let max_height = Layout::ENDPOINT_TABLE_MAX_ROWS as f32 * Layout::TABLE_ROW_HEIGHT;
    let scroll_salt = ("map-endpoint-table-scroll", ctx.scope.id());
    let scroll_id = ui.make_persistent_id(scroll_salt);
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(scroll_salt)
        .max_height(max_height)
        .auto_shrink([false, true]);
    if let Some(index) = scroll_to {
        #[expect(
            clippy::cast_precision_loss,
            reason = "clamped visible row count is at most ENDPOINT_TABLE_MAX_ROWS (8)"
        )]
        let viewport_height =
            ctx.rows.len().min(Layout::ENDPOINT_TABLE_MAX_ROWS) as f32 * Layout::TABLE_ROW_HEIGHT;
        if let Some(offset) = target_scroll_offset(ui.ctx(), scroll_id, index, viewport_height) {
            scroll = scroll.vertical_scroll_offset(offset).animated(false);
        }
    }

    let output = scroll.show_rows(ui, Layout::TABLE_ROW_HEIGHT, ctx.rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for index in range {
            let Some(row) = ctx.rows.get(index) else {
                continue;
            };
            let id = row_id(&ctx.scope, row);
            let outcome = paint_row(ui, id, &ctx.scope, row, &cols, active == Some(index));
            if outcome.clicked {
                next_selection = Some(index);
                state.focused_row = Some(id);
                ui.ctx().request_repaint();
            } else if outcome.focused {
                state.focused_row = Some(id);
            }
        }
    });
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "viewport height is nonnegative and UI-sized; a page counts full rows"
    )]
    let page_rows = (output.inner_rect.height() / Layout::TABLE_ROW_HEIGHT) as usize;
    state.page_rows = page_rows.max(1);

    paint_bottom_divider(ui, cols.width);
    next_selection
}

fn apply_keyboard(
    ui: &egui::Ui,
    ctx: &TableContext<'_>,
    state: &mut EndpointTableState,
) -> (Option<usize>, Option<usize>) {
    if ctx.shortcuts_allowed && state.has_focus(ui.ctx()) {
        let page = state.page_rows.max(1);
        if let Some(next) = take_keyboard_selection(ui, ctx.selected, ctx.rows.len(), page)
            && let Some(row) = ctx.rows.get(next)
        {
            let id = row_id(&ctx.scope, row);
            ui.memory_mut(|memory| memory.request_focus(id));
            state.focused_row = Some(id);
            ui.ctx().request_repaint();
            return (Some(next), Some(next));
        }
    } else if state.focused_row.is_some() && !state.has_focus(ui.ctx()) {
        state.focused_row = None;
    }
    (None, None)
}

fn row_id(scope: &TableScope<'_>, row: &EndpointRow) -> egui::Id {
    egui::Id::unique(("map-endpoint-row", scope.id(), &row.key, &row.method))
}

fn target_scroll_offset(
    ctx: &egui::Context,
    scroll_id: egui::Id,
    index: usize,
    viewport_height: f32,
) -> Option<f32> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "endpoint count is capped at MAX_ENDPOINTS (20,000), exact in f32"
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

struct ColumnGeometry {
    method: ColumnSpan,
    endpoint: ColumnSpan,
    requests: ColumnSpan,
    errors: ColumnSpan,
    width: f32,
}

impl ColumnGeometry {
    fn for_width(available_width: f32, scroll_gutter: f32) -> Self {
        let cols = Layout::ENDPOINT_COLUMNS;
        let gap = Space::S;
        let right_pad = Space::SM + scroll_gutter;
        let fixed =
            gap.mul_add(3.0, ROW_LEAD + cols.method) + cols.requests + cols.errors + right_pad;
        let width = available_width.max(fixed + cols.endpoint_min);

        let method = ColumnSpan {
            left: ROW_LEAD,
            right: ROW_LEAD + cols.method,
        };
        let errors_right = width - right_pad;
        let errors = ColumnSpan {
            left: errors_right - cols.errors,
            right: errors_right,
        };
        let requests_right = errors.left - gap;
        let requests = ColumnSpan {
            left: requests_right - cols.requests,
            right: requests_right,
        };
        let endpoint_left = method.right + gap;
        let endpoint = ColumnSpan {
            left: endpoint_left,
            right: (requests.left - gap).max(endpoint_left + cols.endpoint_min),
        };
        Self {
            method,
            endpoint,
            requests,
            errors,
            width,
        }
    }
}

/// Sticky header on `surfaces.chrome` with a 1px `borders.structural` bottom line (D23).
fn paint_header(ui: &mut egui::Ui, cols: &ColumnGeometry, row_count: usize, lang: Language) {
    let palette = Palette::of(ui);
    let text = lang.map();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(cols.width, Layout::TABLE_HEADER_HEIGHT),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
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
    let _ = paint_left(ui, rect, cols.method, text.endpoint_col_method, &style);
    paint_endpoint_header(
        ui,
        rect,
        cols.endpoint,
        text.endpoint_col_endpoint,
        row_count,
    );
    paint_right(ui, rect, cols.requests, text.endpoint_col_requests, &style);
    paint_right(ui, rect, cols.errors, text.endpoint_col_errors, &style);
}

fn paint_endpoint_header(
    ui: &egui::Ui,
    row_rect: egui::Rect,
    span: ColumnSpan,
    label: &str,
    row_count: usize,
) {
    let palette = Palette::of(ui);
    let count_text = row_count.to_string();
    let count_galley = ui
        .painter()
        .layout_no_wrap(count_text, fonts::status(), palette.secondary);
    let count_space = count_galley.size().x + Space::XS;
    let label_max = (span.width() - count_space).max(1.0);
    let mut job = egui::text::LayoutJob::single_section(
        label.to_owned(),
        egui::TextFormat::simple(fonts::column_header(), palette.secondary),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(label_max);
    let label_galley = ui.painter().layout_job(job);
    let label_width = label_galley.size().x;

    let clip = cell_clip(row_rect, span);
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(clip));
    let label_pos = egui::pos2(
        row_rect.left() + span.left,
        row_rect.center().y - label_galley.size().y / 2.0,
    );
    painter.galley(label_pos, label_galley, palette.secondary);

    let count_x = row_rect.left() + span.left + label_width + Space::XS;
    if count_x + count_galley.size().x <= row_rect.left() + span.right {
        let count_pos = egui::pos2(count_x, row_rect.center().y - count_galley.size().y / 2.0);
        painter.galley(count_pos, count_galley, palette.secondary);
    }
}

struct RowOutcome {
    clicked: bool,
    focused: bool,
}

fn paint_row(
    ui: &mut egui::Ui,
    id: egui::Id,
    scope: &TableScope<'_>,
    row: &EndpointRow,
    cols: &ColumnGeometry,
    selected: bool,
) -> RowOutcome {
    let (_, rect) = ui.allocate_space(egui::vec2(cols.width, Layout::TABLE_ROW_HEIGHT));
    let response = ui.interact(rect, id, egui::Sense::click());
    let clicked = response.clicked();
    if clicked {
        response.request_focus();
    }

    let rel_path = scope.display(row);
    let accessible = format!(
        "{} {} · {} · {}",
        row.method, rel_path, row.requests, row.errors
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::ListBoxOption,
            ui.is_enabled(),
            selected,
            accessible.clone(),
        )
    });
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.clear_toggled();
        node.set_selected(selected);
    });

    let focused = response.has_focus();
    if ui.is_rect_visible(rect) {
        paint_row_background(ui, rect, &response, selected);
        let elided = paint_row_cells(ui, rect, row, &rel_path, cols);
        if elided {
            let _ = response.on_hover_text(&rel_path);
        }
    }
    RowOutcome { clicked, focused }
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
    row: &EndpointRow,
    rel_path: &str,
    cols: &ColumnGeometry,
) -> bool {
    let palette = Palette::of(ui);
    let theme = ui.ctx().theme();
    let method_style = CellStyle {
        font: fonts::data(),
        color: MethodTone::of_str(&row.method).color(theme),
    };
    let base = CellStyle {
        font: fonts::data(),
        color: palette.text,
    };
    let _ = paint_left(ui, rect, cols.method, &row.method, &method_style);
    let elided = paint_left(ui, rect, cols.endpoint, rel_path, &base);
    paint_right(ui, rect, cols.requests, &row.requests.to_string(), &base);
    paint_errors_cell(ui, rect, cols.errors, row.errors, &base);
    elided
}

/// Paints the right-aligned error count. Zero renders in default text color;
/// non-zero draws a `status.error` left tick directly before default text (D2, D4).
fn paint_errors_cell(
    ui: &egui::Ui,
    row_rect: egui::Rect,
    span: ColumnSpan,
    errors: u64,
    style: &CellStyle,
) {
    let text = errors.to_string();
    let tick_lead = if errors > 0 {
        Layout::TICK_WIDTH + Space::S
    } else {
        0.0
    };
    let max_text_width = (span.width() - tick_lead).max(1.0);
    let mut job = egui::text::LayoutJob::single_section(
        text,
        egui::TextFormat::simple(style.font.clone(), style.color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_text_width);
    let galley = ui.painter().layout_job(job);

    let text_left = row_rect.left() + span.right - galley.size().x;
    let text_pos = egui::pos2(text_left, row_rect.center().y - galley.size().y / 2.0);
    let clip = cell_clip(row_rect, span);
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(clip));

    if errors > 0 {
        let tick_left = text_left - Space::S - Layout::TICK_WIDTH;
        let tick_top = row_rect.center().y - Layout::TICK_HEIGHT / 2.0;
        let tick_rect = egui::Rect::from_min_size(
            egui::pos2(tick_left, tick_top),
            egui::vec2(Layout::TICK_WIDTH, Layout::TICK_HEIGHT),
        );
        painter.rect_filled(
            tick_rect,
            Radius::PANE,
            tone_color(Tone::Danger, ui.ctx().theme()),
        );
    }
    painter.galley(text_pos, galley, style.color);
}

fn paint_bottom_divider(ui: &mut egui::Ui, width: f32) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, StrokeWidth::STRUCTURAL),
        egui::Sense::hover(),
    );
    if ui.is_rect_visible(rect) {
        let stroke = egui::Stroke::new(StrokeWidth::STRUCTURAL, Palette::of(ui).borders.structural);
        ui.painter().hline(rect.x_range(), rect.center().y, stroke);
    }
}

struct CellStyle {
    font: egui::FontId,
    color: egui::Color32,
}

fn cell_clip(row_rect: egui::Rect, span: ColumnSpan) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(row_rect.left() + span.left, row_rect.top()),
        egui::pos2(row_rect.left() + span.right, row_rect.bottom()),
    )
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
    let clip = cell_clip(row_rect, span);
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
    let clip = cell_clip(row_rect, span);
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(clip))
        .galley(pos, galley, style.color);
}

fn move_selection(key: Key, current: Option<usize>, len: usize, page: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let index = match key {
        Key::ArrowUp => current.map_or(last, |i| i.saturating_sub(1)),
        Key::ArrowDown => current.map_or(0, |i| i.saturating_add(1)),
        Key::Home => 0,
        Key::End => last,
        Key::PageUp => current.map_or(last, |i| i.saturating_sub(page)),
        Key::PageDown => current.map_or(0, |i| i.saturating_add(page)),
        _ => return None,
    };
    Some(index.min(last))
}

fn take_keyboard_selection(
    ui: &egui::Ui,
    current: Option<usize>,
    len: usize,
    page: usize,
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
                && let Some(index) = move_selection(key, selected, len, page)
            {
                selected = Some(index);
                moved_with_arrow |= matches!(key, Key::ArrowUp | Key::ArrowDown);
                return false;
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
mod tests;
