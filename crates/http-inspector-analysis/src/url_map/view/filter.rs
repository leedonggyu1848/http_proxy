//! Sort keys and filters applied to the projected URL map tree.

use std::cmp::Ordering;

use crate::url_map::stats::NodeStats;
use http_inspector_content::{detect, format::BodyFormat};
use http_inspector_exchange::MediaType;

/// Sort key for siblings in the URL map tree.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TreeSortField {
    /// Lexicographic order by display label.
    #[default]
    Name,
    /// Total requests in the node's subtree.
    Requests,
    /// Total errors (`4xx + 5xx + failed`) in the node's subtree.
    Errors,
    /// Share of completed HTTP attempts that failed.
    ErrorRate,
    /// Average observed request duration.
    Average,
    /// Total transferred bytes in the node's subtree.
    Bytes,
}

impl TreeSortField {
    /// All selectable sort fields in toolbar order.
    pub const ALL: [Self; 6] = [
        Self::Name,
        Self::Requests,
        Self::Errors,
        Self::ErrorRate,
        Self::Average,
        Self::Bytes,
    ];

    /// Display name shown in the sort selector.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Requests => "Requests",
            Self::Errors => "Errors",
            Self::ErrorRate => "Error rate",
            Self::Average => "Avg time",
            Self::Bytes => "Size",
        }
    }
}

/// Sort direction for the URL map tree.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SortDirection {
    /// Ascending order.
    #[default]
    Asc,
    /// Descending order.
    Desc,
}

impl SortDirection {
    /// Flips ascending to descending and vice versa.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }

    /// Apply the chosen direction without reversing the stable tie-breaker.
    #[must_use]
    pub const fn apply(self, ordering: Ordering) -> Ordering {
        match self {
            Self::Asc => ordering,
            Self::Desc => ordering.reverse(),
        }
    }

    /// Missing samples always follow measured values, even in descending order.
    #[must_use]
    pub fn compare_optional<T: Ord>(self, left: Option<T>, right: Option<T>) -> Ordering {
        match (left, right) {
            (Some(a), Some(b)) => self.apply(a.cmp(&b)),
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (None, None) => Ordering::Equal,
        }
    }

    /// Compare (errors, completed attempts) without rounding either fraction.
    #[must_use]
    pub fn compare_error_rates(self, left: (u64, u64), right: (u64, u64)) -> Ordering {
        let (a, n) = left;
        let (b, m) = right;
        self.compare_optional(
            (n != 0).then_some(u128::from(a) * u128::from(m)),
            (m != 0).then_some(u128::from(b) * u128::from(n)),
        )
    }

    /// Compact arrow indicator.
    #[must_use]
    pub const fn arrow(self) -> &'static str {
        match self {
            Self::Asc => "▲",
            Self::Desc => "▼",
        }
    }
}

/// Status filter applied to URL map nodes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StatusFilter {
    /// Include all statuses.
    #[default]
    All,
    /// Include nodes with `2xx` responses.
    S2xx,
    /// Include nodes with `3xx` responses.
    S3xx,
    /// Include nodes with `4xx` responses.
    S4xx,
    /// Include nodes with `5xx` responses.
    S5xx,
    /// Include nodes with failed/cancelled/incomplete requests.
    Failed,
    /// Include nodes with opaque tunnels.
    Tunnel,
}

impl StatusFilter {
    /// All status filter options.
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::S2xx,
        Self::S3xx,
        Self::S4xx,
        Self::S5xx,
        Self::Failed,
        Self::Tunnel,
    ];

    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All status",
            Self::S2xx => "2xx",
            Self::S3xx => "3xx",
            Self::S4xx => "4xx",
            Self::S5xx => "5xx",
            Self::Failed => "Failed",
            Self::Tunnel => "Tunnel",
        }
    }

    const fn matches(self, stats: &NodeStats) -> bool {
        match self {
            Self::All => true,
            Self::S2xx => stats.status.s2xx > 0,
            Self::S3xx => stats.status.s3xx > 0,
            Self::S4xx => stats.status.s4xx > 0,
            Self::S5xx => stats.status.s5xx > 0,
            Self::Failed => stats.status.failed > 0,
            Self::Tunnel => stats.status.tunnel > 0 || stats.has_tunnel,
        }
    }
}

/// Coarse Content-Type category filter for URL map nodes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ContentTypeFilter {
    /// Include all Content-Types.
    #[default]
    All,
    /// HTML documents (`text/html`, `application/xhtml+xml`).
    Html,
    /// JSON payloads (`application/json`, `*+json`).
    Json,
    /// JavaScript assets.
    Script,
    /// CSS stylesheets.
    Style,
    /// Image assets (`image/*`).
    Image,
    /// All other Content-Types.
    Other,
}

impl ContentTypeFilter {
    /// All Content-Type filter options.
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Html,
        Self::Json,
        Self::Script,
        Self::Style,
        Self::Image,
        Self::Other,
    ];

    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All types",
            Self::Html => "HTML",
            Self::Json => "JSON",
            Self::Script => "Script",
            Self::Style => "CSS",
            Self::Image => "Image",
            Self::Other => "Other",
        }
    }

    fn matches(self, stats: &NodeStats) -> bool {
        if self == Self::All {
            return true;
        }
        stats
            .content_types
            .keys()
            .any(|essence| classify_content_type(essence) == self)
    }
}

fn classify_content_type(essence: &str) -> ContentTypeFilter {
    let Some(media_type) = MediaType::parse(essence) else {
        return ContentTypeFilter::Other;
    };
    if media_type.kind() == "image" {
        return ContentTypeFilter::Image;
    }
    match detect::from_content_type(Some(&media_type)).map(|detection| detection.format) {
        Some(BodyFormat::Markup) => ContentTypeFilter::Html,
        Some(BodyFormat::Json) => ContentTypeFilter::Json,
        Some(BodyFormat::JavaScript) => ContentTypeFilter::Script,
        Some(BodyFormat::Css) => ContentTypeFilter::Style,
        _ => ContentTypeFilter::Other,
    }
}

/// First-party / third-party filter for URL map nodes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PartyFilter {
    /// Include both first-party and third-party nodes.
    #[default]
    All,
    /// Include only first-party nodes (no third-party hits).
    FirstParty,
    /// Include only nodes observed as third-party dependencies.
    ThirdParty,
}

impl PartyFilter {
    /// All party filter options.
    pub const ALL: [Self; 3] = [Self::All, Self::FirstParty, Self::ThirdParty];

    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All parties",
            Self::FirstParty => "1st-party",
            Self::ThirdParty => "3rd-party",
        }
    }

    const fn matches(self, stats: &NodeStats) -> bool {
        match self {
            Self::All => true,
            Self::FirstParty => stats.has_first_party(),
            Self::ThirdParty => stats.is_third_party(),
        }
    }
}

/// Active filter and folding settings for the URL map tree view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeFilter {
    /// Case-insensitive substring filter applied to origin/host names.
    pub host_query: String,
    /// Status distribution filter.
    pub status: StatusFilter,
    /// Content-Type filter.
    pub content_type: ContentTypeFilter,
    /// First-party vs third-party filter.
    pub party: PartyFilter,
    /// Whether sibling ID-like path segments are folded into `{id}`.
    pub fold_ids: bool,
}

impl TreeFilter {
    pub(super) fn matches(&self, stats: &NodeStats) -> bool {
        self.status.matches(stats) && self.content_type.matches(stats) && self.party.matches(stats)
    }

    pub(super) fn filters_stats(&self) -> bool {
        self.status != StatusFilter::All
            || self.content_type != ContentTypeFilter::All
            || self.party != PartyFilter::All
    }
}

impl Default for TreeFilter {
    fn default() -> Self {
        Self {
            host_query: String::new(),
            status: StatusFilter::All,
            content_type: ContentTypeFilter::All,
            party: PartyFilter::All,
            fold_ids: true,
        }
    }
}
