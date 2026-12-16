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
    /// Permanent aggregate from evicted records and direct
    /// [`EndpointSchemas::record`] calls. Kept `None` whenever the endpoint is
    /// purely historical (`retained.is_empty()`, in which case `aggregate` is
    /// already the exact history) or purely retained (no history yet), avoiding
    /// a duplicate schema copy on the normal path.
    historical: Option<Box<EndpointSchema>>,
    /// Monotonic per-endpoint ingestion sequence assigned as observations enter
    /// `aggregate`, so deletion rebuilds preserve exact ingestion order even
    /// when records settle out of [`RecordId`] numerical order.
    next_seq: u64,
    /// Per-record observations for exchanges currently retained by the session,
    /// keyed by ingestion sequence for `O(log n)` eviction and deterministic
    /// original-order rebuilds when field/part caps are hit.
    retained: BTreeMap<u64, EndpointObservation>,
    /// Cached aggregate combining `historical` and all `retained` observations.
    aggregate: EndpointSchema,
}

impl EndpointEntry {
    fn record_historical(&mut self, observation: &EndpointObservation) {
        self.aggregate.record(observation);
        if !self.retained.is_empty() {
            self.historical
                .get_or_insert_with(Default::default)
                .record(observation);
        }
    }

    fn record_retained(&mut self, observation: EndpointObservation) -> u64 {
        if self.retained.is_empty() && self.aggregate.requests() > 0 {
            self.historical = Some(Box::new(self.aggregate.clone()));
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.aggregate.record(&observation);
        let _ = self.retained.insert(seq, observation);
        seq
    }

    fn evict_record(&mut self, seq: u64) {
        let Some(observation) = self.retained.remove(&seq) else {
            return;
        };
        if self.retained.is_empty() {
            // Every remaining observation on this endpoint is now historical,
            // so `aggregate` already holds the exact permanent baseline.
            self.historical = None;
        } else {
            self.historical
                .get_or_insert_with(Default::default)
                .record(&observation);
        }
    }

    /// Removes observations for `seqs` and rebuilds `aggregate` once for the
    /// whole batch in original ingestion order.
    ///
    /// When retained observations survive, this first clones `historical`
    /// (`O(schema_size)`) if present and then re-merges each remaining retained
    /// observation (`O(schema_size + retained_on_endpoint * observation_size)`).
    /// When all retained observations on this endpoint are removed, `historical`
    /// is moved into `aggregate` in `O(1)`. Returns `true` when the endpoint
    /// becomes empty.
    fn remove_records(&mut self, seqs: &[u64]) -> bool {
        for &seq in seqs {
            let _ = self.retained.remove(&seq);
        }
        if self.retained.is_empty() {
            self.aggregate = self
                .historical
                .take()
                .map_or_else(EndpointSchema::default, |hist| *hist);
            return self.aggregate.requests() == 0;
        }
        let mut rebuilt = self.historical.as_deref().cloned().unwrap_or_default();
        for observation in self.retained.values() {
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
    record_endpoints: HashMap<RecordId, (EndpointKey, u64)>,
    omitted_records: HashMap<RecordId, u64>,
    skipped_records: HashMap<RecordId, u64>,
    endpoints: usize,
    omitted_endpoints: u64,
    skipped_requests: u64,
    version: u64,
    membership_changed_at: u64,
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
            self.membership_changed_at = self.version.saturating_add(1);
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
            let seq = entry.record_retained(observation);
            let _ = self.record_endpoints.insert(id, (key.clone(), seq));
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
        if let Some((key, seq)) = self.record_endpoints.remove(&id)
            && let Some(entry) = self
                .by_node
                .get_mut(&key.node)
                .and_then(|methods| methods.get_mut(key.method.as_str()))
        {
            entry.evict_record(seq);
        }
    }

    /// Removes retained contributions for every ID in `targets`, pruning empty
    /// endpoints and nodes. Returns `true` if anything changed.
    ///
    /// Affected endpoints are grouped first so each endpoint with surviving
    /// retained observations is rebuilt at most once per call in original
    /// ingestion order (`O(schema_size + retained_on_endpoint * observation_size)`).
    pub(crate) fn remove_records(&mut self, targets: &HashSet<RecordId>) -> bool {
        if targets.is_empty() {
            return false;
        }
        let mut changed = false;
        let mut affected: HashMap<EndpointKey, Vec<u64>> = HashMap::new();

        for &id in targets {
            if let Some(omitted) = self.omitted_records.remove(&id) {
                self.omitted_endpoints = self.omitted_endpoints.saturating_sub(omitted);
                changed = true;
            }
            if let Some(skipped) = self.skipped_records.remove(&id) {
                self.skipped_requests = self.skipped_requests.saturating_sub(skipped);
                changed = true;
            }
            if let Some((key, seq)) = self.record_endpoints.remove(&id) {
                affected.entry(key).or_default().push(seq);
            }
        }

        for (key, removed_seqs) in affected {
            let remove_node = if let Some(methods) = self.by_node.get_mut(&key.node) {
                let method = key.method.as_str();
                if let Some(entry) = methods.get_mut(method) {
                    if entry.remove_records(&removed_seqs) {
                        let _ = methods.remove(method);
                        self.endpoints = self.endpoints.saturating_sub(1);
                        self.membership_changed_at = self.version.saturating_add(1);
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
        self.membership_changed_at = self.version;
    }

    /// Monotonic counter incremented on every change.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Whether cached node and method pairs still cover every observation.
    #[must_use]
    pub const fn same_endpoints_since(&self, version: u64) -> bool {
        self.membership_changed_at <= version && version <= self.version
    }

    /// Borrow one method without merging or copying the node's other schemas.
    #[must_use]
    pub fn get(&self, node: NodeId, method: &str) -> Option<&EndpointSchema> {
        self.by_node
            .get(&node)?
            .get(method)
            .map(|entry| &entry.aggregate)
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
mod tests;
