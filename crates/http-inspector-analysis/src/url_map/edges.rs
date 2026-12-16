//! Domain-level and URL-level relationship edge tracking (`Referer`, `Origin`,
//! and `3xx` `Location` redirects).

use std::collections::{BTreeMap, BTreeSet};

use crate::url::{OriginKey, is_third_party, registrable_domain};

/// Maximum distinct domain-level edges retained to bound memory.
const MAX_DOMAIN_EDGES: usize = 10_000;
/// Maximum distinct URL-level edges retained to bound memory.
const MAX_URL_EDGES: usize = 20_000;

/// Source of a directed relationship edge between two pages or hosts.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum EdgeKind {
    /// Referring page loaded a resource or API (`Referer`).
    Referer,
    /// Cross-origin request declared an `Origin` header (CORS).
    Origin,
    /// `3xx` response redirected to a `Location` target.
    Redirect,
}

impl EdgeKind {
    /// Short display label used in graphs and exports.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Referer => "Referer",
            Self::Origin => "Origin",
            Self::Redirect => "Redirect",
        }
    }
}

/// Directed edge between two normalized host names.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DomainEdgeKey {
    /// Source host (referring page, origin, or redirecting host).
    pub from_host: String,
    /// Destination host (requested resource or redirect destination).
    pub to_host: String,
    /// Relationship type.
    pub kind: EdgeKind,
}

/// Aggregated metadata on one domain edge.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DomainEdgeStats {
    /// Graph version of the last request or relationship involving this host or edge.
    pub activity_version: u64,
    /// Number of observed exchanges that produced this edge.
    pub count: u64,
    /// Whether `from_host` and `to_host` have different registrable sites (eTLD+1).
    pub third_party: bool,
}

/// Directed edge between two path-only URLs (query strings always stripped).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct UrlEdgeKey {
    /// Normalized path-only source URL (no query values).
    pub from_url: String,
    /// Normalized path-only destination URL (no query values).
    pub to_url: String,
    /// Relationship type.
    pub kind: EdgeKind,
}

/// Per-host summary shown in the domain relationship graph.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DomainSummary {
    /// Graph version of the last request or relationship involving this host or edge.
    pub activity_version: u64,
    /// Normalized lowercase host name.
    pub host: String,
    /// Registrable site (eTLD+1) derived via the Public Suffix List.
    pub site: String,
    /// Origins observed on this host (e.g. `http://...`, `https://...`).
    pub origins: BTreeSet<OriginKey>,
    /// Total requests targeting this host.
    pub request_count: u64,
    /// Total error requests (`4xx`, `5xx`, failures) on this host.
    pub error_count: u64,
    /// Total transferred bytes on this host.
    pub total_bytes: u64,
    /// Requests to this host coming from a different registrable site.
    pub third_party_hits: u64,
    /// Requests to this host that were first-party or top-level navigations.
    pub first_party_hits: u64,
}

impl DomainSummary {
    fn new(host: &str) -> Self {
        Self {
            activity_version: 0,
            host: host.to_owned(),
            site: registrable_domain(host),
            origins: BTreeSet::new(),
            request_count: 0,
            error_count: 0,
            total_bytes: 0,
            third_party_hits: 0,
            first_party_hits: 0,
        }
    }

    /// Reports whether this host was observed as a third-party dependency.
    #[must_use]
    pub const fn is_third_party(&self) -> bool {
        self.third_party_hits > 0
    }
}

/// Directed relationship graph collected alongside the URL tree.
#[derive(Clone, Debug, Default)]
pub struct RelationshipGraph {
    domains: BTreeMap<String, DomainSummary>,
    origin_counts: BTreeMap<String, BTreeMap<OriginKey, u64>>,
    /// Number of active `domain_edges` endpoints referencing each host
    /// (incremented for both `from_host` and `to_host` on edge insertion,
    /// decremented on edge removal) so domain pruning avoids scanning all edges.
    host_edge_refs: BTreeMap<String, usize>,
    domain_edges: BTreeMap<DomainEdgeKey, DomainEdgeStats>,
    url_edges: BTreeMap<UrlEdgeKey, u64>,
    topology_version: u64,
    version: u64,
}

/// Domain-level portion of a recorded edge, storing host strings only once.
#[derive(Clone, Debug)]
pub(super) enum RecordedDomainEdge {
    Recorded(DomainEdgeKey),
    Capped { from_host: String, to_host: String },
}

/// Exact graph edge effect recorded for one exchange so it can be reversed
/// incrementally on selective deletion.
#[derive(Clone, Debug)]
pub(super) struct RecordedEdge {
    pub(super) domain: RecordedDomainEdge,
    pub(super) url_key: Option<UrlEdgeKey>,
}

impl RecordedEdge {
    pub(super) fn hosts(&self) -> (&str, &str) {
        match &self.domain {
            RecordedDomainEdge::Recorded(key) => (&key.from_host, &key.to_host),
            RecordedDomainEdge::Capped { from_host, to_host } => (from_host, to_host),
        }
    }
}

impl RelationshipGraph {
    /// Clears all domains and edges.
    pub fn clear(&mut self) {
        self.domains.clear();
        self.origin_counts.clear();
        self.host_edge_refs.clear();
        self.domain_edges.clear();
        self.url_edges.clear();
        self.topology_version = self.topology_version.saturating_add(1);
        self.version = self.version.saturating_add(1);
    }

    /// Monotonic counter bumped whenever the set of domains or domain edges changes.
    #[must_use]
    pub const fn topology_version(&self) -> u64 {
        self.topology_version
    }

    /// Monotonic counter bumped on any change to domains, counts, or edges.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Returns all known domains keyed by host name.
    #[must_use]
    pub const fn domains(&self) -> &BTreeMap<String, DomainSummary> {
        &self.domains
    }

    #[must_use]
    pub const fn domain_edges(&self) -> &BTreeMap<DomainEdgeKey, DomainEdgeStats> {
        &self.domain_edges
    }

    /// Returns all path-only URL-level edges (query values are never stored).
    #[must_use]
    pub const fn url_edges(&self) -> &BTreeMap<UrlEdgeKey, u64> {
        &self.url_edges
    }

    /// Records a request targeting `origin`.
    pub fn record_request(&mut self, origin: &OriginKey, third_party: bool) {
        let host = origin.host();
        let is_new = !self.domains.contains_key(host);
        let summary = self
            .domains
            .entry(host.to_owned())
            .or_insert_with(|| DomainSummary::new(host));
        let _ = summary.origins.insert(origin.clone());
        let origin_count = self
            .origin_counts
            .entry(host.to_owned())
            .or_default()
            .entry(origin.clone())
            .or_insert(0);
        *origin_count = origin_count.saturating_add(1);
        summary.activity_version = self.version.saturating_add(1);
        summary.request_count = summary.request_count.saturating_add(1);
        if third_party {
            summary.third_party_hits = summary.third_party_hits.saturating_add(1);
        } else {
            summary.first_party_hits = summary.first_party_hits.saturating_add(1);
        }
        if is_new {
            self.topology_version = self.topology_version.saturating_add(1);
        }
        self.version = self.version.saturating_add(1);
    }

    /// Increments the error count for `host`.
    pub fn record_error(&mut self, host: &str) {
        if let Some(summary) = self.domains.get_mut(host) {
            summary.error_count = summary.error_count.saturating_add(1);
            self.version = self.version.saturating_add(1);
        }
    }

    /// Adds observed transferred bytes for `host`.
    pub fn add_bytes(&mut self, host: &str, delta: u64) {
        if let Some(summary) = self.domains.get_mut(host) {
            summary.total_bytes = summary.total_bytes.saturating_add(delta);
            self.version = self.version.saturating_add(1);
        }
    }

    /// Records both a domain-level edge and a path-only URL-level edge.
    ///
    /// Callers must pass query-stripped path-only URLs for `from_url` and `to_url`.
    pub fn record_edge(
        &mut self,
        from_host: &str,
        to_host: &str,
        from_url: String,
        to_url: String,
        kind: EdgeKind,
    ) {
        let _ = self.record_edge_tracked(from_host, to_host, from_url, to_url, kind);
    }

    pub(super) fn record_edge_tracked(
        &mut self,
        from_host: &str,
        to_host: &str,
        from_url: String,
        to_url: String,
        kind: EdgeKind,
    ) -> Option<RecordedEdge> {
        if from_host.is_empty() || to_host.is_empty() {
            return None;
        }
        let third_party = is_third_party(to_host, from_host);
        let activity_version = self.version.saturating_add(1);
        self.ensure_domain(from_host).activity_version = activity_version;
        self.ensure_domain(to_host).activity_version = activity_version;

        let domain_key = DomainEdgeKey {
            from_host: from_host.to_owned(),
            to_host: to_host.to_owned(),
            kind,
        };
        let recorded_domain = if let Some(stats) = self.domain_edges.get_mut(&domain_key) {
            stats.activity_version = activity_version;
            stats.count = stats.count.saturating_add(1);
            RecordedDomainEdge::Recorded(domain_key)
        } else if self.domain_edges.len() < MAX_DOMAIN_EDGES {
            let _ = self.domain_edges.insert(
                domain_key.clone(),
                DomainEdgeStats {
                    activity_version,
                    count: 1,
                    third_party,
                },
            );
            self.bump_host_edge_ref(from_host);
            self.bump_host_edge_ref(to_host);
            self.topology_version = self.topology_version.saturating_add(1);
            RecordedDomainEdge::Recorded(domain_key)
        } else {
            RecordedDomainEdge::Capped {
                from_host: from_host.to_owned(),
                to_host: to_host.to_owned(),
            }
        };

        let url_key = UrlEdgeKey {
            from_url,
            to_url,
            kind,
        };
        let recorded_url = if let Some(count) = self.url_edges.get_mut(&url_key) {
            *count = count.saturating_add(1);
            Some(url_key)
        } else if self.url_edges.len() < MAX_URL_EDGES {
            let _ = self.url_edges.insert(url_key.clone(), 1);
            Some(url_key)
        } else {
            None
        };
        self.version = self.version.saturating_add(1);
        Some(RecordedEdge {
            domain: recorded_domain,
            url_key: recorded_url,
        })
    }

    /// Reverses one request's summary counters on its target host.
    pub(super) fn unrecord_request(
        &mut self,
        origin: &OriginKey,
        third_party: bool,
        error_recorded: bool,
        recorded_bytes: u64,
    ) {
        let host = origin.host();
        if let Some(counts) = self.origin_counts.get_mut(host)
            && let Some(count) = counts.get_mut(origin)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                let _ = counts.remove(origin);
                if let Some(summary) = self.domains.get_mut(host) {
                    let _ = summary.origins.remove(origin);
                }
            }
        }
        if let Some(summary) = self.domains.get_mut(host) {
            summary.request_count = summary.request_count.saturating_sub(1);
            if third_party {
                summary.third_party_hits = summary.third_party_hits.saturating_sub(1);
            } else {
                summary.first_party_hits = summary.first_party_hits.saturating_sub(1);
            }
            if error_recorded {
                summary.error_count = summary.error_count.saturating_sub(1);
            }
            summary.total_bytes = summary.total_bytes.saturating_sub(recorded_bytes);
        }
    }

    /// Reverses one previously recorded edge, returning `true` if a domain
    /// edge entry was removed.
    pub(super) fn unrecord_edge(&mut self, edge: &RecordedEdge) -> bool {
        let mut topology_changed = false;
        if let RecordedDomainEdge::Recorded(domain_key) = &edge.domain
            && let Some(stats) = self.domain_edges.get_mut(domain_key)
        {
            stats.count = stats.count.saturating_sub(1);
            if stats.count == 0 {
                let _ = self.domain_edges.remove(domain_key);
                self.drop_host_edge_ref(&domain_key.from_host);
                self.drop_host_edge_ref(&domain_key.to_host);
                topology_changed = true;
            }
        }
        if let Some(url_key) = edge.url_key.as_ref()
            && let Some(count) = self.url_edges.get_mut(url_key)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                let _ = self.url_edges.remove(url_key);
            }
        }
        topology_changed
    }

    /// Prunes domains in `candidates` that have zero remaining requests and
    /// are no longer referenced by any remaining domain edge, then bumps
    /// graph versions.
    pub(super) fn finish_removal(
        &mut self,
        candidates: &BTreeSet<String>,
        mut topology_changed: bool,
    ) {
        for host in candidates {
            let zero_requests = self
                .domains
                .get(host)
                .is_some_and(|summary| summary.request_count == 0);
            if !zero_requests {
                continue;
            }
            let still_referenced = self.host_edge_refs.contains_key(host);
            if !still_referenced {
                let _ = self.domains.remove(host);
                let _ = self.origin_counts.remove(host);
                topology_changed = true;
            }
        }
        if topology_changed {
            self.topology_version = self.topology_version.saturating_add(1);
        }
        self.version = self.version.saturating_add(1);
    }

    fn bump_host_edge_ref(&mut self, host: &str) {
        let count = self.host_edge_refs.entry(host.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
    }

    fn drop_host_edge_ref(&mut self, host: &str) {
        if let Some(count) = self.host_edge_refs.get_mut(host) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                let _ = self.host_edge_refs.remove(host);
            }
        }
    }

    fn ensure_domain(&mut self, host: &str) -> &mut DomainSummary {
        self.domains.entry(host.to_owned()).or_insert_with(|| {
            self.topology_version = self.topology_version.saturating_add(1);
            DomainSummary::new(host)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_domain_and_url_edges_and_marks_third_party() {
        let mut graph = RelationshipGraph::default();
        let app = OriginKey::new("https", "app.example.com", None);
        let cdn = OriginKey::new("https", "cdn.tracker.net", None);

        graph.record_request(&app, false);
        graph.record_request(&cdn, true);
        graph.record_edge(
            app.host(),
            cdn.host(),
            "https://app.example.com/".to_owned(),
            "https://cdn.tracker.net/sdk.js".to_owned(),
            EdgeKind::Referer,
        );

        let key = DomainEdgeKey {
            from_host: "app.example.com".to_owned(),
            to_host: "cdn.tracker.net".to_owned(),
            kind: EdgeKind::Referer,
        };
        let stats = graph.domain_edges().get(&key).copied();
        assert_eq!(
            stats,
            Some(DomainEdgeStats {
                activity_version: graph.version(),
                count: 1,
                third_party: true,
            })
        );
        assert!(
            graph
                .domains()
                .get("cdn.tracker.net")
                .is_some_and(DomainSummary::is_third_party)
        );
        assert!(
            graph
                .domains()
                .get("app.example.com")
                .is_some_and(|d| !d.is_third_party())
        );
    }
}
