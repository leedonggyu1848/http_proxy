//! Search, error filtering and column sorting for all Map endpoint scopes.

use super::{ColumnGeometry, ColumnSpan, cell_clip};
use crate::i18n::Language;
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth};
use crate::workbench::field::{self, Field};
use crate::workbench::table_rows::{CellStyle, paint_left, paint_right};
use crate::workbench::{controls, text};
use eframe::egui::{self, accesskit};
use http_inspector_app::analysis::url_map::SortDirection;
use http_inspector_ui_model::endpoint_view::{EndpointFilter, EndpointOrder};

const fn label(order: EndpointOrder, lang: Language) -> &'static str {
    let map = lang.map();
    match order {
        EndpointOrder::Method => map.endpoint_col_method,
        EndpointOrder::Path => map.endpoint_col_endpoint,
        EndpointOrder::Requests => map.endpoint_col_requests,
        EndpointOrder::Errors => map.endpoint_col_errors,
        EndpointOrder::ErrorRate => map.endpoint_col_rate,
        EndpointOrder::Average => map.endpoint_col_average,
    }
}

pub(super) fn filters(
    ui: &mut egui::Ui,
    filter: &mut EndpointFilter,
    compact: bool,
    lang: Language,
) -> (bool, bool) {
    let map = lang.map();
    let mut changed = false;
    let mut enter = false;
    egui::Frame::new()
        .inner_margin(Layout::PANE_ROW_MARGIN)
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), Layout::INPUT_HEIGHT),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = Space::XS;
                    controls::ghost_style(ui);
                    if compact {
                        changed = sort_menu(ui, filter, lang);
                    }
                    if controls::ghost_toggle(
                        ui,
                        filter.errors_only,
                        map.endpoint_errors_only,
                        Layout::PANE_BUTTON_HEIGHT,
                    )
                    .on_hover_text(map.tooltips.endpoint_errors)
                    .clicked()
                    {
                        filter.errors_only = !filter.errors_only;
                        changed = true;
                    }
                    let hint = if compact {
                        map.endpoint_search_compact
                    } else {
                        map.endpoint_search
                    };
                    let response = field::single_line(
                        ui,
                        &mut filter.query,
                        Field::new(ui.available_width())
                            .hint(hint)
                            .search(lang.detail().tooltips.clear_filter),
                        |_| {},
                    );
                    enter = response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    changed |= response.accessible_name(map.endpoint_search).changed();
                },
            );
        });
    (changed, enter)
}

fn sort_menu(ui: &mut egui::Ui, filter: &mut EndpointFilter, lang: Language) -> bool {
    let mut changed = false;
    let _ = controls::ghost_menu(
        ui,
        text::menu_label(lang.map().endpoint_sort),
        Layout::PANE_BUTTON_HEIGHT,
        |ui| {
            for order in [
                EndpointOrder::Method,
                EndpointOrder::Path,
                EndpointOrder::Requests,
                EndpointOrder::Errors,
                EndpointOrder::ErrorRate,
                EndpointOrder::Average,
            ] {
                let active = filter.order == order;
                let mut title = label(order, lang).to_owned();
                if active {
                    title.push(' ');
                    title.push_str(filter.direction.arrow());
                }
                if ui.selectable_label(active, title).clicked() {
                    filter.sort_by(order);
                    changed = true;
                }
            }
        },
    );
    changed
}

pub(super) fn header(
    ui: &mut egui::Ui,
    cols: &ColumnGeometry,
    count: &str,
    filter: &mut EndpointFilter,
    lang: Language,
) -> bool {
    let palette = Palette::of(ui);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(cols.width, Layout::TABLE_HEADER_HEIGHT),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let painter = ui.painter();
    painter.rect_filled(rect, Radius::PANE, palette.surfaces.chrome);
    painter.hline(
        rect.x_range(),
        rect.bottom() - StrokeWidth::STRUCTURAL / 2.0,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, palette.borders.structural),
    );
    let mut clicked = None;
    for (order, cell) in [
        (EndpointOrder::Method, Some(cols.method)),
        (EndpointOrder::Path, Some(cols.endpoint)),
        (EndpointOrder::Requests, Some(cols.requests)),
        (EndpointOrder::Errors, cols.errors),
        (EndpointOrder::ErrorRate, cols.rate),
        (EndpointOrder::Average, cols.average),
    ] {
        let Some(mut span) = cell else { continue };
        let title = label(order, lang);
        let id = ui.make_persistent_id(("map-endpoint-sort", order));
        let response = ui
            .interact(cell_clip(rect, span), id, egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let active = filter.order == order;
        let style = CellStyle {
            font: fonts::column_header(),
            color: if active || response.hovered() || response.has_focus() {
                palette.text
            } else {
                palette.secondary
            },
        };
        announce_sort(ui, &response, title, active.then_some(filter.direction));
        if response.has_focus() {
            controls::paint_focus_ring(ui, response.rect.shrink(StrokeWidth::FOCUS_RING));
        }
        if response.clicked() {
            clicked = Some(order);
        }
        match order {
            EndpointOrder::Errors | EndpointOrder::ErrorRate => {
                response.on_hover_text(lang.map().tooltips.endpoint_errors);
            }
            EndpointOrder::Average => {
                response.on_hover_text(lang.map().tooltips.endpoint_average);
            }
            _ => {}
        }
        if active {
            paint_right(ui, rect, span, filter.direction.arrow(), &style);
            span.right -= Layout::CHEVRON_SIZE;
        }
        match order {
            EndpointOrder::Path => path_heading(ui, rect, span, title, count, &style),
            EndpointOrder::Method => {
                let _ = paint_left(ui, rect, span, title, &style);
            }
            _ => paint_right(ui, rect, span, title, &style),
        }
    }
    if let Some(order) = clicked {
        filter.sort_by(order);
        ui.ctx().request_repaint();
    }
    clicked.is_some()
}

fn announce_sort(
    ui: &egui::Ui,
    response: &egui::Response,
    title: &str,
    active: Option<SortDirection>,
) {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), title));
    if let Some(direction) = active {
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_sort_direction(match direction {
                SortDirection::Asc => accesskit::SortDirection::Ascending,
                SortDirection::Desc => accesskit::SortDirection::Descending,
            });
        });
    }
}

fn path_heading(
    ui: &egui::Ui,
    rect: egui::Rect,
    mut span: ColumnSpan,
    label: &str,
    count: &str,
    style: &CellStyle,
) {
    let _ = paint_left(ui, rect, span, label, style);
    let width = |text: &str, font| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, style.color)
            .size()
            .x
    };
    span.left += width(label, style.font.clone()) + Space::XS;
    if width(count, fonts::status()) <= span.width() {
        let _ = paint_left(
            ui,
            rect,
            span,
            count,
            &CellStyle {
                font: fonts::status(),
                color: Palette::of(ui).secondary,
            },
        );
    }
}
