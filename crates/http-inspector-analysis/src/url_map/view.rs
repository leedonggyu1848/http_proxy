//! View projection of [`UrlMap`] supporting ID folding, filtering, sorting,
//! and virtualized row flattening. The URL map and endpoint details use the
//! same ID classification so their folded paths agree.

use std::time::Instant;

use super::stats::NodeStats;
use super::tree::NodeId;

mod build;
mod filter;
mod key;

pub use build::build_view_roots;
pub use filter::{
    ContentTypeFilter, PartyFilter, SortDirection, StatusFilter, TreeFilter, TreeSortField,
};
pub use key::{RequestScope, ViewNodeKey};

/// Projected tree node after optional ID folding, filtering, and sorting.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub struct ViewNode {
    /// Stable node key across updates.
    pub key: ViewNodeKey,
    /// Display text for this node (percent-decoded for display only).
    pub label: String,
    /// Depth from origin root (`0` for origin root).
    pub depth: usize,
    /// Whether this node is an origin root.
    pub is_origin: bool,
    /// Whether this node represents a folded `{id}` template.
    pub is_folded_id: bool,
    /// Number of raw sibling segments folded into this node (0 if not folded).
    pub folded_count: usize,
    /// Direct hit statistics on this node.
    pub direct: NodeStats,
    /// Subtree aggregate statistics.
    pub subtree: NodeStats,
    /// Newest creation time among raw nodes merged into this view node.
    pub created_at: Instant,
    /// Raw [`NodeId`]s used to merge endpoint schemas for this view node.
    pub raw_node_ids: Vec<NodeId>,
    /// Sorted, filtered child nodes.
    pub children: Vec<Self>,
}

/// Kind of node represented by a [`VisibleRow`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowKind {
    /// Top-level origin root (`scheme://host[:port]`).
    Origin,
    /// Literal path segment.
    Segment,
    /// Folded `{id}` template representing `count` distinct ID segments.
    FoldedId {
        /// Number of distinct raw IDs folded into this row.
        count: usize,
    },
}

/// Expand/collapse state of a [`VisibleRow`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowExpansion {
    /// Row has no visible children.
    Leaf,
    /// Row has children and is currently collapsed.
    Collapsed,
    /// Row has children and is currently expanded.
    Expanded,
}

impl RowExpansion {
    /// Reports whether the row can be expanded or collapsed.
    #[must_use]
    pub const fn is_expandable(self) -> bool {
        !matches!(self, Self::Leaf)
    }

    /// Reports whether the row is currently expanded.
    #[must_use]
    pub const fn is_expanded(self) -> bool {
        matches!(self, Self::Expanded)
    }
}

/// One flattened visible row for virtualized `ScrollArea::show_rows` rendering.
#[derive(Clone, Debug)]
pub struct VisibleRow {
    /// Stable key of this row's node.
    pub key: ViewNodeKey,
    /// Stable key of the parent row, if any (used for Left-arrow navigation).
    pub parent: Option<ViewNodeKey>,
    /// Display label.
    pub label: String,
    /// Nesting depth (`0` for origin root).
    pub depth: usize,
    /// Structural kind of this row.
    pub kind: RowKind,
    /// Whether this row is a leaf, collapsed, or expanded.
    pub expansion: RowExpansion,
    /// Rolled-up subtree statistics displayed inline.
    pub subtree: NodeStats,
    /// Creation timestamp for brief new-node highlight.
    pub created_at: Instant,
}

/// Flattens `roots` into visible rows according to `is_expanded`.
pub fn flatten_visible(
    roots: &[ViewNode],
    is_expanded: &impl Fn(&ViewNodeKey, usize) -> bool,
) -> Vec<VisibleRow> {
    let mut rows = Vec::new();
    for root in roots {
        push_visible(root, None, is_expanded, &mut rows);
    }
    rows
}

/// Looks up a [`ViewNode`] by its [`ViewNodeKey`] inside projected `roots`.
#[must_use]
pub fn find_view_node<'a>(roots: &'a [ViewNode], key: &ViewNodeKey) -> Option<&'a ViewNode> {
    let mut current = roots.iter().find(|root| root.key.origin == key.origin)?;
    if key.path.is_empty() {
        return Some(current);
    }
    for depth in 1..=key.path.len() {
        let prefix = key.path.get(..depth)?;
        current = current
            .children
            .iter()
            .find(|child| child.key.path.as_slice() == prefix)?;
    }
    Some(current)
}

fn push_visible(
    node: &ViewNode,
    parent: Option<&ViewNodeKey>,
    is_expanded: &impl Fn(&ViewNodeKey, usize) -> bool,
    out: &mut Vec<VisibleRow>,
) {
    let expansion = if node.children.is_empty() {
        RowExpansion::Leaf
    } else if is_expanded(&node.key, node.depth) {
        RowExpansion::Expanded
    } else {
        RowExpansion::Collapsed
    };
    let kind = if node.is_origin {
        RowKind::Origin
    } else if node.is_folded_id {
        RowKind::FoldedId {
            count: node.folded_count,
        }
    } else {
        RowKind::Segment
    };
    out.push(VisibleRow {
        key: node.key.clone(),
        parent: parent.cloned(),
        label: node.label.clone(),
        depth: node.depth,
        kind,
        expansion,
        subtree: node.subtree.clone(),
        created_at: node.created_at,
    });
    if expansion.is_expanded() {
        for child in &node.children {
            push_visible(child, Some(&node.key), is_expanded, out);
        }
    }
}

#[cfg(test)]
mod tests;
