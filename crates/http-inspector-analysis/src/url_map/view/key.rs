//! Stable identities of projected tree nodes and the request scope a node
//! selects.

use http::Method;

use crate::url::{NormalizedUrl, OriginKey, PathSegmentPattern, parse_exchange_target};
use http_inspector_exchange::Exchange;

/// Stable identity of a rendered tree node, preserved across live updates.
/// The origin and path pattern identify the same node in the request filter
/// and endpoint details.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ViewNodeKey {
    /// Origin root of this node.
    pub origin: OriginKey,
    /// Path pattern from origin down to this node (empty for origin root).
    pub path: Vec<PathSegmentPattern>,
}

impl ViewNodeKey {
    pub(super) fn child(&self, segment: PathSegmentPattern) -> Self {
        let mut path = Vec::with_capacity(self.path.len() + 1);
        path.extend_from_slice(&self.path);
        path.push(segment);
        Self {
            origin: self.origin.clone(),
            path,
        }
    }

    /// Formats a human-readable URL or path pattern (e.g. `https://api.example.com/users/{id}`).
    #[must_use]
    pub fn display_url(&self) -> String {
        if self.path.is_empty() {
            return self.origin.to_string();
        }
        let mut out = self.origin.to_string();
        for pattern in &self.path {
            out.push('/');
            out.push_str(&pattern.display_text());
        }
        out
    }

    /// Formats the single-row display label for this node.
    #[must_use]
    pub fn row_label(&self) -> String {
        self.path.last().map_or_else(
            || self.origin.to_string(),
            |segment| format!("/{}", segment.display_text()),
        )
    }

    /// Reports whether `url` falls under this node's origin and path prefix.
    #[must_use]
    pub fn matches_url(&self, url: &NormalizedUrl) -> bool {
        if url.origin() != &self.origin {
            return false;
        }
        if self.path.is_empty() {
            return true;
        }
        if url.is_tunnel() || url.segments().len() < self.path.len() {
            return false;
        }
        self.path
            .iter()
            .zip(url.segments().iter())
            .all(|(pattern, segment)| pattern.matches(segment))
    }

    /// Reports whether `exchange` belongs to this node's origin and path prefix.
    #[must_use]
    pub fn matches_exchange(&self, exchange: &Exchange) -> bool {
        parse_exchange_target(exchange.request().target(), exchange.source())
            .is_some_and(|url| self.matches_url(&url))
    }

    /// Reports whether `url` lands exactly on this node, not below it.
    #[must_use]
    pub fn matches_exact_url(&self, url: &NormalizedUrl) -> bool {
        !url.is_tunnel() && url.segments().len() == self.path.len() && self.matches_url(url)
    }
}

/// Requests chosen from the Map view: a node's whole subtree, or one
/// endpoint (requests landing exactly on the node with one method).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestScope {
    /// Node the scope starts from.
    pub key: ViewNodeKey,
    /// Method of an endpoint scope, or `None` for the whole subtree.
    pub method: Option<Method>,
}

impl RequestScope {
    /// Every request under `key`.
    #[must_use]
    pub const fn subtree(key: ViewNodeKey) -> Self {
        Self { key, method: None }
    }

    /// Requests with `method` whose path lands exactly on `key`.
    #[must_use]
    pub const fn endpoint(key: ViewNodeKey, method: Method) -> Self {
        Self {
            key,
            method: Some(method),
        }
    }

    /// Reports whether `exchange` falls in this scope.
    #[must_use]
    pub fn matches_exchange(&self, exchange: &Exchange) -> bool {
        let Some(url) = parse_exchange_target(exchange.request().target(), exchange.source())
        else {
            return false;
        };
        self.method.as_ref().map_or_else(
            || self.key.matches_url(&url),
            |method| exchange.request().method() == method && self.key.matches_exact_url(&url),
        )
    }

    /// Formats the scope as `GET https://host/path/{id}` or the node URL.
    #[must_use]
    pub fn display(&self) -> String {
        let url = self.key.display_url();
        self.method
            .as_ref()
            .map_or_else(|| url.clone(), |method| format!("{method} {url}"))
    }
}
