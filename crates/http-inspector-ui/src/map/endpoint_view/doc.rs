//! Parameter table, request body selector, and response status selector for an
//! endpoint document (D1, D2, D4, D15, D18, D23, D25).

use eframe::egui::{self, RichText};
use http_inspector_app::analysis::endpoint_schema::{BodySchema, EndpointSchema};
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_ui_model::endpoint_view::doc::{
    ParamRow, StatusTab, default_status, param_rows, response_statuses,
};

use super::segmented::{SegmentItem, pane_segmented, segmented_width};
use super::{
    CellStyle, ColumnSpan, field_table, omitted_note, padded_block, paint_left, paint_row_divider,
    paint_table_header, section_heading,
};
use crate::i18n::{self, Language, map::OmittedItem};
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, Tone};
use crate::workbench::controls;

/// Renders the parameter section (`path`, `query`, `header`, and auth schemes).
pub(super) fn show_parameters(
    ui: &mut egui::Ui,
    key: &ViewNodeKey,
    schema: &EndpointSchema,
    lang: Language,
) {
    let map_text = lang.map();
    let rows = param_rows(schema, key, lang);
    if rows.is_empty() && schema.omitted_query() == 0 && schema.omitted_headers() == 0 {
        inline_empty_section(ui, map_text.endpoint_parameters, map_text.endpoint_none);
        return;
    }

    padded_block(ui, Space::SM, Space::XS, |ui| {
        section_heading(ui, map_text.endpoint_parameters);
    });
    if !rows.is_empty() {
        let cols = ParamGeometry::for_width(ui.available_width());
        paint_table_header(
            ui,
            cols.width,
            &[
                (cols.name, map_text.endpoint_col_name),
                (cols.location, map_text.endpoint_col_location),
                (cols.type_col, map_text.endpoint_col_type),
                (cols.presence, map_text.endpoint_col_presence),
            ],
        );
        for row in &rows {
            paint_param_row(ui, row, &cols);
        }
    }
    omitted_note(ui, schema.omitted_query(), OmittedItem::Query, lang);
    omitted_note(ui, schema.omitted_headers(), OmittedItem::Header, lang);
}

/// Renders the request body section: inline `None` when absent, or a
/// Content-Type selector followed by its field/part table.
pub(super) fn show_request_body(
    ui: &mut egui::Ui,
    key: &ViewNodeKey,
    method: &str,
    schema: &EndpointSchema,
    salt: &str,
    lang: Language,
) {
    let map_text = lang.map();
    if schema.request_bodies().is_empty() {
        inline_empty_section(ui, map_text.endpoint_request_body, map_text.endpoint_none);
        omitted_note(ui, schema.omitted_groups(), OmittedItem::BodyGroup, lang);
        return;
    }

    let entries: Vec<(&str, &BodySchema)> = schema
        .request_bodies()
        .iter()
        .map(|(ct, group)| (ct.as_str(), group))
        .collect();
    let state_id = ui.make_persistent_id(("map-endpoint-req-ct", key, method));
    let selected_ct = resolve_content_type(ui, state_id, &entries);
    let Some((_, group)) = entries.iter().find(|(ct, _)| *ct == selected_ct).copied() else {
        return;
    };

    padded_block(ui, Space::SM, Space::XS, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::XS);
            section_heading(ui, map_text.endpoint_request_body);
            render_content_type_picker(
                ui,
                map_text.endpoint_request_body,
                state_id,
                &selected_ct,
                &entries,
            );
        });
    });

    field_table::show(ui, group, &format!("{salt}/req/{selected_ct}"), lang);
    if schema.requests_without_body() > 0 {
        padded_block(ui, Space::XS, 0.0, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(i18n::map::endpoint_requests_without_body(
                        lang,
                        schema.requests_without_body(),
                    ))
                    .font(fonts::status())
                    .color(Palette::of(ui).secondary),
                )
                .wrap(),
            );
        });
    }
    omitted_note(ui, schema.omitted_groups(), OmittedItem::BodyGroup, lang);
}

/// Renders the responses section: status segmented control (`[200 | ▍502]`),
/// optional Content-Type menu, and the selected response's field/part table.
pub(super) fn show_responses(
    ui: &mut egui::Ui,
    key: &ViewNodeKey,
    method: &str,
    schema: &EndpointSchema,
    salt: &str,
    lang: Language,
) {
    let map_text = lang.map();
    let statuses = response_statuses(schema);
    if statuses.is_empty() {
        inline_empty_section(
            ui,
            map_text.endpoint_responses,
            map_text.endpoint_no_responses,
        );
        return;
    }

    let status_id = ui.make_persistent_id(("map-endpoint-resp-status", key, method));
    let stored = ui.data(|data| data.get_temp::<u16>(status_id));
    let mut selected_status = stored
        .filter(|code| statuses.iter().any(|tab| tab.status == *code))
        .or_else(|| default_status(schema))
        .unwrap_or_else(|| statuses.first().map_or(0, |tab| tab.status));

    let ct_entries: Vec<(&str, &BodySchema)> = schema
        .responses()
        .iter()
        .filter(|(resp_key, _)| resp_key.status == selected_status)
        .map(|(resp_key, group)| (resp_key.content_type.as_str(), group))
        .collect();
    let ct_id = ui.make_persistent_id(("map-endpoint-resp-ct", key, method, selected_status));
    let selected_ct = resolve_content_type(ui, ct_id, &ct_entries);

    padded_block(ui, Space::SM, Space::XS, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::XS);
            section_heading(ui, map_text.endpoint_responses);
            if let Some(next_status) =
                status_segmented(ui, map_text.endpoint_responses, selected_status, &statuses)
            {
                selected_status = next_status;
                ui.data_mut(|data| data.insert_temp(status_id, next_status));
                ui.ctx().request_repaint();
            }
            if !ct_entries.is_empty() {
                render_response_content_type(ui, ct_id, &selected_ct, &ct_entries);
            }
        });
    });

    let active_entries: Vec<(&str, &BodySchema)> = schema
        .responses()
        .iter()
        .filter(|(resp_key, _)| resp_key.status == selected_status)
        .map(|(resp_key, group)| (resp_key.content_type.as_str(), group))
        .collect();
    let active_ct_id =
        ui.make_persistent_id(("map-endpoint-resp-ct", key, method, selected_status));
    let active_ct = resolve_content_type(ui, active_ct_id, &active_entries);
    if let Some((_, group)) = active_entries
        .iter()
        .find(|(ct, _)| *ct == active_ct)
        .copied()
    {
        field_table::show(
            ui,
            group,
            &format!("{salt}/res/{selected_status}/{active_ct}"),
            lang,
        );
    }
}

fn inline_empty_section(ui: &mut egui::Ui, title: &str, empty_label: &str) {
    padded_block(ui, Space::SM, Space::XS, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::XXS);
            section_heading(ui, title);
            ui.add(
                egui::Label::new(
                    RichText::new(empty_label)
                        .font(fonts::status())
                        .color(Palette::of(ui).secondary),
                )
                .selectable(false),
            );
        });
    });
}

fn resolve_content_type(
    ui: &egui::Ui,
    state_id: egui::Id,
    entries: &[(&str, &BodySchema)],
) -> String {
    let stored = ui.data(|data| data.get_temp::<String>(state_id));
    if let Some(ct) = stored
        && entries.iter().any(|(candidate, _)| *candidate == ct)
    {
        return ct;
    }
    entries
        .iter()
        .max_by(|(a_ct, a_group), (b_ct, b_group)| {
            a_group
                .bodies()
                .cmp(&b_group.bodies())
                .then_with(|| b_ct.cmp(a_ct))
        })
        .map_or_else(String::new, |(ct, _)| (*ct).to_owned())
}

fn render_content_type_picker(
    ui: &mut egui::Ui,
    label: &str,
    state_id: egui::Id,
    selected_ct: &str,
    entries: &[(&str, &BodySchema)],
) {
    let Some((_, current_group)) = entries.iter().find(|(ct, _)| *ct == selected_ct) else {
        return;
    };
    if entries.len() == 1 {
        paint_content_type_meta(ui, selected_ct, current_group.bodies());
        return;
    }
    let items: Vec<SegmentItem<'_>> = entries
        .iter()
        .map(|(ct, _)| SegmentItem {
            text: ct,
            tone: None,
        })
        .collect();
    let fits = entries.len() <= 3 && segmented_width(ui, &items) <= ui.available_width();
    if fits {
        if let Some(chosen_idx) = pane_segmented(
            ui,
            label,
            entries
                .iter()
                .position(|(ct, _)| *ct == selected_ct)
                .unwrap_or(0),
            &items,
        ) && let Some(&(chosen_ct, _)) = entries.get(chosen_idx)
        {
            ui.data_mut(|data| data.insert_temp(state_id, chosen_ct.to_owned()));
            ui.ctx().request_repaint();
        }
        ui.add(
            egui::Label::new(
                RichText::new(current_group.bodies().to_string())
                    .font(fonts::status())
                    .color(Palette::of(ui).secondary),
            )
            .selectable(false),
        );
    } else {
        render_content_type_menu(ui, state_id, selected_ct, current_group.bodies(), entries);
    }
}

fn render_response_content_type(
    ui: &mut egui::Ui,
    state_id: egui::Id,
    selected_ct: &str,
    entries: &[(&str, &BodySchema)],
) {
    let Some((_, current_group)) = entries.iter().find(|(ct, _)| *ct == selected_ct) else {
        return;
    };
    if entries.len() == 1 {
        paint_content_type_meta(ui, selected_ct, current_group.bodies());
    } else {
        render_content_type_menu(ui, state_id, selected_ct, current_group.bodies(), entries);
    }
}

fn paint_content_type_meta(ui: &mut egui::Ui, content_type: &str, bodies: u64) {
    ui.add(
        egui::Label::new(
            RichText::new(format!("{content_type} · {bodies}"))
                .font(fonts::status())
                .color(Palette::of(ui).secondary),
        )
        .selectable(false),
    );
}

fn render_content_type_menu(
    ui: &mut egui::Ui,
    state_id: egui::Id,
    selected_ct: &str,
    bodies: u64,
    entries: &[(&str, &BodySchema)],
) {
    let label = RichText::new(format!("{selected_ct} · {bodies} ▾"))
        .font(fonts::status())
        .color(Palette::of(ui).secondary);
    let _ = controls::ghost_menu(ui, label, Layout::PANE_BUTTON_HEIGHT, |ui| {
        for &(ct, group) in entries {
            let item_label = format!("{ct} · {}", group.bodies());
            if ui.selectable_label(ct == selected_ct, item_label).clicked() {
                ui.data_mut(|data| data.insert_temp(state_id, ct.to_owned()));
                ui.close();
                ui.ctx().request_repaint();
            }
        }
    });
}

fn status_segmented(
    ui: &mut egui::Ui,
    label: &str,
    selected: u16,
    statuses: &[StatusTab],
) -> Option<u16> {
    let labels: Vec<String> = statuses.iter().map(|tab| tab.status.to_string()).collect();
    let items: Vec<SegmentItem<'_>> = statuses
        .iter()
        .zip(&labels)
        .map(|(tab, text)| SegmentItem {
            text: text.as_str(),
            tone: status_tick_tone(tab.status),
        })
        .collect();
    let current_idx = statuses
        .iter()
        .position(|tab| tab.status == selected)
        .unwrap_or(0);
    pane_segmented(ui, label, current_idx, &items)
        .and_then(|idx| statuses.get(idx).map(|tab| tab.status))
}

const fn status_tick_tone(status: u16) -> Option<Tone> {
    match status {
        400..=499 => Some(Tone::Warning),
        500..=599 => Some(Tone::Danger),
        _ => None,
    }
}

struct ParamGeometry {
    name: ColumnSpan,
    location: ColumnSpan,
    type_col: ColumnSpan,
    presence: ColumnSpan,
    width: f32,
}

impl ParamGeometry {
    fn for_width(available_width: f32) -> Self {
        let cfg = Layout::ENDPOINT_PARAM_COLUMNS;
        let pad = Space::MD;
        let gap = Space::S;
        let chrome = gap.mul_add(3.0, pad * 2.0);
        let min_width = chrome + cfg.name_min + cfg.location + cfg.type_min + cfg.presence_min;
        let width = available_width.max(min_width);
        let inner = width - chrome;

        let presence_w = (inner * 0.28).clamp(cfg.presence_min, cfg.presence_max);
        let type_w = (inner * 0.24).clamp(cfg.type_min, cfg.type_max);
        let location_w = cfg.location;
        let name_w = (inner - location_w - type_w - presence_w).max(cfg.name_min);

        let name = ColumnSpan {
            left: pad,
            right: pad + name_w,
        };
        let location = ColumnSpan {
            left: name.right + gap,
            right: name.right + gap + location_w,
        };
        let type_col = ColumnSpan {
            left: location.right + gap,
            right: location.right + gap + type_w,
        };
        let presence = ColumnSpan {
            left: type_col.right + gap,
            right: width - pad,
        };
        Self {
            name,
            location,
            type_col,
            presence,
            width,
        }
    }
}

fn paint_param_row(ui: &mut egui::Ui, row: &ParamRow, cols: &ParamGeometry) {
    let palette = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(cols.width, Layout::TREE_ROW_HEIGHT),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    paint_row_divider(ui, rect);
    let name_style = CellStyle {
        font: fonts::data(),
        color: palette.text,
    };
    let meta_style = CellStyle {
        font: fonts::status(),
        color: palette.secondary,
    };
    let type_style = CellStyle {
        font: fonts::data(),
        color: palette.secondary,
    };
    let mut elided = paint_left(ui, rect, cols.name, &row.name, &name_style);
    elided |= paint_left(ui, rect, cols.location, &row.location, &meta_style);
    elided |= paint_left(ui, rect, cols.type_col, &row.type_text, &type_style);
    elided |= paint_left(ui, rect, cols.presence, &row.presence, &meta_style);
    if elided {
        let tooltip = if row.presence.is_empty() {
            format!("{} · {} · {}", row.name, row.location, row.type_text)
        } else {
            format!(
                "{} · {} · {} · {}",
                row.name, row.location, row.type_text, row.presence
            )
        };
        let _ = response.on_hover_text(tooltip);
    }
}
