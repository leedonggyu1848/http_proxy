//! Endpoint list for a projected URL map subtree.

use std::collections::BTreeMap;

use http_inspector_app::analysis::endpoint_schema::{EndpointSchema, EndpointSchemas, method_rank};
use http_inspector_app::analysis::url_map::{ViewNode, ViewNodeKey};

pub mod doc;

#[cfg(test)]
mod tests;

/// One method and path in the selected subtree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndpointRow {
    pub key: ViewNodeKey,
    pub method: String,
    pub requests: u64,
    pub errors: u64,
}

/// Rows ordered for display and default selection.
#[derive(Clone, Debug, Default)]
pub struct EndpointList {
    pub rows: Vec<EndpointRow>,
}

impl EndpointList {
    #[must_use]
    pub fn new(node: &ViewNode, schemas: &EndpointSchemas) -> Self {
        Self {
            rows: collect(node, schemas),
        }
    }
}

/// Counts endpoints on the selected node and its visible descendants.
#[must_use]
pub fn collect(node: &ViewNode, schemas: &EndpointSchemas) -> Vec<EndpointRow> {
    let mut rows = Vec::new();
    let mut stack = vec![node];
    while let Some(current) = stack.pop() {
        let mut methods: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
        for &id in &current.raw_node_ids {
            for (method, schema) in schemas.node_endpoints(id) {
                let totals = methods.entry(method).or_default();
                totals.0 = totals.0.saturating_add(schema.requests());
                totals.1 = totals.1.saturating_add(error_count(schema));
            }
        }
        for (method, (requests, errors)) in methods {
            rows.push(EndpointRow {
                key: current.key.clone(),
                method: method.to_owned(),
                requests,
                errors,
            });
        }
        stack.extend(current.children.iter());
    }
    rows.sort_by(|a, b| {
        b.requests
            .cmp(&a.requests)
            .then_with(|| relative_path(&node.key, &a.key).cmp(&relative_path(&node.key, &b.key)))
            .then_with(|| method_rank(&a.method).cmp(&method_rank(&b.method)))
            .then_with(|| a.method.cmp(&b.method))
    });
    rows
}

fn error_count(schema: &EndpointSchema) -> u64 {
    // Omitted response groups can make this a lower bound.
    schema
        .responses()
        .iter()
        .filter(|(key, _)| key.status >= 400)
        .fold(schema.missing_responses(), |sum, (_, body)| {
            sum.saturating_add(body.bodies())
        })
}

/// Path relative to the selected node; its own endpoint is `/`.
#[must_use]
pub fn relative_path(selected: &ViewNodeKey, row: &ViewNodeKey) -> String {
    let suffix = row
        .path
        .strip_prefix(selected.path.as_slice())
        .unwrap_or(&row.path);
    if suffix.is_empty() {
        return "/".to_owned();
    }
    format!(
        "/{}",
        suffix
            .iter()
            .map(http_inspector_app::analysis::url::PathSegmentPattern::display_text)
            .collect::<Vec<_>>()
            .join("/")
    )
}

/// The most requested endpoint is the first row after sorting.
#[must_use]
pub fn default_selection(rows: &[EndpointRow]) -> Option<usize> {
    (!rows.is_empty()).then_some(0)
}
