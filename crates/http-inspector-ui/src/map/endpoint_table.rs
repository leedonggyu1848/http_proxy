//! Searchable, virtualized endpoint rows for the tree and graph detail panes.
//! Rows contain normalized paths and aggregate metrics only.

mod controls;

use eframe::egui;
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_ui_model::endpoint_view::{
    EndpointFilter, EndpointOrder, EndpointRow, error_rate, relative_path,
};
use http_inspector_ui_model::target_view::middle_ellipsis;

use crate::i18n::Language;
use crate::requests::request_table::MethodTone;
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth, Tone, tone_color};
use crate::workbench::table_rows::{
    self, CellStyle, ColumnSpan, cell_clip, paint_left, paint_right,
};

const ROW_LEAD: f32 = Layout::SELECTION_BAR_WIDTH + Space::S;

#[derive(Default)]
pub(super) struct EndpointTableState {
    focused_row: Option<egui::Id>,
    page_rows: usize,
    scope: Option<egui::Id>,
    revision: Option<u64>,
    overview: EndpointFilter,
    local: EndpointFilter,
    /// Source row indices in visible order, rebuilt on data or control changes only.
    indices: Vec<usize>,
    shared_prefix_bytes: usize,
    position: Option<usize>,
}

impl EndpointTableState {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn clear_focus(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.focused_row.take()
            && ctx.memory(|memory| memory.has_focus(id))
        {
            ctx.memory_mut(|memory| memory.surrender_focus(id));
        }
    }

    pub(super) fn has_focus(&self, ctx: &egui::Context) -> bool {
        self.focused_row
            .is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)))
    }

    fn source(&self) -> Option<usize> {
        self.position.and_then(|i| self.indices.get(i).copied())
    }
}

pub(super) struct TableContext<'a> {
    pub(super) scope: TableScope<'a>,
    pub(super) rows: &'a [EndpointRow],
    pub(super) revision: u64,
    pub(super) selected: Option<usize>,
    pub(super) shortcuts_allowed: bool,
    pub(super) lang: Language,
}

pub(super) enum TableScope<'a> {
    Overview,
    Node(&'a ViewNodeKey),
    Hosts(&'a std::collections::BTreeSet<String>),
}

impl TableScope<'_> {
    fn id(&self) -> egui::Id {
        match self {
            Self::Overview => egui::Id::unique("map-endpoint-overview"),
            Self::Node(key) => egui::Id::unique(("map-endpoint-node", key)),
            Self::Hosts(hosts) => egui::Id::unique(("map-endpoint-hosts", hosts)),
        }
    }

    fn display(&self, row: &EndpointRow) -> String {
        match self {
            Self::Node(key) => relative_path(key, &row.key),
            Self::Overview | Self::Hosts(_) => row.key.display_url(),
        }
    }
}

/// The overview header already displays the selected origin. Drop it from the
/// rows only when it is shared by all matches, including rows outside the viewport.
fn overview_prefix_bytes(rows: &[EndpointRow], indices: &[usize]) -> usize {
    let mut origins = indices
        .iter()
        .filter_map(|&index| rows.get(index))
        .map(|row| &row.key.origin);
    let Some(first) = origins.next() else {
        return 0;
    };
    let mut same_origin = true;
    for other in origins {
        if other.scheme() != first.scheme() {
            return 0;
        }
        same_origin &= other == first;
    }
    if same_origin {
        first.to_string().len()
    } else {
        first.scheme().len() + "://".len()
    }
}

/// Returns the selected source index, or None when no endpoint matches.
pub(super) fn show(
    ui: &mut egui::Ui,
    ctx: &TableContext<'_>,
    state: &mut EndpointTableState,
) -> Option<usize> {
    let scope_changed = state.scope != Some(ctx.scope.id());
    if scope_changed {
        state.clear_focus(ui.ctx());
        state.scope = Some(ctx.scope.id());
        state.local = EndpointFilter::default();
        state.revision = None;
    }
    if ctx.rows.is_empty() || (ctx.rows.len() == 1 && matches!(ctx.scope, TableScope::Node(_))) {
        state.clear_focus(ui.ctx());
        return ctx.selected;
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let filter = match ctx.scope {
        TableScope::Overview => &mut state.overview,
        _ => &mut state.local,
    };
    let compact = ui.available_width() < Layout::SUMMARY_TWO_COLUMN_MIN_WIDTH;
    let (changed, enter) = controls::filters(ui, filter, compact, ctx.lang);
    let refreshed = state.revision != Some(ctx.revision) || changed;
    if refreshed {
        state.indices = filter.indices(ctx.rows);
        state.shared_prefix_bytes = if matches!(ctx.scope, TableScope::Overview) {
            overview_prefix_bytes(ctx.rows, &state.indices)
        } else {
            0
        };
        state.revision = Some(ctx.revision);
    }
    let count = if state.indices.len() == ctx.rows.len() {
        ctx.rows.len().to_string()
    } else {
        format!("{}/{}", state.indices.len(), ctx.rows.len())
    };
    let gutter = if state.indices.len() > Layout::ENDPOINT_TABLE_MAX_ROWS {
        ui.spacing().scroll.allocated_width()
    } else {
        0.0
    };
    let cols = ColumnGeometry::for_width(ui.available_width(), gutter, compact, filter.order);
    let sorted = controls::header(ui, &cols, &count, filter, ctx.lang);
    if sorted {
        state.indices = filter.indices(ctx.rows);
    }
    if state.indices.is_empty() {
        state.clear_focus(ui.ctx());
        state.position = None;
        ui.add_space(Space::SM);
        ui.vertical_centered(|ui| {
            ui.weak(ctx.lang.map().endpoint_no_match);
        });
        ui.add_space(Space::SM);
        return None;
    }
    let old_position = state.position;
    if changed || sorted {
        state.position = Some(0);
    } else if refreshed || ctx.selected != state.source() {
        state.position = state
            .indices
            .iter()
            .position(|&source| Some(source) == ctx.selected)
            .or(Some(0));
    }
    if enter && let Some(row) = state.source().and_then(|index| ctx.rows.get(index)) {
        let id = row_id(&ctx.scope, row);
        ui.memory_mut(|memory| memory.request_focus(id));
        state.focused_row = Some(id);
    }
    let moved = apply_keyboard(ui, ctx, state);
    let reveal = changed
        || enter
        || sorted
        || scope_changed
        || moved
        || (old_position != state.position && state.has_focus(ui.ctx()));
    paint_rows(ui, ctx, state, &cols, reveal);
    state.source()
}

fn paint_rows(
    ui: &mut egui::Ui,
    ctx: &TableContext<'_>,
    state: &mut EndpointTableState,
    cols: &ColumnGeometry,
    reveal: bool,
) {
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
    if reveal && let Some(index) = state.position {
        #[expect(
            clippy::cast_precision_loss,
            reason = "clamped to ENDPOINT_TABLE_MAX_ROWS (8)"
        )]
        let viewport_height = state.indices.len().min(Layout::ENDPOINT_TABLE_MAX_ROWS) as f32
            * Layout::TABLE_ROW_HEIGHT;
        if let Some(offset) = table_rows::target_scroll_offset(
            ui.ctx(),
            scroll_id,
            index,
            viewport_height.min(ui.available_height()),
        ) {
            scroll = scroll.vertical_scroll_offset(offset).animated(false);
        }
    }

    let output = scroll.show_rows(
        ui,
        Layout::TABLE_ROW_HEIGHT,
        state.indices.len(),
        |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for index in range {
                let Some(row) = state.indices.get(index).and_then(|&src| ctx.rows.get(src)) else {
                    continue;
                };
                let response = paint_row(
                    ui,
                    ctx,
                    row,
                    cols,
                    state.position == Some(index),
                    state.shared_prefix_bytes,
                );
                if response.clicked() {
                    state.position = Some(index);
                    response.request_focus();
                    ui.ctx().request_repaint();
                }
                if response.has_focus() {
                    state.focused_row = Some(response.id);
                }
            }
        },
    );
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positive UI height divided by row height"
    )]
    let page_rows = (output.inner_rect.height() / Layout::TABLE_ROW_HEIGHT) as usize;
    state.page_rows = page_rows.max(1);
    paint_bottom_divider(ui, cols.width);
}

fn apply_keyboard(ui: &egui::Ui, ctx: &TableContext<'_>, state: &mut EndpointTableState) -> bool {
    if ctx.shortcuts_allowed && state.has_focus(ui.ctx()) {
        let page = state.page_rows.max(1);
        if let Some(next) =
            table_rows::take_selection_keys(ui, state.position, state.indices.len(), page, |_| {
                false
            })
            && let Some(row) = state.indices.get(next).and_then(|&src| ctx.rows.get(src))
        {
            let id = row_id(&ctx.scope, row);
            ui.memory_mut(|memory| memory.request_focus(id));
            state.focused_row = Some(id);
            state.position = Some(next);
            ui.ctx().request_repaint();
            return true;
        }
    } else if state.focused_row.is_some() && !state.has_focus(ui.ctx()) {
        state.focused_row = None;
    }
    false
}

fn row_id(scope: &TableScope<'_>, row: &EndpointRow) -> egui::Id {
    egui::Id::unique(("map-endpoint-row", scope.id(), &row.key, &row.method))
}

struct ColumnGeometry {
    method: ColumnSpan,
    endpoint: ColumnSpan,
    requests: ColumnSpan,
    errors: Option<ColumnSpan>,
    rate: Option<ColumnSpan>,
    average: Option<ColumnSpan>,
    width: f32,
}

impl ColumnGeometry {
    fn for_width(width: f32, gutter: f32, compact: bool, order: EndpointOrder) -> Self {
        let cols = Layout::ENDPOINT_COLUMNS;
        let mut right = width - Space::SM - gutter;
        let mut take = |size| {
            let span = ColumnSpan {
                left: right - size,
                right,
            };
            right = span.left - Space::S;
            span
        };
        let average = (!compact || order == EndpointOrder::Average).then(|| take(cols.average));
        let rate = (!compact || order == EndpointOrder::ErrorRate).then(|| take(cols.rate));
        let errors = (!compact || (rate.is_none() && average.is_none())).then(|| take(cols.errors));
        let requests = take(cols.requests);
        let method = ColumnSpan {
            left: ROW_LEAD,
            right: ROW_LEAD + cols.method,
        };
        let endpoint = ColumnSpan {
            left: method.right + Space::S,
            right: right.max(method.right + Space::S + cols.endpoint_min),
        };
        Self {
            method,
            endpoint,
            requests,
            errors,
            rate,
            average,
            width,
        }
    }
}

fn paint_row(
    ui: &mut egui::Ui,
    ctx: &TableContext<'_>,
    row: &EndpointRow,
    cols: &ColumnGeometry,
    selected: bool,
    shared_prefix_bytes: usize,
) -> egui::Response {
    let (_, rect) = ui.allocate_space(egui::vec2(cols.width, Layout::TABLE_ROW_HEIGHT));
    let response = ui.interact(rect, row_id(&ctx.scope, row), egui::Sense::click());

    let rel_path = ctx.scope.display(row);
    let map = ctx.lang.map();
    let metrics = MetricText {
        rate: error_rate(row.errors, row.requests),
        average: row.average.map_or_else(
            || "—".to_owned(),
            |d| format!("{:.1}", d.as_secs_f64() * 1000.0),
        ),
    };
    let accessible = format!(
        "{} {} · {} {} · {} {} ({}) · {} {}",
        row.method,
        rel_path,
        map.endpoint_col_requests,
        row.requests,
        map.endpoint_col_errors,
        row.errors,
        metrics.rate,
        map.endpoint_col_average,
        metrics.average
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

    if ui.is_rect_visible(rect) {
        table_rows::paint_row_background(ui, rect, &response, selected);
        let path = rel_path.get(shared_prefix_bytes..).unwrap_or(&rel_path);
        let path = if path.is_empty() { "/" } else { path };
        let elided = paint_row_cells(ui, rect, row, path, cols, &metrics);
        if elided || path != rel_path || cols.average.is_none() || cols.rate.is_none() {
            return response.on_hover_text(accessible);
        }
    }
    response
}

struct MetricText {
    rate: String,
    average: String,
}

fn paint_row_cells(
    ui: &egui::Ui,
    rect: egui::Rect,
    row: &EndpointRow,
    rel_path: &str,
    cols: &ColumnGeometry,
    metrics: &MetricText,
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
    let char_width = ui
        .painter()
        .layout_no_wrap("0".to_owned(), fonts::data(), palette.text)
        .size()
        .x;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positive column width in monospace characters"
    )]
    let max_chars = (cols.endpoint.width() / char_width) as usize;
    let path = endpoint_label(rel_path, max_chars);
    let elided = paint_left(ui, rect, cols.endpoint, &path, &base);
    paint_right(ui, rect, cols.requests, &row.requests.to_string(), &base);
    if let Some(span) = cols.errors {
        paint_errors_cell(ui, rect, span, row.errors, &base);
    }
    if let Some(span) = cols.rate {
        paint_right(ui, rect, span, &metrics.rate, &base);
    }
    if let Some(span) = cols.average {
        paint_right(ui, rect, span, &metrics.average, &base);
    }
    elided || path != rel_path
}

/// Preserve the distinguishing path tail even when a host or prefix would fill the cell.
fn endpoint_label(path: &str, budget: usize) -> std::borrow::Cow<'_, str> {
    if let Some((_, tail)) = path.rsplit_once('/')
        && path.chars().count() > budget
        && tail.chars().count() + 5 > budget
    {
        if tail.chars().count() + 2 <= budget {
            return std::borrow::Cow::Owned(format!("…/{tail}"));
        }
        let skip = tail
            .chars()
            .count()
            .saturating_sub(budget.saturating_sub(1));
        let suffix: String = tail.chars().skip(skip).collect();
        return std::borrow::Cow::Owned(format!("…{suffix}"));
    }
    middle_ellipsis(path, budget)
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

#[cfg(test)]
mod tests;
