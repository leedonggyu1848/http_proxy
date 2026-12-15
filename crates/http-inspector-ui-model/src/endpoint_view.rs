//! Endpoint list for a projected URL map subtree.

use std::collections::BTreeMap;
use std::time::Duration;

use http_inspector_app::analysis::endpoint_schema::{
    EndpointMetrics, EndpointSchemas, method_rank,
};
use http_inspector_app::analysis::url_map::{NodeId, ViewNode, ViewNodeKey};

pub mod doc;
mod listing;
pub use listing::{EndpointFilter, EndpointOrder, error_rate};

#[cfg(test)]
mod tests;

/// One method and path in the selected subtree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndpointRow {
    pub key: ViewNodeKey,
    pub method: String,
    /// Only raw paths on which this method was actually observed.
    pub sources: Box<[NodeId]>,
    pub requests: u64,
    pub errors: u64,
    pub average: Option<Duration>,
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
    collect_roots([node], schemas)
}

/// Collect every method once per visible path. Children hidden by a collapsed
/// disclosure are still searchable, unlike paths removed by tree filters.
pub fn collect_roots<'a>(
    roots: impl IntoIterator<Item = &'a ViewNode>,
    schemas: &EndpointSchemas,
) -> Vec<EndpointRow> {
    let mut rows = Vec::new();
    let mut stack: Vec<_> = roots.into_iter().collect();
    while let Some(current) = stack.pop() {
        if let [id] = current.raw_node_ids.as_slice() {
            for (method, schema) in schemas.node_endpoints(*id) {
                rows.push(EndpointRow::new(
                    current,
                    method,
                    Box::new([*id]),
                    schema.metrics(),
                ));
            }
        } else {
            let mut methods: BTreeMap<&str, (Vec<NodeId>, EndpointMetrics)> = BTreeMap::new();
            for &id in &current.raw_node_ids {
                for (method, schema) in schemas.node_endpoints(id) {
                    let (sources, totals) = methods.entry(method).or_default();
                    sources.push(id);
                    totals.merge(schema.metrics());
                }
            }
            for (method, (sources, totals)) in methods {
                rows.push(EndpointRow::new(
                    current,
                    method,
                    sources.into_boxed_slice(),
                    totals,
                ));
            }
        }
        stack.extend(current.children.iter());
    }
    order_rows(&mut rows);
    rows
}

impl EndpointRow {
    fn new(
        node: &ViewNode,
        method: &str,
        sources: Box<[NodeId]>,
        metrics: EndpointMetrics,
    ) -> Self {
        Self {
            key: node.key.clone(),
            method: method.to_owned(),
            sources,
            requests: metrics.requests(),
            errors: metrics.errors(),
            average: metrics.average_duration(),
        }
    }
}

/// Refresh counters in place when no paths or methods have been added.
pub fn refresh_metrics(rows: &mut [EndpointRow], schemas: &EndpointSchemas) {
    for row in &mut *rows {
        let mut totals = EndpointMetrics::default();
        for &id in &row.sources {
            if let Some(schema) = schemas.get(id, &row.method) {
                totals.merge(schema.metrics());
            }
        }
        row.requests = totals.requests();
        row.errors = totals.errors();
        row.average = totals.average_duration();
    }
    order_rows(rows);
}

fn order_rows(rows: &mut [EndpointRow]) {
    // Comparing normalized keys avoids allocating path strings for every comparison.
    rows.sort_by(|a, b| {
        b.requests
            .cmp(&a.requests)
            .then_with(|| a.key.cmp(&b.key))
            .then_with(|| method_rank(&a.method).cmp(&method_rank(&b.method)))
            .then_with(|| a.method.cmp(&b.method))
    });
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
