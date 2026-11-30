//! Token-based HTML and XML pretty printer that tolerates truncated and
//! unbalanced markup.

use super::tag::{Dialect, Spacing, push_tag};
use super::{
    Styled, TokenKind, comment_align, split_trailing_blank_line, split_while,
    starts_with_blank_line,
};

/// HTML elements that never have a closing tag.
const VOID_ELEMENTS: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
/// HTML elements whose content is shown exactly as written: raw text
/// rather than markup (`script`, `style`), or text whose whitespace is
/// meaningful (`pre`, `textarea`).
const VERBATIM_ELEMENTS: [&str; 4] = ["script", "style", "pre", "textarea"];
/// Longest text kept on the same line as its enclosing tags.
const INLINE_TEXT: usize = 80;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Node<'a> {
    /// `<!DOCTYPE …>`, `<?xml …?>`, and other declarations.
    Declaration(&'a str),
    Comment(&'a str),
    Open {
        tag: &'a str,
        name: &'a str,
        has_content: bool,
    },
    Close {
        tag: &'a str,
        name: &'a str,
    },
    Text(&'a str),
    /// Content of a [`VERBATIM_ELEMENTS`] element, never trimmed or re-indented.
    Verbatim(&'a str),
}

/// Reason HTML/markup input could not be formatted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MarkupFormatError {
    #[error("no tags found")]
    NoTagsFound,
}

/// Puts each tag, comment, and text run on its own line and indents element
/// content. Short text stays inline between its opening and closing tags.
pub(super) fn pretty(text: &str) -> Result<Styled, MarkupFormatError> {
    let nodes = lex(text);
    if nodes.iter().all(|node| matches!(node, Node::Text(_))) {
        return Err(MarkupFormatError::NoTagsFound);
    }
    let mut out = Styled::default();
    let mut depth = 0_usize;
    let mut index = 0;
    while let Some(node) = nodes.get(index).copied() {
        index += 1;
        match node {
            Node::Declaration(declaration) => {
                line(&mut out, depth);
                if declaration.contains('\n') {
                    let align = out.visual_current_line();
                    out.push_multiline(declaration, TokenKind::Tag, &align);
                } else {
                    out.push(declaration, TokenKind::Tag);
                }
            }
            Node::Comment(comment) => {
                line(&mut out, depth);
                if comment.contains('\n') {
                    let align = comment_align(&out.visual_current_line(), comment, "<!--");
                    out.push_multiline(comment, TokenKind::Comment, &align);
                } else {
                    out.push(comment, TokenKind::Comment);
                }
            }
            // Only reached when the closing tag was cut off.
            Node::Verbatim(text) => push_verbatim_text(&mut out, text, depth, None),
            Node::Text(text) => {
                for text_line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
                    line(&mut out, depth);
                    out.push(text_line, TokenKind::Text);
                }
            }
            Node::Open {
                tag,
                name,
                has_content,
            } => {
                line(&mut out, depth);
                push_tag(&mut out, tag, Dialect::Html, Spacing::Normalize);
                if has_content {
                    let inline = inline_content(&nodes, index, name);
                    if let Some((consumed, text, close)) = inline {
                        push_verbatim_text(&mut out, text, depth + 1, Some(depth));
                        out.indent_line_if_at_start(&"  ".repeat(depth));
                        push_tag(&mut out, close, Dialect::Html, Spacing::Normalize);
                        index += consumed;
                    } else {
                        depth += 1;
                    }
                }
            }
            Node::Close { tag, .. } => {
                depth = depth.saturating_sub(1);
                line(&mut out, depth);
                push_tag(&mut out, tag, Dialect::Html, Spacing::Normalize);
            }
        }
    }
    Ok(out)
}

fn push_verbatim_text(
    out: &mut Styled,
    text: &str,
    block_depth: usize,
    close_depth: Option<usize>,
) {
    if !text.contains('\n') {
        out.push(text, TokenKind::Text);
        return;
    }
    let align = if starts_with_blank_line(text) {
        "  ".repeat(block_depth)
    } else {
        out.visual_current_line()
    };
    if let Some(close_depth) = close_depth {
        let (body, tail) = split_trailing_blank_line(text);
        out.push_multiline(body, TokenKind::Text, &align);
        out.push_closing_tail(tail, close_depth);
    } else {
        out.push_multiline(text, TokenKind::Text, &align);
    }
}

/// Finds `[short text] </name>` or `verbatim content </name>` right after an
/// opening tag and returns how many nodes it spans, the text to show between
/// the tags, and the closing tag.
fn inline_content<'a>(
    nodes: &[Node<'a>],
    index: usize,
    name: &str,
) -> Option<(usize, &'a str, &'a str)> {
    let closes = |node: Option<&Node<'a>>| match node {
        Some(Node::Close { tag, name: close }) if close.eq_ignore_ascii_case(name) => Some(*tag),
        _ => None,
    };
    if let Some(close) = closes(nodes.get(index)) {
        return Some((1, "", close));
    }
    if let Some(Node::Verbatim(text)) = nodes.get(index) {
        return Some((2, text, closes(nodes.get(index + 1))?));
    }
    let Some(Node::Text(text)) = nodes.get(index) else {
        return None;
    };
    let text = text.trim();
    let close = closes(nodes.get(index + 1))?;
    (!text.contains('\n') && text.chars().count() <= INLINE_TEXT).then_some((2, text, close))
}

fn line(out: &mut Styled, depth: usize) {
    if !out.text().is_empty() {
        out.newline(depth);
    }
}

fn lex(text: &str) -> Vec<Node<'_>> {
    let mut nodes = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (node, after) = next_node(rest);
        nodes.push(node);
        rest = after;
        if let Node::Open {
            name,
            has_content: true,
            ..
        } = node
            && VERBATIM_ELEMENTS
                .iter()
                .any(|verbatim| verbatim.eq_ignore_ascii_case(name))
        {
            let end = find_ignore_case(rest, &format!("</{name}")).unwrap_or(rest.len());
            let (content, after) = rest.split_at(end);
            if !content.is_empty() {
                nodes.push(Node::Verbatim(content));
            }
            rest = after;
        }
    }
    nodes
}

fn next_node(rest: &str) -> (Node<'_>, &str) {
    if rest.starts_with("<!--") {
        let (comment, after) = split_after(rest, "-->");
        return (Node::Comment(comment), after);
    }
    if rest.starts_with("<![CDATA[") {
        let (cdata, after) = split_after(rest, "]]>");
        return (Node::Text(cdata), after);
    }
    if rest.starts_with("<!") || rest.starts_with("<?") {
        let (declaration, after) = split_after(rest, ">");
        return (Node::Declaration(declaration), after);
    }
    let mut chars = rest.chars();
    let opening = chars.next() == Some('<');
    let closing = opening && rest.starts_with("</");
    let name_start = chars
        .nth(usize::from(closing))
        .is_some_and(char::is_alphabetic);
    if !opening || !name_start {
        // Text runs to the next `<`, past a `<` that starts no tag.
        let end = rest
            .char_indices()
            .skip(1)
            .find(|(_, c)| *c == '<')
            .map_or(rest.len(), |(index, _)| index);
        let (text, after) = rest.split_at(end);
        return (Node::Text(text), after);
    }
    let (tag, after) = rest.split_at(tag_len(rest));
    let name = tag_name(tag);
    let node = if closing {
        Node::Close { tag, name }
    } else {
        Node::Open {
            tag,
            name,
            has_content: !tag.ends_with("/>")
                && !VOID_ELEMENTS
                    .iter()
                    .any(|void| void.eq_ignore_ascii_case(name)),
        }
    };
    (node, after)
}

/// Splits after the first `end`, or at the end of `text` when it is missing.
fn split_after<'a>(text: &'a str, end: &str) -> (&'a str, &'a str) {
    text.split_at(text.find(end).map_or(text.len(), |index| index + end.len()))
}

fn find_ignore_case(text: &str, needle: &str) -> Option<usize> {
    text.char_indices().map(|(index, _)| index).find(|&index| {
        text.get(index..index + needle.len())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(needle))
    })
}

/// Length of the tag at the start of `text` up to its `>`, skipping quoted
/// attribute values, or the rest of `text` when the tag is unterminated.
fn tag_len(text: &str) -> usize {
    let mut quote = None;
    for (index, c) in text.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            (None, '>') => return index + 1,
            _ => {}
        }
    }
    text.len()
}

fn tag_name(tag: &str) -> &str {
    let inner = tag.trim_start_matches('<').trim_start_matches('/');
    split_while(inner, |c| !c.is_whitespace() && !matches!(c, '/' | '>')).0
}

#[cfg(test)]
mod tests;
