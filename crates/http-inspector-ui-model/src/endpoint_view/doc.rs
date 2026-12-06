//! Value-free rows for one endpoint document.

use std::collections::BTreeMap;

use http_inspector_app::analysis::endpoint_schema::{
    BodySchema, EndpointSchema, FieldShape, TypeCounts, ValueKind,
};
use http_inspector_app::analysis::url::PathSegmentPattern;
use http_inspector_app::analysis::url_map::ViewNodeKey;

use crate::i18n::Language;

/// Presence of a field in its parent object, or array item observations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Presence {
    Always,
    Some { seen: u64, total: u64 },
    Items(u64),
}

#[must_use]
pub fn presence_label(lang: Language, seen: u64, total: u64, types: &TypeCounts) -> String {
    let base = if total == 0 || seen >= total {
        String::new()
    } else {
        match lang {
            Language::English => format!("{seen}/{total} optional"),
            Language::Korean => format!("{seen}/{total} 선택"),
        }
    };
    let mut parts = Vec::new();
    if types.count(ValueKind::Null) > 0 {
        parts.push("null");
    }
    if types.is_mixed() {
        parts.push(match lang {
            Language::English => "mixed",
            Language::Korean => "혼합",
        });
    }
    if parts.is_empty() {
        base
    } else if base.is_empty() {
        parts.join(" · ")
    } else {
        format!("{base} · {}", parts.join(" · "))
    }
}

#[must_use]
pub fn presence_text(lang: Language, presence: Presence, types: &TypeCounts) -> String {
    match presence {
        Presence::Always => presence_label(lang, 1, 1, types),
        Presence::Some { seen, total } => presence_label(lang, seen, total, types),
        Presence::Items(count) => match lang {
            Language::English => format!("{count} items"),
            Language::Korean => format!("{count}개"),
        },
    }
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

/// Extra type information shown in the presence column.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TypeTag {
    Null,
    Mixed,
}

impl FieldRow {
    /// Localized presence text for this row.
    #[must_use]
    pub fn presence_label(&self, lang: Language) -> String {
        let base = match self.presence {
            Presence::Some { seen, total } if total > 0 && seen < total => match lang {
                Language::English => format!("{seen}/{total} optional"),
                Language::Korean => format!("{seen}/{total} 선택"),
            },
            Presence::Always | Presence::Some { .. } => String::new(),
            Presence::Items(count) => {
                return match lang {
                    Language::English => format!("{count} items"),
                    Language::Korean => format!("{count}개"),
                };
            }
        };
        let tags: Vec<&str> = self
            .tags
            .iter()
            .map(|tag| match tag {
                TypeTag::Null => "null",
                TypeTag::Mixed => match lang {
                    Language::English => "mixed",
                    Language::Korean => "혼합",
                },
            })
            .collect();
        if tags.is_empty() {
            base
        } else if base.is_empty() {
            tags.join(" · ")
        } else {
            format!("{base} · {}", tags.join(" · "))
        }
    }
}

#[must_use]
pub fn field_rows(group: &BodySchema, collapse_below_depth: usize) -> Vec<FieldRow> {
    let mut rows = Vec::new();
    push_fields(group.fields(), 0, collapse_below_depth, &mut rows);
    rows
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
        tags: [
            (shape.types().count(ValueKind::Null) > 0).then_some(TypeTag::Null),
            shape.types().is_mixed().then_some(TypeTag::Mixed),
        ]
        .into_iter()
        .flatten()
        .collect(),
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
                    .map(|kind| kind.label())
                    .collect::<Vec<_>>()
                    .join(" | ")
            },
        );
        let seen = kinds.map_or(0, |items| items.values().copied().sum());
        rows.push(ParamRow {
            name: "{id}".to_owned(),
            location: location(lang, "path"),
            type_text,
            presence: ratio_label(lang, seen, schema.requests()),
        });
    }
    for (name, stats) in schema.query() {
        rows.push(ParamRow {
            name: name.clone(),
            location: location(lang, "query"),
            type_text: stats.types().summary(),
            presence: presence_label(lang, stats.seen(), schema.requests(), stats.types()),
        });
    }
    for (name, &seen) in schema.headers() {
        rows.push(ParamRow {
            name: name.clone(),
            location: location(lang, "header"),
            type_text: "—".to_owned(),
            presence: ratio_label(lang, seen, schema.requests()),
        });
    }
    for (scheme, &seen) in schema.auth() {
        rows.push(ParamRow {
            name: "Authorization".to_owned(),
            location: location(lang, "header"),
            type_text: scheme.label().to_owned(),
            presence: ratio_label(lang, seen, schema.requests()),
        });
    }
    rows
}

fn ratio_label(lang: Language, seen: u64, total: u64) -> String {
    if total == 0 || seen >= total {
        String::new()
    } else {
        match lang {
            Language::English => format!("{seen}/{total} optional"),
            Language::Korean => format!("{seen}/{total} 선택"),
        }
    }
}

fn location(lang: Language, kind: &str) -> String {
    match (lang, kind) {
        (Language::Korean, "path") => "경로",
        (Language::Korean, "query") => "쿼리",
        (Language::Korean, _) => "헤더",
        (_, "path") => "Path",
        (_, "query") => "Query",
        _ => "Header",
    }
    .to_owned()
}
