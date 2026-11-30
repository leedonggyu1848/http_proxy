//! Builds the [`TreeModel`] of an XML preview, with an `XPath` for every
//! element. Document parsing applies the node and depth limits.

use super::pretty::push_leaf;
use super::{Document, Element, NodeKind, XmlFormatError};
use crate::format::tag::{Dialect, Spacing, push_tag};
use crate::format::tree::{CopyLabels, TreeModel, TreeNode, elide};
use crate::format::{Styled, TokenKind};

const COPY: CopyLabels = CopyLabels {
    path: "Copy XPath",
    value: "Copy value (XML)",
};

/// Builds the rows of `text` as far as it could be read. Whitespace-only
/// text is left out; fails when `text` has no element.
pub(in crate::format) fn build(text: &str) -> Result<TreeModel, XmlFormatError> {
    let document = Document::parse(text)?;
    let mut builder = Builder {
        document: &document,
        nodes: Vec::new(),
    };
    builder.children(&document.roots, None, "", 0);
    Ok(TreeModel::new(
        builder.nodes,
        document.incomplete_notice(),
        COPY,
    ))
}

struct Builder<'d, 'a> {
    document: &'d Document<'a>,
    nodes: Vec<TreeNode>,
}

impl Builder<'_, '_> {
    /// Adds the rows of `indexes` under the row `parent`, whose element is
    /// at `parent_path`, and returns how many rows were added.
    fn children(
        &mut self,
        indexes: &[usize],
        parent: Option<usize>,
        parent_path: &str,
        depth: usize,
    ) -> usize {
        let document = self.document;
        let names = indexes
            .iter()
            .map(|&index| element_name(document, index))
            .collect::<Vec<_>>();
        let mut count = 0;
        for (position, &index) in indexes.iter().enumerate() {
            let Some(node) = document.node(index) else {
                continue;
            };
            let raw = document.slice(&node.range);
            match (&node.kind, names.get(position).copied().flatten()) {
                (NodeKind::Element(element), Some(name)) => {
                    let path = xpath(parent_path, name, &names, position);
                    self.element(index, element, path, parent, depth);
                }
                (NodeKind::Text, _) if raw.trim().is_empty() => continue,
                (kind, _) => {
                    let mut label = Styled::default();
                    push_leaf(&mut label, kind, &row_text(raw.trim()));
                    self.push(label, None, raw.to_owned(), parent, depth);
                }
            }
            count += 1;
        }
        count
    }

    fn element(
        &mut self,
        index: usize,
        element: &Element,
        path: String,
        parent: Option<usize>,
        depth: usize,
    ) {
        let document = self.document;
        let start_tag = document
            .node(index)
            .map_or("", |node| document.slice(&node.range));
        let value = document
            .text
            .get(start(document, index)..end(document, index))
            .unwrap_or_default()
            .to_owned();
        let mut label = Styled::default();
        push_tag(
            &mut label,
            &row_text(start_tag),
            Dialect::Xml,
            Spacing::Normalize,
        );
        if let Some(text) = self.only_text(element) {
            label.push(&row_text(text.trim()), TokenKind::Text);
            if let Some(end_tag) = &element.end_tag {
                push_tag(
                    &mut label,
                    document.slice(end_tag),
                    Dialect::Xml,
                    Spacing::Normalize,
                );
            }
            self.push(label, Some(path), value, parent, depth);
            return;
        }
        let row = self.push(label, Some(path.clone()), value, parent, depth);
        let count = self.children(&element.children, Some(row), &path, depth + 1);
        if count > 0
            && let Some(node) = self.nodes.get_mut(row)
        {
            let noun = if count == 1 { "child" } else { "children" };
            node.summary = Some(format!("… {count} {noun}"));
        }
    }

    /// The text of an element whose only content is one text node.
    fn only_text(&self, element: &Element) -> Option<&str> {
        let [child] = element.children.as_slice() else {
            return None;
        };
        let node = self.document.node(*child)?;
        (node.kind == NodeKind::Text).then(|| self.document.slice(&node.range))
    }

    fn push(
        &mut self,
        label: Styled,
        path: Option<String>,
        value: String,
        parent: Option<usize>,
        depth: usize,
    ) -> usize {
        self.nodes.push(TreeNode {
            name: label.text().to_owned(),
            label,
            path,
            value,
            summary: None,
            parent,
            depth,
        });
        self.nodes.len() - 1
    }
}

fn start(document: &Document<'_>, index: usize) -> usize {
    document.node(index).map_or(0, |node| node.range.start)
}

/// Where the source of the node at `index` ends: after the closing tag of
/// an element, or after its last descendant when it was cut off.
fn end(document: &Document<'_>, index: usize) -> usize {
    let Some(node) = document.node(index) else {
        return 0;
    };
    match &node.kind {
        NodeKind::Element(Element {
            end_tag: Some(end_tag),
            ..
        }) => end_tag.end,
        NodeKind::Element(element) => element.children.last().map_or(node.range.end, |&last| {
            end(document, last).max(node.range.end)
        }),
        _ => node.range.end,
    }
}

fn element_name<'a>(document: &Document<'a>, index: usize) -> Option<&'a str> {
    match &document.node(index)?.kind {
        NodeKind::Element(element) => Some(document.slice(&element.name)),
        _ => None,
    }
}

/// `XPath` of the element `name` at `position` among its siblings' `names`,
/// with a 1-based index when siblings share the name.
fn xpath(parent: &str, name: &str, names: &[Option<&str>], position: usize) -> String {
    let same = |other: Option<&str>| other == Some(name);
    let total = names.iter().filter(|other| same(**other)).count();
    if total > 1 {
        let index = names
            .iter()
            .take(position + 1)
            .filter(|other| same(**other))
            .count();
        format!("{parent}/{name}[{index}]")
    } else {
        format!("{parent}/{name}")
    }
}

/// Collapses runs of whitespace so a row stays on one line, then elides it.
fn row_text(text: &str) -> String {
    elide(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests;
