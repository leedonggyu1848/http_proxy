//! Endpoint document section of the Map detail pane: header, evidence line,
//! parameter table, request body, and response body views for the selected
//! `(method, path)` endpoint.
//!
//! Privacy invariant: this view renders only names, types, formats, and counts
//! from [`EndpointSchema`]. The schema holds no query, header, cookie,
//! credential, or body value, so none can appear here.

mod doc;
mod field_table;
mod segmented;

use eframe::egui::{self, RichText};
use http::Method;
use http_inspector_app::analysis::endpoint_schema::{EndpointSchema, EndpointSchemas};
use http_inspector_app::analysis::url_map::{RequestScope, ViewNodeKey};

use super::MapAction;
use super::endpoint_cache::SelectedEndpoint;
use crate::i18n::{self, Language, map::OmittedItem};
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth};
use crate::workbench::controls;

/// Renders the selected endpoint's document and returns a `Show in Requests` action.
pub(super) fn show(
    ui: &mut egui::Ui,
    selected: Option<SelectedEndpoint<'_>>,
    schemas: &EndpointSchemas,
    lang: Language,
) -> Option<MapAction> {
    let skipped = schemas
        .skipped_requests()
        .saturating_add(schemas.omitted_endpoints());
    if selected.is_none() && skipped == 0 {
        return None;
    }
    let palette = Palette::of(ui);
    let mut action = None;

    ui.spacing_mut().item_spacing.y = 0.0;
    if skipped > 0 {
        padded_block(ui, Space::XS, 0.0, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(i18n::map::analysis_skipped(lang, skipped))
                        .font(fonts::status())
                        .color(palette.warning),
                )
                .wrap(),
            );
        });
    }
    if let Some(selected) = selected {
        action = render_document(ui, selected, lang);
    }
    action
}

fn render_document(
    ui: &mut egui::Ui,
    SelectedEndpoint {
        key,
        method,
        schema,
        paths,
    }: SelectedEndpoint<'_>,
    lang: Language,
) -> Option<MapAction> {
    let salt = format!("{}#{method}", key.display_url());
    let action = render_doc_header(ui, key, method, lang);
    render_evidence(ui, schema, paths, lang);
    doc::show_parameters(ui, key, schema, lang);
    doc::show_request_body(ui, key, method, schema, &salt, lang);
    doc::show_responses(ui, key, method, schema, &salt, lang);
    ui.add_space(Space::SM);
    action
}

fn render_doc_header(
    ui: &mut egui::Ui,
    key: &ViewNodeKey,
    method: &str,
    lang: Language,
) -> Option<MapAction> {
    let map_text = lang.map();
    let heading = format!("{method} {}", display_path(key));
    let parsed_method = Method::from_bytes(method.as_bytes()).ok();

    padded_block(ui, Space::SM, Space::XXS, |ui| {
        let clicked = ui
            .allocate_ui_with_layout(
                egui::vec2(ui.available_width(), Layout::PANE_BUTTON_HEIGHT),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    controls::ghost_style(ui);
                    let clicked = if parsed_method.is_some() {
                        let full_width = controls::button_width(ui, map_text.show_in_requests);
                        let compact = ui.available_width()
                            < full_width + Layout::ENDPOINT_DOC_TITLE_MIN_WIDTH;
                        let label = if compact {
                            map_text.show_in_requests_compact
                        } else {
                            map_text.show_in_requests
                        };
                        let button = ui.add(controls::ghost(label, Layout::PANE_BUTTON_HEIGHT));
                        if compact {
                            ui.ctx().accesskit_node_builder(button.id, |node| {
                                node.set_label(map_text.show_in_requests);
                            });
                        }
                        button
                            .on_hover_text(map_text.tooltips.show_endpoint_in_requests_hint)
                            .clicked()
                    } else {
                        false
                    };
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&heading)
                                    .font(fonts::data())
                                    .color(Palette::of(ui).text),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&heading);
                    });
                    clicked
                },
            )
            .inner;
        clicked
            .then_some(parsed_method)
            .flatten()
            .map(|parsed| MapAction::ShowInRequests(RequestScope::endpoint(key.clone(), parsed)))
    })
}

fn render_evidence(ui: &mut egui::Ui, schema: &EndpointSchema, paths: usize, lang: Language) {
    let summary = i18n::map::endpoint_evidence(
        lang,
        schema.requests(),
        schema.structured_bodies(),
        schema.excluded_bodies(),
        schema.missing_responses(),
        paths,
    );
    padded_block(ui, 0.0, Space::XS, |ui| {
        ui.add(
            egui::Label::new(
                RichText::new(summary)
                    .font(fonts::status())
                    .color(Palette::of(ui).secondary),
            )
            .wrap(),
        );
    });
}

fn display_path(key: &ViewNodeKey) -> String {
    if key.path.is_empty() {
        return "/".to_owned();
    }
    let mut out = String::new();
    for pattern in &key.path {
        out.push('/');
        out.push_str(&pattern.display_text());
    }
    out
}

/// Horizontal span inside a full-width document table row, relative to the row's left edge.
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

struct CellStyle {
    font: egui::FontId,
    color: egui::Color32,
}

/// Renders `add` inside a full-width frame with horizontal padding and vertical spacing.
fn padded_block<R>(
    ui: &mut egui::Ui,
    top: f32,
    bottom: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    if top > 0.0 {
        ui.add_space(top);
    }
    let inner = egui::Frame::new()
        .inner_margin(Layout::DOC_HORIZONTAL_MARGIN)
        .show(ui, add)
        .inner;
    if bottom > 0.0 {
        ui.add_space(bottom);
    }
    inner
}

/// Renders a section heading in the endpoint document (12pt strong `text.primary`).
fn section_heading(ui: &mut egui::Ui, title: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(title)
                .font(fonts::panel_title())
                .color(Palette::of(ui).text)
                .strong(),
        )
        .selectable(false),
    );
}

/// Paints a `surfaces.chrome` column header strip with a `borders.structural` bottom line (D23).
fn paint_table_header(ui: &mut egui::Ui, width: f32, columns: &[(ColumnSpan, &str)]) {
    let palette = Palette::of(ui);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, Layout::TABLE_HEADER_HEIGHT),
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
    for &(span, label) in columns {
        let _ = paint_left(ui, rect, span, label, &style);
    }
}

/// Paints a left-aligned truncated cell clipped to `span` and returns whether text was elided.
fn paint_left(
    ui: &egui::Ui,
    row_rect: egui::Rect,
    span: ColumnSpan,
    text: &str,
    style: &CellStyle,
) -> bool {
    if text.is_empty() || span.width() <= 1.0 {
        return false;
    }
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

/// Paints the 1px `borders.subtle` horizontal divider at the bottom of a table row (D23).
fn paint_row_divider(ui: &egui::Ui, rect: egui::Rect) {
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - StrokeWidth::STRUCTURAL / 2.0,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, Palette::of(ui).borders.subtle),
    );
}

/// Shows an omission note when an endpoint schema limit was hit.
fn omitted_note(ui: &mut egui::Ui, omitted: u64, item: OmittedItem, lang: Language) {
    if omitted > 0 {
        padded_block(ui, Space::XS, 0.0, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(i18n::map::endpoint_omitted_note(lang, omitted, item))
                        .font(fonts::status())
                        .color(Palette::of(ui).secondary),
                )
                .wrap(),
            );
        });
    }
}
