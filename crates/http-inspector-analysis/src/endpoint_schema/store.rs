//! Endpoint aggregates for every URL map node, kept until `Clear`.

use std::collections::{BTreeMap, HashMap, HashSet};

use http::Method;
use http_inspector_exchange::RecordId;

use super::endpoint::{EndpointObservation, EndpointSchema};
use crate::url_map::NodeId;

/// Most endpoints (node and method pairs) aggregated in one session.
pub const MAX_ENDPOINTS: usize = 20_000;

/// Identifies one endpoint: a raw URL map node and a request method.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct EndpointKey {
    /// Raw node the request path landed on.
    pub node: NodeId,
    /// Request method.
    pub method: Method,
}

#[derive(Debug, Default)]
struct EndpointEntry {
    /// Permanent aggregate from evicted records and direct [`EndpointSchemas::record`] calls.
    historical: EndpointSchema,
    /// Per-record observations for exchanges currently retained by the session.
    retained: Vec<(RecordId, EndpointObservation)>,
    /// Cached aggregate combining `historical` and all `retained` observations.
    aggregate: EndpointSchema,
}

impl EndpointEntry {
    fn record_historical(&mut self, observation: &EndpointObservation) {
        self.historical.record(observation);
        self.aggregate.record(observation);
    }

    fn record_retained(&mut self, id: RecordId, observation: EndpointObservation) {
        self.aggregate.record(&observation);
        self.retained.push((id, observation));
    }

    fn evict_record(&mut self, id: RecordId) {
        self.retained.retain(|(record_id, observation)| {
            if *record_id == id {
                self.historical.record(observation);
                false
            } else {
                true
            }
        });
    }

    /// Removes observations for `targets` and rebuilds `aggregate`.
    /// Returns `true` when the endpoint has no remaining observations.
    fn remove_records(&mut self, targets: &HashSet<RecordId>) -> bool {
        self.retained.retain(|(id, _)| !targets.contains(id));
        let mut rebuilt = self.historical.clone();
        for (_, observation) in &self.retained {
            rebuilt.record(observation);
        }
        self.aggregate = rebuilt;
        self.aggregate.requests() == 0
    }
}

/// Cumulative endpoint aggregates across a capture session.
///
/// Evicting requests from the request list folds their observations into
/// permanent history; explicit deletion removes only the retained records'
/// contributions, and [`EndpointSchemas::clear`] drops everything.
#[derive(Debug, Default)]
pub struct EndpointSchemas {
    by_node: HashMap<NodeId, BTreeMap<String, EndpointEntry>>,
    record_endpoints: HashMap<RecordId, EndpointKey>,
    omitted_records: HashMap<RecordId, u64>,
    skipped_records: HashMap<RecordId, u64>,
    endpoints: usize,
    omitted_endpoints: u64,
    skipped_requests: u64,
    version: u64,
}

impl EndpointSchemas {
    /// Creates an empty set of aggregates.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn get_or_insert_entry(&mut self, key: &EndpointKey) -> Option<&mut EndpointEntry> {
        let method = key.method.as_str();
        let exists = self
            .by_node
            .get(&key.node)
            .is_some_and(|methods| methods.contains_key(method));
        if !exists {
            if self.endpoints >= MAX_ENDPOINTS {
                self.omitted_endpoints = self.omitted_endpoints.saturating_add(1);
                return None;
            }
            self.endpoints += 1;
        }
        Some(
            self.by_node
                .entry(key.node)
                .or_default()
                .entry(method.to_owned())
                .or_default(),
        )
    }

    /// Adds one observed exchange to the permanent aggregate of endpoint `key`.
    pub fn record(&mut self, key: &EndpointKey, observation: &EndpointObservation) {
        if let Some(entry) = self.get_or_insert_entry(key) {
            entry.record_historical(observation);
        }
        self.bump_version();
    }

    /// Adds one observed exchange belonging to a retained session record so
    /// it can later be either folded into history on eviction or removed on
    /// selective deletion.
    pub(crate) fn record_retained(
        &mut self,
        id: RecordId,
        key: &EndpointKey,
        observation: EndpointObservation,
    ) {
        if let Some(entry) = self.get_or_insert_entry(key) {
            entry.record_retained(id, observation);
            let _ = self.record_endpoints.insert(id, key.clone());
        } else {
            let entry = self.omitted_records.entry(id).or_insert(0);
            *entry = entry.saturating_add(1);
        }
        self.bump_version();
    }

    /// Counts requests that were never analyzed, such as when the analysis
    /// queue was full.
    pub const fn note_skipped(&mut self, count: u64) {
        if count > 0 {
            self.skipped_requests = self.skipped_requests.saturating_add(count);
            self.bump_version();
        }
    }

    /// Counts one retained request that was never analyzed so selective
    /// deletion can reverse it while eviction folds it into history.
    pub(crate) fn note_skipped_record(&mut self, id: RecordId) {
        let entry = self.skipped_records.entry(id).or_insert(0);
        *entry = entry.saturating_add(1);
        self.skipped_requests = self.skipped_requests.saturating_add(1);
        self.bump_version();
    }

    /// Folds any retained contribution of `id` into permanent history without
    /// changing visible aggregates or version.
    pub(crate) fn evict_record(&mut self, id: RecordId) {
        let _ = self.omitted_records.remove(&id);
        let _ = self.skipped_records.remove(&id);
        if let Some(key) = self.record_endpoints.remove(&id)
            && let Some(entry) = self
                .by_node
                .get_mut(&key.node)
                .and_then(|methods| methods.get_mut(key.method.as_str()))
        {
            entry.evict_record(id);
        }
    }

    /// Removes retained contributions for every ID in `targets`, pruning empty
    /// endpoints and nodes. Returns `true` if anything changed.
    pub(crate) fn remove_records(&mut self, targets: &HashSet<RecordId>) -> bool {
        if targets.is_empty() {
            return false;
        }
        let mut changed = false;
        let mut affected: HashSet<EndpointKey> = HashSet::new();

        for &id in targets {
            if let Some(omitted) = self.omitted_records.remove(&id) {
                self.omitted_endpoints = self.omitted_endpoints.saturating_sub(omitted);
                changed = true;
            }
            if let Some(skipped) = self.skipped_records.remove(&id) {
                self.skipped_requests = self.skipped_requests.saturating_sub(skipped);
                changed = true;
            }
            if let Some(key) = self.record_endpoints.remove(&id) {
                let _ = affected.insert(key);
            }
        }

        for key in affected {
            let remove_node = if let Some(methods) = self.by_node.get_mut(&key.node) {
                let method = key.method.as_str();
                if let Some(entry) = methods.get_mut(method) {
                    if entry.remove_records(targets) {
                        let _ = methods.remove(method);
                        self.endpoints = self.endpoints.saturating_sub(1);
                    }
                    changed = true;
                }
                methods.is_empty()
            } else {
                false
            };
            if remove_node {
                let _ = self.by_node.remove(&key.node);
            }
        }

        if changed {
            self.bump_version();
        }
        changed
    }

    /// Requests that were never analyzed since the last clear.
    #[must_use]
    pub const fn skipped_requests(&self) -> u64 {
        self.skipped_requests
    }

    /// Requests not aggregated because [`MAX_ENDPOINTS`] was reached.
    #[must_use]
    pub const fn omitted_endpoints(&self) -> u64 {
        self.omitted_endpoints
    }

    /// Removes every aggregate.
    pub fn clear(&mut self) {
        self.by_node.clear();
        self.record_endpoints.clear();
        self.omitted_records.clear();
        self.skipped_records.clear();
        self.endpoints = 0;
        self.omitted_endpoints = 0;
        self.skipped_requests = 0;
        self.bump_version();
    }

    /// Monotonic counter incremented on every change.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Merges the aggregates of `nodes` (for example every raw node folded
    /// into one `{id}` row) per method, ordered by [`method_rank`].
    #[must_use]
    pub fn merged(&self, nodes: &[NodeId]) -> Vec<(String, EndpointSchema)> {
        let mut merged: BTreeMap<String, EndpointSchema> = BTreeMap::new();
        for node in nodes {
            let Some(methods) = self.by_node.get(node) else {
                continue;
            };
            for (method, entry) in methods {
                merged
                    .entry(method.clone())
                    .or_default()
                    .merge(&entry.aggregate);
            }
        }
        let mut ordered: Vec<(String, EndpointSchema)> = merged.into_iter().collect();
        ordered.sort_by(|left, right| {
            method_rank(&left.0)
                .cmp(&method_rank(&right.0))
                .then_with(|| left.0.cmp(&right.0))
        });
        ordered
    }

    /// Methods observed on one raw node, without cloning any schema.
    pub fn node_endpoints(
        &self,
        node: NodeId,
    ) -> impl Iterator<Item = (&str, &EndpointSchema)> + '_ {
        self.by_node.get(&node).into_iter().flat_map(|methods| {
            methods
                .iter()
                .map(|(method, entry)| (method.as_str(), &entry.aggregate))
        })
    }

    /// Requests aggregated for `method` across `nodes`.
    #[must_use]
    pub fn request_count(&self, nodes: &[NodeId], method: &Method) -> u64 {
        nodes
            .iter()
            .filter_map(|node| self.by_node.get(node)?.get(method.as_str()))
            .fold(0, |sum, entry| {
                sum.saturating_add(entry.aggregate.requests())
            })
    }

    const fn bump_version(&mut self) {
        self.version = self.version.saturating_add(1);
    }
}

/// Display order of methods: common API verbs first, others alphabetically after.
#[must_use]
pub fn method_rank(method: &str) -> usize {
    const ORDER: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
    ORDER
        .iter()
        .position(|known| *known == method)
        .unwrap_or(ORDER.len())
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use http::StatusCode;
    use http_inspector_exchange::{ExchangeBuilder, MemoryBodySource, ResponseFixture};

    use super::*;
    use crate::endpoint_schema::observe_exchange;
    use crate::url_map::UrlMap;

    #[test]
    fn endpoint_cap_does_not_create_empty_node_entries() -> Result<(), Box<dyn Error>> {
        let mut map = UrlMap::new();
        let mut schemas = EndpointSchemas::new();
        let bodies = MemoryBodySource::new();
        let first = ExchangeBuilder::http(Method::GET, "http://fixture.test/0")?
            .respond(ResponseFixture::new(StatusCode::NO_CONTENT))?;
        let observation = observe_exchange(&first, &bodies);

        for index in 0..MAX_ENDPOINTS {
            let exchange =
                ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{index}"))?
                    .respond(ResponseFixture::new(StatusCode::NO_CONTENT))?;
            let node = map
                .observe_exchange(&exchange)
                .ok_or("missing URL map node")?;
            schemas.record(
                &EndpointKey {
                    node,
                    method: Method::GET,
                },
                &observation,
            );
        }

        let omitted = ExchangeBuilder::http(Method::GET, "http://fixture.test/overflow")?
            .respond(ResponseFixture::new(StatusCode::NO_CONTENT))?;
        let omitted_node = map
            .observe_exchange(&omitted)
            .ok_or("missing URL map node")?;
        schemas.record(
            &EndpointKey {
                node: omitted_node,
                method: Method::GET,
            },
            &observation,
        );
        assert!(!schemas.by_node.contains_key(&omitted_node));
        assert_eq!(schemas.by_node.len(), MAX_ENDPOINTS);

        let first_node = map.observe_exchange(&first).ok_or("missing URL map node")?;
        schemas.record(
            &EndpointKey {
                node: first_node,
                method: Method::POST,
            },
            &observation,
        );
        schemas.record(
            &EndpointKey {
                node: first_node,
                method: Method::GET,
            },
            &observation,
        );
        assert_eq!(schemas.omitted_endpoints(), 2);
        assert_eq!(schemas.request_count(&[first_node], &Method::GET), 2);
        assert_eq!(schemas.request_count(&[first_node], &Method::POST), 0);
        Ok(())
    }

    #[test]
    fn node_endpoints_borrows_recorded_methods() -> Result<(), Box<dyn Error>> {
        let mut map = UrlMap::new();
        let exchange = ExchangeBuilder::http(Method::GET, "http://fixture.test/a")?
            .respond(ResponseFixture::new(StatusCode::OK))?;
        let node = map.observe_exchange(&exchange).ok_or("missing node")?;
        let mut schemas = EndpointSchemas::new();
        schemas.record(
            &EndpointKey {
                node,
                method: Method::GET,
            },
            &observe_exchange(&exchange, &MemoryBodySource::new()),
        );
        assert_eq!(
            schemas
                .node_endpoints(node)
                .map(|(method, schema)| (method, schema.requests()))
                .collect::<Vec<_>>(),
            [("GET", 1)]
        );
        let other = ExchangeBuilder::http(Method::GET, "http://fixture.test/b")?
            .respond(ResponseFixture::new(StatusCode::OK))?;
        let other_node = map.observe_exchange(&other).ok_or("missing other node")?;
        assert_eq!(schemas.node_endpoints(other_node).count(), 0);
        Ok(())
    }
}
