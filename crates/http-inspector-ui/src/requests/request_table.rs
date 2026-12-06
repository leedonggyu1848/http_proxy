//! Network-panel style request list that lays out only the visible rows.

use std::time::Instant;

use eframe::egui::{self, RichText};
use egui_extras::TableBuilder;
use http_inspector_app::analysis::filter::FilterKey;
use http_inspector_app::exchange::{Exchange, RecordId};

use crate::AppAction;
use crate::i18n::Language;
use crate::requests::filter_menu;
use crate::requests::target_view::shared_host;
use crate::requests::waterfall::TimelineWindow;
use crate::style::tokens::{Layout, Space, ThemeTokens, TypeScale};

mod cells;
mod columns;
mod keyboard;
mod method_tone;
mod row_menu;

pub(crate) use method_tone::MethodTone;

use cells::{RowContext, paint_header_cell, show_cells};
use columns::{Field, column_widths};
use keyboard::{keyboard_selection, row_activation_opens, take_enter};

#[derive(Clone, Copy, Default)]
pub(super) struct TableMenus {
    pub(super) saving_body: bool,
    pub(super) filter_enabled: bool,
    pub(super) lang: Language,
}

/// Salt of the request table; its column drag handles hang off this id.
const TABLE_ID_SALT: &str = "requests";

/// Row order: arrival order unless the user picked a column.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Sort {
    field: Option<Field>,
    descending: bool,
}

impl Sort {
    /// Cycles a header through ascending, descending, and arrival order.
    fn toggled(self, field: Field) -> Self {
        match self.field {
            Some(current) if current == field && !self.descending => Self {
                field: Some(field),
                descending: true,
            },
            Some(current) if current == field => Self {
                field: None,
                descending: false,
            },
            _ => Self {
                field: Some(field),
                descending: false,
            },
        }
    }

    fn arrow(self, field: Field) -> &'static str {
        match self.field {
            Some(current) if current == field && self.descending => " ▼",
            Some(current) if current == field => " ▲",
            _ => "",
        }
    }
}

pub(super) const fn follow_newest_label(lang: Language) -> &'static str {
    lang.requests().follow_newest
}

pub(super) const fn arrival_order_label(lang: Language) -> &'static str {
    lang.requests().arrival_order
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableKeys {
    Disabled,
    Navigate,
    NavigateAndOpen,
}

/// Sort state and scrolling preference of the request list.
pub(crate) struct RequestTable {
    sort: Sort,
    follow_newest: bool,
    keyboard_row: Option<usize>,
    page_rows: usize,
    last_viewport_width: f32,
    scroll_offset: f32,
    restore_offset: Option<f32>,
}

#[derive(Default)]
pub(crate) struct TableResult {
    pub(crate) selected: Option<RecordId>,
    pub(crate) opened: bool,
    pub(super) action: Option<AppAction>,
}

impl RequestTable {
    pub(crate) const fn new() -> Self {
        Self {
            sort: Sort {
                field: None,
                descending: false,
            },
            follow_newest: true,
            keyboard_row: None,
            page_rows: 1,
            last_viewport_width: 0.0,
            scroll_offset: 0.0,
            restore_offset: None,
        }
    }

    pub(crate) const fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    pub(crate) const fn restore_scroll(&mut self, offset: f32) {
        self.keyboard_row = None;
        self.restore_offset = Some(offset);
    }

    /// Reports whether the list is sorted by a column instead of arrival.
    pub(super) const fn is_sorted(&self) -> bool {
        self.sort.field.is_some()
    }

    /// Shows the list options in the request pane header.
    pub(super) fn controls(&mut self, ui: &mut egui::Ui, lang: Language) {
        ui.checkbox(&mut self.follow_newest, follow_newest_label(lang))
            .on_hover_text(lang.requests().tooltips.follow_newest);
        if self.follow_newest {
            self.keyboard_row = None;
        }
        if self.sort.field.is_some()
            && ui
                .add(crate::workbench::controls::ghost(
                    arrival_order_label(lang),
                    Layout::PANE_BUTTON_HEIGHT,
                ))
                .clicked()
        {
            self.sort = Self::new().sort;
        }
    }

    fn sort_rows(&self, rows: &mut [&Exchange]) {
        if let Some(field) = self.sort.field {
            rows.sort_by(|left, right| {
                let order = field.compare(left, right);
                if self.sort.descending {
                    order.reverse()
                } else {
                    order
                }
            });
        }
    }

    /// Shows `rows` (oldest first) and returns a newly selected record.
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        mut rows: Vec<&Exchange>,
        mut selected: Option<RecordId>,
        keys: TableKeys,
        menus: TableMenus,
    ) -> TableResult {
        let shortcuts_allowed = keys != TableKeys::Disabled;
        let open_on_enter = keys == TableKeys::NavigateAndOpen;
        self.sort_rows(&mut rows);
        let mut result = TableResult::default();
        let mut scroll_to = None;
        if shortcuts_allowed || self.keyboard_row.is_some() {
            let current = rows.iter().position(|record| Some(record.id()) == selected);
            if shortcuts_allowed
                && let Some(index) = keyboard_selection(ui, current, rows.len(), self.page_rows)
                && let Some(record) = rows.get(index)
            {
                self.follow_newest = false;
                self.keyboard_row = Some(index);
                result.selected = Some(record.id());
                selected = result.selected;
                scroll_to = Some(index);
                ui.ctx().request_repaint();
            } else if self.keyboard_row.is_some() && self.keyboard_row != current {
                self.keyboard_row = current;
                scroll_to = current;
            }
        }

        if open_on_enter
            && (result.selected.is_some() || ui.memory(|memory| memory.focused().is_none()))
            && let Some(id) = selected.filter(|id| rows.iter().any(|record| record.id() == *id))
            && take_enter(ui)
        {
            result.selected = Some(id);
            result.opened = true;
        }

        let viewport_width = ui.available_width();
        let spacing_x = ui.spacing().item_spacing.x;
        let scroll_gutter = ui.spacing().scroll.allocated_width();
        let widths = column_widths(viewport_width, spacing_x, scroll_gutter);
        let total_width = spacing_x.mul_add(6.0, widths.iter().sum::<f32>()) + scroll_gutter;
        let width_changed = (viewport_width - self.last_viewport_width).abs() > 1.0;
        self.last_viewport_width = viewport_width;

        let inner_height = egui::ScrollArea::horizontal()
            .id_salt("requests-hscroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(total_width);
                self.show_table(
                    ui,
                    &rows,
                    selected,
                    scroll_to,
                    widths,
                    width_changed,
                    open_on_enter,
                    &mut result,
                    menus,
                )
            })
            .inner;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "The viewport height is nonnegative and UI-sized, and a page counts only full rows"
        )]
        let page_rows = (inner_height / Layout::TABLE_ROW_HEIGHT) as usize;
        self.page_rows = page_rows.max(1);
        result
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Table rendering passes frame-local selection and layout metrics directly without extra state"
    )]
    fn show_table(
        &mut self,
        ui: &mut egui::Ui,
        rows: &[&Exchange],
        selected: Option<RecordId>,
        scroll_to: Option<usize>,
        widths: [f32; 7],
        width_changed: bool,
        open_on_enter: bool,
        result: &mut TableResult,
        menus: TableMenus,
    ) -> f32 {
        // Rows touch each other; the row line separates them.
        ui.spacing_mut().item_spacing.y = 0.0;
        // `egui_extras` keys its column drag handles off this id; it salts
        // the scope with the wrapped `IdSalt`, not with the string.
        let table_id = ui.scope_id().with(egui::IdSalt::new(TABLE_ID_SALT));
        let lang = menus.lang;
        let keyboard_opens = row_activation_opens(ui, open_on_enter);
        let opens = |response: &egui::Response| {
            response.clicked_by(egui::PointerButton::Primary)
                || (response.clicked() && keyboard_opens)
        };
        let mut table = TableBuilder::new(ui)
            .id_salt(TABLE_ID_SALT)
            .striped(false)
            .resizable(true)
            .sense(egui::Sense::click())
            .auto_shrink([false, false])
            .stick_to_bottom(self.follow_newest && self.sort.field.is_none())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
        for (field, width) in Field::ALL.into_iter().zip(widths) {
            table = table.column(field.column(width));
        }
        if width_changed {
            table.reset();
        }
        let table = self.apply_scroll(table, rows.len(), scroll_to);
        // One shared host moves from every row to the column header.
        let shared_host = shared_host(rows.iter().map(|record| record.request().target()));
        let now = Instant::now();
        let timeline = TimelineWindow::from_exchanges(rows, now);
        let scale_label = timeline.and_then(TimelineWindow::scale_label);
        let body = table
            .header(Layout::TABLE_HEADER_HEIGHT, |mut header| {
                for field in Field::ALL {
                    header.col(|ui| {
                        paint_header_cell(ui, field == Field::Waterfall);
                        let meta = HeaderMeta {
                            shared_host: shared_host.filter(|_| field == Field::Target),
                            waterfall_scale: scale_label
                                .as_deref()
                                .filter(|_| field == Field::Waterfall),
                        };
                        if self.header_cell(ui, field, meta, menus, result) {
                            self.sort = self.sort.toggled(field);
                        }
                    });
                }
            })
            .body(|mut body| {
                // Let the table cells handle row clicks while labels still show tooltips.
                body.ui_mut().style_mut().interaction.selectable_labels = false;
                body.rows(Layout::TABLE_ROW_HEIGHT, rows.len(), |mut row| {
                    let Some(record) = rows.get(row.index()) else {
                        return;
                    };
                    row.set_selected(selected == Some(record.id()));
                    let context = RowContext {
                        selected: selected == Some(record.id()),
                        focus: scroll_to == Some(row.index()),
                        show_host: shared_host.is_none(),
                        timeline,
                        now,
                        menus,
                    };
                    let (method, action) = show_cells(&mut row, record, context);
                    if let Some(method) = method.filter(egui::Response::clicked) {
                        self.follow_newest = false;
                        self.keyboard_row = None;
                        result.selected = Some(record.id());
                        result.opened = opens(&method);
                    }
                    if let Some(action) = action {
                        result.action = Some(action);
                    }
                    let response = row.response();
                    if response.clicked() {
                        self.keyboard_row = None;
                        result.selected = Some(record.id());
                        result.opened |= opens(&response);
                    }
                });
            });
        announce_column_handles(ui, table_id, lang);
        self.scroll_offset = body.state.clamped_offset().y;
        body.inner_rect.height()
    }

    fn apply_scroll<'a>(
        &mut self,
        table: TableBuilder<'a>,
        row_count: usize,
        scroll_to: Option<usize>,
    ) -> TableBuilder<'a> {
        let restore = self.restore_offset.take();
        if let Some(index) = scroll_to {
            table.scroll_to_row(index, None).animate_scrolling(false)
        } else if let Some(offset) = restore {
            if self.follow_newest {
                table
                    .scroll_to_row(row_count.saturating_sub(1), Some(egui::Align::BOTTOM))
                    .animate_scrolling(false)
            } else {
                table.vertical_scroll_offset(offset)
            }
        } else {
            table
        }
    }

    /// The column title, which sorts by the column when clicked, and optional
    /// header metadata (shared host on Path, timeline scale on Waterfall).
    /// Returns whether the title was clicked.
    fn header_cell(
        &self,
        ui: &mut egui::Ui,
        field: Field,
        meta: HeaderMeta<'_>,
        menus: TableMenus,
        result: &mut TableResult,
    ) -> bool {
        let lang = menus.lang;
        let secondary = ThemeTokens::for_theme(ui.ctx().theme()).text.secondary;
        let title = RichText::new(format!("{}{}", field.title(lang), self.sort.arrow(field)))
            .size(TypeScale::COLUMN_HEADER)
            .color(secondary);
        let button = egui::Button::new(title).frame(false).truncate();
        if field.is_numeric() {
            return ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(button).clicked()
                })
                .inner;
        }
        ui.add_space(field.lead());
        let clicked = ui.add(button).clicked();
        if let Some(host) = meta.shared_host {
            let label = egui::Label::new(RichText::new(host).monospace().weak())
                .truncate()
                .sense(egui::Sense::click());
            ui.add(label)
                .on_hover_text(lang.requests().tooltips.shared_host)
                .context_menu(|ui| {
                    if let Some(action) =
                        filter_menu::items(ui, FilterKey::Host, host, menus.filter_enabled, lang)
                    {
                        result.action = Some(action);
                    }
                });
        }
        if let Some(scale) = meta.waterfall_scale {
            let scale_text = RichText::new(scale)
                .monospace()
                .size(TypeScale::STATUS)
                .color(secondary);
            let galley = egui::WidgetText::from(scale_text.clone()).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Monospace,
            );
            if ui.available_width() >= galley.size().x + Space::XS {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(Space::XS);
                    ui.add(egui::Label::new(scale_text).truncate());
                });
            }
        }
        clicked
    }
}

#[derive(Clone, Copy)]
struct HeaderMeta<'a> {
    shared_host: Option<&'a str>,
    waterfall_scale: Option<&'a str>,
}

/// Names the drag handle on the right edge of each column header so
/// assistive technology reports a separator instead of an unnamed node.
/// `egui_extras` creates the handles with ids derived from `table_id`; a
/// handle it did not create is skipped.
fn announce_column_handles(ui: &egui::Ui, table_id: egui::Id, lang: Language) {
    for (index, field) in Field::ALL.into_iter().enumerate() {
        let handle = table_id.with("resize_column").with(index);
        // An unknown id would otherwise get a fresh node under the window root.
        if ui.ctx().read_response(handle).is_none() {
            continue;
        }
        ui.ctx().accesskit_node_builder(handle, |node| {
            node.set_role(egui::Role::Splitter);
            node.set_label(crate::i18n::requests::column_resize_name(
                lang,
                field.title(lang),
            ));
        });
    }
}

#[cfg(test)]
mod tests;
