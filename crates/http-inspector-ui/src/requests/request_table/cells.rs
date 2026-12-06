//! Row cells and cell painting of the request list.

use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use http_inspector_app::analysis::filter::{TargetParts, content_type};
use http_inspector_app::exchange::{ByteSize, Exchange, Outcome};

use super::TableMenus;
use super::columns::{Field, ROW_LEAD};
use super::method_tone::MethodTone;
use super::row_menu::row_menu;
use crate::AppAction;
use crate::i18n::Language;
use crate::requests::outcome_view::{outcome_summary, outcome_text};
use crate::requests::target_view::{host_fits, middle_ellipsis};
use crate::requests::waterfall::{self, TimelineWindow};
use crate::style::indicator;
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth, ThemeTokens};

#[derive(Clone, Copy)]
pub(super) struct RowContext {
    pub(super) selected: bool,
    pub(super) focus: bool,
    pub(super) show_host: bool,
    pub(super) timeline: Option<TimelineWindow>,
    pub(super) now: Instant,
    pub(super) menus: TableMenus,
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
pub(super) fn paint_header_cell(ui: &egui::Ui, last: bool) {
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    let band = cell_band(ui, last);
    let painter = ui.painter();
    painter.rect_filled(band, Radius::PANE, tokens.surfaces.chrome);
    painter.hline(
        band.x_range(),
        band.bottom() - 0.5,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, tokens.borders.structural),
    );
}

/// The subtle line under a row and, in the first cell of the selected row,
/// the selection bar at its left edge.
fn paint_row_cell(ui: &egui::Ui, selection_bar: bool, last: bool) {
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    let band = cell_band(ui, last);
    let painter = ui.painter();
    painter.hline(
        band.x_range(),
        band.bottom() - 0.5,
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

/// Fills a row and returns the method widget response and context action.
pub(super) fn show_cells(
    row: &mut egui_extras::TableRow<'_, '_>,
    record: &Exchange,
    context: RowContext,
) -> (Option<egui::Response>, Option<AppAction>) {
    let lang = context.menus.lang;
    let mut method = None;
    let mut action = None;
    for field in Field::ALL {
        let mut method_response = None;
        let (_, cell) = row.col(|ui| {
            paint_row_cell(
                ui,
                context.selected && field == Field::Method,
                field == Field::Waterfall,
            );
            match field {
                Field::Method => {
                    method_response = Some(method_cell(
                        ui,
                        record,
                        context.selected,
                        context.focus,
                        lang,
                    ));
                }
                Field::Target => target_cell(ui, record, context.show_host, lang),
                Field::Status => status_cell(ui, record, lang),
                Field::Type => data_cell(ui, content_type(record).unwrap_or("—")),
                Field::Size => numeric_cell(ui, &size_text(record)),
                Field::Duration => numeric_cell(ui, &duration_text(record)),
                Field::Waterfall => {
                    waterfall::paint_cell_ui(ui, record, context.timeline, context.now);
                }
            }
        });
        let cell = if field == Field::Waterfall {
            waterfall::attach_hover(cell, record, context.timeline, context.now, lang)
        } else if let Some(response) = method_response {
            method = Some(response.clone());
            cell.union(response)
        } else {
            cell
        };
        if let Some(selected_action) = row_menu(&cell, record, context.menus, field) {
            action = Some(selected_action);
        }
    }
    (method, action)
}

/// Monospace data that truncates to the cell.
fn data_cell(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).monospace()).truncate());
}

/// A number aligned to the right edge of the cell.
fn numeric_cell(ui: &mut egui::Ui, text: &str) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        data_cell(ui, text);
    });
}

/// The method, which also carries the row's keyboard focus and its screen
/// reader name.
fn method_cell(
    ui: &mut egui::Ui,
    record: &Exchange,
    selected: bool,
    focus: bool,
    lang: Language,
) -> egui::Response {
    ui.add_space(ROW_LEAD);
    ui.push_id(record.id(), |ui| {
        let response = method_text(ui, record.request().method());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::ListBoxOption,
                ui.is_enabled(),
                selected,
                format!(
                    "{} {} · {}",
                    record.request().method(),
                    record.request().target(),
                    outcome_summary(record.outcome(), lang),
                ),
            )
        });
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.clear_toggled();
            node.set_selected(selected);
        });
        if focus && !response.has_focus() {
            response.request_focus();
        }
        if response.has_focus() {
            let ring = ThemeTokens::for_theme(ui.ctx().theme()).accent.secondary;
            ui.painter().rect_stroke(
                response.rect.expand(Space::XXS),
                Radius::CONTROL,
                egui::Stroke::new(StrokeWidth::FOCUS_RING, ring),
                egui::StrokeKind::Outside,
            );
        }
        response
    })
    .inner
}

/// The method as plain clickable text. An `egui::Label` would underline
/// itself when focused, which repeats the focus ring.
fn method_text(ui: &mut egui::Ui, method: &http::Method) -> egui::Response {
    let text = method.as_str();
    let color = MethodTone::of(method).color(ui.ctx().theme());
    let galley = egui::WidgetText::from(RichText::new(text).monospace().color(color)).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        ui.available_width(),
        egui::TextStyle::Monospace,
    );
    let (rect, response) = ui.allocate_exact_size(galley.size(), egui::Sense::click());
    let elided = galley.elided;
    if ui.is_rect_visible(rect) {
        ui.painter().galley(rect.min, galley, color);
    }
    if elided {
        response.on_hover_text(text)
    } else {
        response
    }
}

/// The path, elided in the middle when it does not fit, then the host in
/// secondary text when the list shows several hosts.
fn target_cell(ui: &mut egui::Ui, record: &Exchange, show_host: bool, lang: Language) {
    let target = record.request().target();
    if let Some(original) = record.replay_of() {
        let label = crate::i18n::requests::replay_prefix(lang, original.value());
        ui.add(egui::Label::new(RichText::new(label).weak()))
            .on_hover_text(target);
    }
    let parts = TargetParts::of(target);
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let char_width = ui.fonts_mut(|fonts| fonts.glyph_width(&font, 'M'));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Widths are nonnegative and UI-sized; the cell holds only whole characters and the gap rounds up"
    )]
    let (max_chars, gap_chars) = {
        let char_width = char_width.max(1.0);
        (
            (ui.available_width() / char_width) as usize,
            (ui.spacing().item_spacing.x / char_width).ceil() as usize,
        )
    };
    let primary = middle_ellipsis(parts.primary(), max_chars);
    let host = parts
        .secondary()
        .filter(|&host| show_host && host_fits(max_chars, &primary, gap_chars, host));
    ui.add(egui::Label::new(RichText::new(primary).monospace()).truncate())
        .on_hover_text(target);
    if let Some(host) = host {
        ui.add(egui::Label::new(RichText::new(host).monospace().weak()).truncate())
            .on_hover_text(target);
    }
}

/// The status text after the failure tick, with the status class or tunnel
/// note on hover. The tick alone marks exceptions; the text keeps the
/// default color.
fn status_cell(ui: &mut egui::Ui, record: &Exchange, lang: Language) {
    let (text, tone) = outcome_text(record.outcome(), lang);
    ui.spacing_mut().item_spacing.x = Space::S;
    indicator::tick(ui, tone);
    let status = ui.add(egui::Label::new(RichText::new(text).monospace()).truncate());
    if matches!(record.outcome(), Outcome::Tunnel(_)) {
        status.on_hover_text(lang.shared().tooltips.tunnel_hint);
    } else {
        status.on_hover_text(outcome_summary(record.outcome(), lang));
    }
}

/// Target without the `http://` or `https://` prefix.
pub(super) fn target_text(record: &Exchange) -> &str {
    let target = record.request().target();
    target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("https://"))
        .unwrap_or(target)
}

/// Total time once nothing more will be observed, for sorting.
pub(super) fn duration(record: &Exchange) -> Option<Duration> {
    record.timing().complete()
}

fn size_text(record: &Exchange) -> String {
    record
        .received_bytes()
        .map_or_else(|| "—".to_owned(), |bytes| ByteSize::new(bytes).to_string())
}

fn duration_text(record: &Exchange) -> String {
    use crate::requests::outcome_view::elapsed_millis as millis;
    record.timing().complete().map_or_else(
        || format!("{:.0} ms…", millis(record.elapsed())),
        |total| format!("{:.1} ms", millis(total)),
    )
}
