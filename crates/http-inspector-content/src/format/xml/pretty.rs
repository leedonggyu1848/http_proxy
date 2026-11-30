//! Indented, highlighted XML that keeps text, `CDATA`, and comments as
//! written.

use super::{Document, Element, NodeKind, XmlFormatError};
use crate::format::tag::{Dialect, Spacing, push_tag};
use crate::format::{
    Formatted, Notice, Styled, TokenKind, comment_align, split_trailing_blank_line,
    starts_with_blank_line,
};

/// Indents element-only content two spaces per level. Elements that hold
/// text, entity references, or `CDATA`, and elements under
/// `xml:space="preserve"`, keep their content exactly as written. Warns
/// when the document was not read to its end.
pub(in crate::format) fn pretty(text: &str) -> Result<Formatted, XmlFormatError> {
    let document = Document::parse(text)?;
    let mut printer = Printer {
        document: &document,
        out: Styled::default(),
    };
    printer.nodes(&document.roots, 0);
    Ok(Formatted {
        styled: printer.out,
        notices: document
            .incomplete_notice()
            .map(Notice::warning)
            .into_iter()
            .collect(),
    })
}

struct Printer<'d, 'a> {
    document: &'d Document<'a>,
    out: Styled,
}

impl Printer<'_, '_> {
    fn nodes(&mut self, indexes: &[usize], depth: usize) {
        for &index in indexes {
            self.node(index, depth);
        }
    }

    fn node(&mut self, index: usize, depth: usize) {
        let Some(node) = self.document.node(index) else {
            return;
        };
        let raw = self.document.slice(&node.range);
        match &node.kind {
            NodeKind::Element(element) => self.element(raw, element, depth),
            NodeKind::Text | NodeKind::Entity if raw.trim().is_empty() => {}
            kind => {
                self.line(depth);
                let trimmed = raw.trim();
                if trimmed.contains('\n') {
                    let align = leaf_align(&self.out.visual_current_line(), kind, trimmed, depth);
                    push_leaf_multiline(&mut self.out, kind, trimmed, &align);
                } else {
                    push_leaf(&mut self.out, kind, trimmed);
                }
            }
        }
    }

    fn element(&mut self, start_tag: &str, element: &Element, depth: usize) {
        self.line(depth);
        push_tag(&mut self.out, start_tag, Dialect::Xml, Spacing::Normalize);
        if element.preserve || has_text(self.document, element) {
            let align = self.verbatim_align(element, depth);
            let last_index = element.children.len().saturating_sub(1);
            for (pos, &child) in element.children.iter().enumerate() {
                let close_depth = (element.end_tag.is_some() && pos == last_index).then_some(depth);
                self.verbatim(child, &align, close_depth);
            }
        } else {
            self.nodes(&element.children, depth + 1);
            if element.end_tag.is_some() && !element.children.is_empty() {
                self.line(depth);
            }
        }
        if let Some(end_tag) = &element.end_tag {
            self.out.indent_line_if_at_start(&"  ".repeat(depth));
            push_raw_tag(&mut self.out, self.document.slice(end_tag));
        }
    }

    /// Alignment prefix for continuation lines inside a verbatim element.
    fn verbatim_align(&self, element: &Element, depth: usize) -> String {
        if let [only] = element.children.as_slice()
            && let Some(node) = self.document.node(*only)
            && node.kind == NodeKind::CData
        {
            let raw = self.document.slice(&node.range);
            return leaf_align(&self.out.visual_current_line(), &node.kind, raw, depth);
        }
        let first_is_blank = element
            .children
            .first()
            .and_then(|&child| self.document.node(child))
            .is_some_and(|node| starts_with_blank_line(self.document.slice(&node.range)));
        if first_is_blank {
            "  ".repeat(depth + 1)
        } else {
            self.out.visual_current_line()
        }
    }

    /// Appends a node and its descendants exactly as written while recording
    /// visual continuation indents for multiline content.
    fn verbatim(&mut self, index: usize, align: &str, close_depth: Option<usize>) {
        let Some(node) = self.document.node(index) else {
            return;
        };
        let raw = self.document.slice(&node.range);
        match &node.kind {
            NodeKind::Element(element) => {
                self.out.indent_line_if_at_start(align);
                push_raw_tag(&mut self.out, raw);
                for &child in &element.children {
                    self.verbatim(child, align, None);
                }
                if let Some(end_tag) = &element.end_tag {
                    self.out.indent_line_if_at_start(align);
                    push_raw_tag(&mut self.out, self.document.slice(end_tag));
                }
            }
            kind => {
                if !raw.is_empty() && !raw.starts_with('\n') && !raw.starts_with("\r\n") {
                    self.out.indent_line_if_at_start(align);
                }
                if let Some(close_depth) = close_depth
                    && *kind == NodeKind::Text
                {
                    let (body, tail) = split_trailing_blank_line(raw);
                    push_leaf_multiline(&mut self.out, kind, body, align);
                    self.out.push_closing_tail(tail, close_depth);
                } else {
                    push_leaf_multiline(&mut self.out, kind, raw, align);
                }
            }
        }
    }

    fn line(&mut self, depth: usize) {
        if !self.out.text().is_empty() {
            self.out.newline(depth);
        }
    }
}

/// Alignment prefix for a multiline non-element node.
fn leaf_align(base_line: &str, kind: &NodeKind, raw: &str, depth: usize) -> String {
    match kind {
        NodeKind::Comment => comment_align(base_line, raw, "<!--"),
        NodeKind::CData => {
            let after = raw.strip_prefix("<![CDATA[").unwrap_or(raw);
            if starts_with_blank_line(after) {
                "  ".repeat(depth + 1)
            } else {
                format!("{base_line}<![CDATA[")
            }
        }
        _ => base_line.to_owned(),
    }
}

/// Whether an element has character content, which makes its whitespace
/// part of the content.
fn has_text(document: &Document<'_>, element: &Element) -> bool {
    element.children.iter().any(|&child| {
        document.node(child).is_some_and(|node| match node.kind {
            NodeKind::Text => !document.slice(&node.range).trim().is_empty(),
            NodeKind::Entity | NodeKind::CData => true,
            _ => false,
        })
    })
}

/// Appends a non-element node with its token kind.
pub(super) fn push_leaf(out: &mut Styled, kind: &NodeKind, raw: &str) {
    if let Some(token_kind) = leaf_token_kind(kind) {
        out.push(raw, token_kind);
    } else {
        push_raw_tag(out, raw);
    }
}

fn push_leaf_multiline(out: &mut Styled, kind: &NodeKind, raw: &str, align: &str) {
    if let Some(token_kind) = leaf_token_kind(kind) {
        out.push_multiline(raw, token_kind, align);
    } else {
        push_raw_tag(out, raw);
    }
}

const fn leaf_token_kind(kind: &NodeKind) -> Option<TokenKind> {
    match kind {
        NodeKind::Element(_) => None,
        NodeKind::Text => Some(TokenKind::Text),
        NodeKind::Entity => Some(TokenKind::Entity),
        NodeKind::CData => Some(TokenKind::CData),
        NodeKind::Comment => Some(TokenKind::Comment),
        NodeKind::Instruction => Some(TokenKind::Instruction),
    }
}

fn push_raw_tag(out: &mut Styled, tag: &str) {
    push_tag(out, tag, Dialect::Xml, Spacing::AsWritten);
}

#[cfg(test)]
mod tests;
