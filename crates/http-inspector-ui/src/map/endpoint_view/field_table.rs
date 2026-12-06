//! Structured field table and multipart part table for one request or response
//! body group (D2, D8, D15, D18, D23, D24).

use eframe::egui::{self, RichText};
use http_inspector_app::analysis::endpoint_schema::BodySchema;
use http_inspector_ui_model::endpoint_view::doc::{
    FieldRow, field_limits, field_rows, ratio_label,
};

use super::{
    CellStyle, ColumnSpan, omitted_note, padded_block, paint_left, paint_row_divider,
    paint_table_header,
};
use crate::i18n::{self, Language, domain, map::OmittedItem};
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space};
use crate::workbench::tree::{self, Disclosure, TreeRow};

/// Nesting depths at or below this threshold start collapsed.
const COLLAPSE_BELOW_DEPTH: usize = 2;

/// Renders body exception notices (if any), the field tree table, and any
/// multipart part table for `group`.
pub(super) fn show(ui: &mut egui::Ui, group: &BodySchema, salt: &str, lang: Language) {
    render_body_notices(ui, group, lang);
    render_fields(ui, group, salt, lang);
    render_parts(ui, group, lang);
}

fn render_body_notices(ui: &mut egui::Ui, group: &BodySchema, lang: Language) {
    let map_text = lang.map();
    let mut parts = Vec::new();
    let counts = [
        (group.empty(), map_text.endpoint_empty),
        (group.unstructured(), map_text.endpoint_unstructured),
        (group.invalid(), map_text.endpoint_invalid),
    ];
    for (count, label) in counts {
        if count > 0 {
            parts.push(i18n::map::endpoint_labeled_count(lang, count, label));
        }
    }
    let excluded = group.excluded_total();
    if excluded > 0 {
        let reasons: Vec<String> = group
            .excluded()
            .iter()
            .map(|(reason, count)| format!("{} {count}", domain::exclusion_reason(lang, *reason)))
            .collect();
        parts.push(i18n::map::endpoint_excluded_reasons(
            lang, excluded, &reasons,
        ));
    }
    if parts.is_empty() {
        return;
    }
    let palette = Palette::of(ui);
    let color = if excluded > 0 {
        palette.warning
    } else {
        palette.secondary
    };
    padded_block(ui, 0.0, Space::XS, |ui| {
        ui.add(
            egui::Label::new(
                RichText::new(parts.join(" · "))
                    .font(fonts::status())
                    .color(color),
            )
            .wrap(),
        );
    });
}

fn render_fields(ui: &mut egui::Ui, group: &BodySchema, salt: &str, lang: Language) {
    let rows = field_rows(group, COLLAPSE_BELOW_DEPTH);
    if rows.is_empty() {
        return;
    }
    let map_text = lang.map();
    let cols = FieldGeometry::for_width(ui.available_width(), tree::content_left(0));
    paint_table_header(
        ui,
        cols.width,
        &[
            (cols.field, map_text.endpoint_col_field),
            (cols.type_col, map_text.endpoint_col_type),
            (cols.presence, map_text.endpoint_col_presence),
        ],
    );

    let mut path_stack: Vec<&str> = Vec::new();
    let mut collapsed_depth: Option<usize> = None;
    for row in &rows {
        if collapsed_depth.is_some_and(|depth| row.depth > depth) {
            continue;
        }
        collapsed_depth = None;
        path_stack.truncate(row.depth);
        path_stack.push(row.name.as_str());

        let id = ui.make_persistent_id((salt, &path_stack));
        let mut open = if row.expandable {
            ui.data_mut(|data| *data.get_persisted_mut_or(id, row.default_open))
        } else {
            false
        };
        let toggled = paint_field_row(ui, row, open, &cols, lang);
        if row.expandable {
            if toggled {
                open = !open;
                ui.data_mut(|data| data.insert_persisted(id, open));
                ui.ctx().request_repaint();
            }
            if !open {
                collapsed_depth = Some(row.depth);
            }
        }
    }

    let (omitted, depth_limited) = field_limits(group.fields());
    omitted_note(ui, omitted, OmittedItem::Field, lang);
    if depth_limited {
        padded_block(ui, Space::XS, 0.0, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(map_text.endpoint_depth_limited)
                        .font(fonts::status())
                        .color(Palette::of(ui).secondary),
                )
                .wrap(),
            );
        });
    }
}

fn paint_field_row(
    ui: &mut egui::Ui,
    row: &FieldRow,
    open: bool,
    cols: &FieldGeometry,
    lang: Language,
) -> bool {
    let palette = Palette::of(ui);
    let presence = row.presence_label(lang);
    let mut tree_row =
        TreeRow::new(row.depth, &row.name).disclosure(Disclosure::new(row.expandable, open));
    if row.expandable {
        tree_row = tree_row.clickable();
    }

    let mut elided = false;
    let shown = tree::row(ui, tree_row, |ui| {
        let indent = tree::content_left(row.depth);
        let row_left = ui.max_rect().left() - indent;
        let row_rect = egui::Rect::from_min_size(
            egui::pos2(row_left, ui.max_rect().top()),
            egui::vec2(cols.width, Layout::TREE_ROW_HEIGHT),
        );
        let field_span = ColumnSpan {
            left: indent,
            right: (cols.type_col.left - Space::S).max(indent + 1.0),
        };
        let name_style = CellStyle {
            font: fonts::data(),
            color: palette.text,
        };
        let type_style = CellStyle {
            font: fonts::data(),
            color: palette.secondary,
        };
        let presence_style = CellStyle {
            font: fonts::status(),
            color: palette.secondary,
        };
        elided |= paint_left(ui, row_rect, field_span, &row.name, &name_style);
        elided |= paint_left(ui, row_rect, cols.type_col, &row.type_text, &type_style);
        elided |= paint_left(ui, row_rect, cols.presence, &presence, &presence_style);
    });
    if ui.is_rect_visible(shown.response.rect) {
        paint_row_divider(ui, shown.response.rect);
    }
    let clicked = shown.response.clicked();
    if elided {
        let tooltip = if presence.is_empty() {
            format!("{} · {}", row.name, row.type_text)
        } else {
            format!("{} · {} · {presence}", row.name, row.type_text)
        };
        let _ = shown.response.on_hover_text(tooltip);
    }
    row.expandable && (clicked || shown.toggled)
}

fn render_parts(ui: &mut egui::Ui, group: &BodySchema, lang: Language) {
    if group.parts().is_empty() {
        return;
    }
    let map_text = lang.map();
    let cols = FieldGeometry::for_width(ui.available_width(), Space::MD);
    paint_table_header(
        ui,
        cols.width,
        &[
            (cols.field, map_text.endpoint_col_part),
            (cols.type_col, map_text.endpoint_col_type),
            (cols.presence, map_text.endpoint_col_presence),
        ],
    );
    let palette = Palette::of(ui);
    let name_style = CellStyle {
        font: fonts::data(),
        color: palette.text,
    };
    let type_style = CellStyle {
        font: fonts::data(),
        color: palette.secondary,
    };
    let presence_style = CellStyle {
        font: fonts::status(),
        color: palette.secondary,
    };
    for (name, part) in group.parts() {
        let kind = if part.files() > 0 {
            map_text.endpoint_file
        } else {
            map_text.endpoint_field
        };
        let types: Vec<&str> = part.content_types().keys().map(String::as_str).collect();
        let type_text = if types.is_empty() {
            kind.to_owned()
        } else {
            format!("{kind} · {}", types.join(", "))
        };
        let presence = ratio_label(lang, part.seen(), group.part_samples());
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(cols.width, Layout::TREE_ROW_HEIGHT),
            egui::Sense::hover(),
        );
        if !ui.is_rect_visible(rect) {
            continue;
        }
        paint_row_divider(ui, rect);
        let mut elided = paint_left(ui, rect, cols.field, name, &name_style);
        elided |= paint_left(ui, rect, cols.type_col, &type_text, &type_style);
        elided |= paint_left(ui, rect, cols.presence, &presence, &presence_style);
        if elided {
            let tooltip = if presence.is_empty() {
                format!("{name} · {type_text}")
            } else {
                format!("{name} · {type_text} · {presence}")
            };
            let _ = response.on_hover_text(tooltip);
        }
    }
    omitted_note(ui, group.omitted_parts(), OmittedItem::Part, lang);
}

struct FieldGeometry {
    field: ColumnSpan,
    type_col: ColumnSpan,
    presence: ColumnSpan,
    width: f32,
}

impl FieldGeometry {
    fn for_width(available_width: f32, left_pad: f32) -> Self {
        let cfg = Layout::ENDPOINT_FIELD_COLUMNS;
        let right_pad = Space::MD;
        let gap = Space::S;
        let chrome = gap.mul_add(2.0, left_pad + right_pad);
        let min_width = chrome + cfg.field_min + cfg.type_min + cfg.presence_min;
        let width = available_width.max(min_width);
        let inner = width - chrome;

        let presence_w = (inner * 0.34).clamp(cfg.presence_min, cfg.presence_max);
        let type_w = (inner * 0.26).clamp(cfg.type_min, cfg.type_max);
        let field_w = (inner - type_w - presence_w).max(cfg.field_min);

        let field = ColumnSpan {
            left: left_pad,
            right: left_pad + field_w,
        };
        let type_col = ColumnSpan {
            left: field.right + gap,
            right: field.right + gap + type_w,
        };
        let presence = ColumnSpan {
            left: type_col.right + gap,
            right: width - right_pad,
        };
        Self {
            field,
            type_col,
            presence,
            width,
        }
    }
}
