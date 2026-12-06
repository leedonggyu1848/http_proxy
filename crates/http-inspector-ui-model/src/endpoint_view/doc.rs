//! Value-free rows for one endpoint document.

use std::collections::BTreeMap;

use http_inspector_app::analysis::endpoint_schema::{
    BodySchema, EndpointSchema, FieldShape, TypeCounts, ValueKind,
};
use http_inspector_app::analysis::url::{PathSegmentPattern, percent_decode_display};
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_app::exchange::AuthScheme;

use crate::i18n::map::{ParamLocation, endpoint_items, endpoint_optional, endpoint_param_location};
use crate::i18n::{Language, domain};

/// Presence of a field in its parent object, or array item observations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Presence {
    Some { seen: u64, total: u64 },
    Items(u64),
}

/// Extra type information shown in the presence column.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TypeTag {
    Null,
    Mixed,
}

fn type_tags(types: &TypeCounts) -> Vec<TypeTag> {
    let mut tags = Vec::new();
    if types.count(ValueKind::Null) > 0 {
        tags.push(TypeTag::Null);
    }
    if types.is_mixed() {
        tags.push(TypeTag::Mixed);
    }
    tags
}

/// Formats presence counts and optional type tags for the presence column.
#[must_use]
pub fn format_presence(lang: Language, presence: Presence, tags: &[TypeTag]) -> String {
    let base = match presence {
        Presence::Some { seen, total } if total > 0 && seen < total => {
            endpoint_optional(lang, seen, total)
        }
        Presence::Some { .. } => String::new(),
        Presence::Items(count) => return endpoint_items(lang, count),
    };
    let mut parts: Vec<&str> = Vec::with_capacity(tags.len() + 1);
    if !base.is_empty() {
        parts.push(base.as_str());
    }
    let mixed = lang.map().endpoint_mixed;
    for tag in tags {
        parts.push(match tag {
            TypeTag::Null => "null",
            TypeTag::Mixed => mixed,
        });
    }
    parts.join(" · ")
}

/// Localized presence label for a field or parameter with observed types.
#[must_use]
pub fn presence_label(lang: Language, seen: u64, total: u64, types: &TypeCounts) -> String {
    format_presence(lang, Presence::Some { seen, total }, &type_tags(types))
}

/// Localized optional presence label for an item without value type tags.
#[must_use]
pub fn ratio_label(lang: Language, seen: u64, total: u64) -> String {
    format_presence(lang, Presence::Some { seen, total }, &[])
}

/// One response status, combining all content types for its count.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StatusTab {
    pub status: u16,
    pub bodies: u64,
    pub is_error: bool,
}

#[must_use]
pub fn response_statuses(schema: &EndpointSchema) -> Vec<StatusTab> {
    let mut counts = BTreeMap::<u16, u64>::new();
    for (key, group) in schema.responses() {
        let count = counts.entry(key.status).or_default();
        *count = count.saturating_add(group.bodies());
    }
    counts
        .into_iter()
        .map(|(status, bodies)| StatusTab {
            status,
            bodies,
            is_error: status >= 400,
        })
        .collect()
}

/// Most common response status; ties choose the lower code.
#[must_use]
pub fn default_status(schema: &EndpointSchema) -> Option<u16> {
    response_statuses(schema)
        .into_iter()
        .max_by(|a, b| {
            a.bodies
                .cmp(&b.bodies)
                .then_with(|| b.status.cmp(&a.status))
        })
        .map(|tab| tab.status)
}

/// One flattened body field, with its parent's presence denominator.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FieldRow {
    pub depth: usize,
    pub name: String,
    pub type_text: String,
    pub presence: Presence,
    pub tags: Vec<TypeTag>,
    pub expandable: bool,
    pub default_open: bool,
}

impl FieldRow {
    /// Localized presence text for this row.
    #[must_use]
    pub fn presence_label(&self, lang: Language) -> String {
        format_presence(lang, self.presence, &self.tags)
    }
}

/// Flattens structured body fields in pre-order for the field table.
/// When the root value includes any non-object type, emits a `$` root row first.
#[must_use]
pub fn field_rows(group: &BodySchema, collapse_below_depth: usize) -> Vec<FieldRow> {
    let root = group.fields();
    if root.seen() == 0 {
        return Vec::new();
    }
    let mut rows = Vec::new();
    let root_is_non_object = root
        .types()
        .kinds()
        .keys()
        .any(|kind| *kind != ValueKind::Object);
    if root_is_non_object {
        push_field(
            "$",
            root,
            0,
            Presence::Some {
                seen: root.seen(),
                total: root.seen(),
            },
            collapse_below_depth,
            &mut rows,
        );
    } else {
        push_fields(root, 0, collapse_below_depth, &mut rows);
    }
    rows
}

/// Returns `(total_omitted_fields, any_depth_limited)` across a field tree.
#[must_use]
pub fn field_limits(shape: &FieldShape) -> (u64, bool) {
    let mut omitted = shape.omitted_fields();
    let mut depth_limited = shape.depth_limited();
    for child in shape.fields().values() {
        let (child_omitted, child_limited) = field_limits(child);
        omitted = omitted.saturating_add(child_omitted);
        depth_limited |= child_limited;
    }
    if let Some(items) = shape.items() {
        let (item_omitted, item_limited) = field_limits(items);
        omitted = omitted.saturating_add(item_omitted);
        depth_limited |= item_limited;
    }
    (omitted, depth_limited)
}

fn push_fields(
    parent: &FieldShape,
    depth: usize,
    collapse_below_depth: usize,
    rows: &mut Vec<FieldRow>,
) {
    for (name, shape) in parent.fields() {
        push_field(
            name,
            shape,
            depth,
            Presence::Some {
                seen: shape.seen(),
                total: parent.object_count(),
            },
            collapse_below_depth,
            rows,
        );
    }
}

fn push_field(
    name: &str,
    shape: &FieldShape,
    depth: usize,
    presence: Presence,
    collapse_below_depth: usize,
    rows: &mut Vec<FieldRow>,
) {
    rows.push(FieldRow {
        depth,
        name: name.to_owned(),
        type_text: shape.types().summary(),
        presence,
        tags: type_tags(shape.types()),
        expandable: !shape.fields().is_empty() || shape.items().is_some(),
        default_open: depth < collapse_below_depth,
    });
    push_fields(shape, depth + 1, collapse_below_depth, rows);
    if let Some(items) = shape.items() {
        push_field(
            "[ ]",
            items,
            depth + 1,
            Presence::Items(items.seen()),
            collapse_below_depth,
            rows,
        );
    }
}

/// One path, query or header parameter. Only names, types and counts are retained.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParamRow {
    pub name: String,
    pub location: String,
    pub type_text: String,
    pub presence: String,
}

#[must_use]
pub fn param_rows(schema: &EndpointSchema, key: &ViewNodeKey, lang: Language) -> Vec<ParamRow> {
    let mut rows = Vec::new();
    let path_loc = endpoint_param_location(lang, ParamLocation::Path);
    let query_loc = endpoint_param_location(lang, ParamLocation::Query);
    let header_loc = endpoint_param_location(lang, ParamLocation::Header);
    for (position, part) in key.path.iter().enumerate() {
        if !matches!(part, PathSegmentPattern::FoldedId) {
            continue;
        }
        let kinds = schema.path_ids().get(&position);
        let type_text = kinds.map_or_else(
            || "—".to_owned(),
            |items| {
                items
                    .keys()
                    .map(|kind| domain::id_kind(lang, *kind))
                    .collect::<Vec<_>>()
                    .join(" | ")
            },
        );
        let seen = kinds.map_or(0, |items| items.values().copied().sum());
        rows.push(ParamRow {
            name: "{id}".to_owned(),
            location: path_loc.to_owned(),
            type_text,
            presence: ratio_label(lang, seen, schema.requests()),
        });
    }
    for (name, stats) in schema.query() {
        rows.push(ParamRow {
            name: percent_decode_display(name),
            location: query_loc.to_owned(),
            type_text: stats.types().summary(),
            presence: presence_label(lang, stats.seen(), schema.requests(), stats.types()),
        });
    }
    for (name, &seen) in schema.headers() {
        rows.push(ParamRow {
            name: name.clone(),
            location: header_loc.to_owned(),
            type_text: "—".to_owned(),
            presence: ratio_label(lang, seen, schema.requests()),
        });
    }
    for (&scheme, &seen) in schema.auth() {
        let name = match scheme {
            AuthScheme::Cookie => "Cookie",
            AuthScheme::ProxyAuthorization => "Proxy-Authorization",
            AuthScheme::ApiKey => "API Key",
            _ => "Authorization",
        };
        rows.push(ParamRow {
            name: name.to_owned(),
            location: header_loc.to_owned(),
            type_text: scheme.label().to_owned(),
            presence: ratio_label(lang, seen, schema.requests()),
        });
    }
    rows
}
