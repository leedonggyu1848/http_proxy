//! JavaScript pretty printer: breaks lines after `{`, `;`, and `,` and before
//! `}`, and indents by brace depth.
//!
//! Only whitespace between tokens changes. Tokens (strings, template
//! literals, regular expressions, comments) are copied unchanged, line ends
//! already in the source are kept so automatic semicolon insertion reads the
//! same, and new line ends are added only where they cannot change how the
//! script parses. The script is never evaluated.

mod lexer;

use super::{Formatted, Notice, Styled, TokenKind, comment_align, starts_with_blank_line};
pub use lexer::JavaScriptFormatError;
use lexer::{Kind, Token};

/// Words shown as keywords.
const KEYWORDS: [&str; 41] = [
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "export",
    "extends",
    "finally",
    "for",
    "from",
    "function",
    "get",
    "if",
    "import",
    "in",
    "instanceof",
    "let",
    "new",
    "of",
    "return",
    "set",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
];
/// Words shown as literal values.
const LITERALS: [&str; 6] = ["true", "false", "null", "undefined", "NaN", "Infinity"];
/// Words that continue the statement of a preceding `}` on the same line.
const CONTINUATIONS: [&str; 7] = [
    "else",
    "catch",
    "finally",
    "while",
    "instanceof",
    "in",
    "of",
];
/// Longest source map URL shown in the notice.
const SOURCE_MAP_URL_CHARS: usize = 120;

/// Formats `text`, or fails when it cannot be tokenized without guessing.
/// Notices say what the script leaves unfinished where the preview was cut
/// and which source map it points to; the source map is never fetched.
pub(super) fn pretty(text: &str) -> Result<Formatted, JavaScriptFormatError> {
    let lexed = lexer::lex(text)?;
    let unfinished = lexed.unfinished.map(|unfinished| {
        Notice::warning(format!(
            "The script preview is incomplete: it ends inside an unfinished {unfinished}. Formatted up to where it ends."
        ))
    });
    let source_map = source_map_url(&lexed.tokens)
        .map(|url| Notice::info(format!("Source map: {url} (not fetched).")));
    Ok(Formatted {
        styled: Printer::default().print(&lexed.tokens),
        notices: unfinished.into_iter().chain(source_map).collect(),
    })
}

#[derive(Default)]
struct Printer {
    out: Styled,
    /// Open brackets, innermost last.
    opens: Vec<char>,
}

/// Where a line break goes between two tokens.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Gap {
    None,
    Space,
    Line,
    BlankLine,
}

impl Printer {
    fn print(mut self, tokens: &[Token<'_>]) -> Styled {
        let mut previous: Option<Token<'_>> = None;
        let mut source_gap = Gap::None;
        for token in tokens {
            if token.kind == Kind::Space {
                source_gap = source_gap.max(space_gap(token.text));
                continue;
            }
            let gap = previous.map_or(Gap::None, |previous| {
                source_gap.max(self.added_gap(previous, *token))
            });
            self.write_gap(gap, *token);
            self.emit(*token, previous);
            self.track_brackets(*token);
            previous = Some(*token);
            source_gap = Gap::None;
        }
        self.out
    }

    fn emit(&mut self, token: Token<'_>, previous: Option<Token<'_>>) {
        let token_kind = kind(token, previous);
        if !token.text.contains('\n') {
            self.out.push(token.text, token_kind);
            return;
        }
        match token.kind {
            Kind::Template => {
                let after = token.text.strip_prefix('`').unwrap_or(token.text);
                if starts_with_blank_line(after) {
                    let depth = self.opens.iter().filter(|open| **open == '{').count();
                    self.out
                        .push_multiline(token.text, token_kind, &"  ".repeat(depth + 1));
                } else {
                    self.out.push_quoted_multiline(token.text, token_kind);
                }
            }
            Kind::String => self.out.push_quoted_multiline(token.text, token_kind),
            Kind::BlockComment => {
                let align = comment_align(&self.out.visual_current_line(), token.text, "/*");
                self.out.push_multiline(token.text, token_kind, &align);
            }
            _ => self.out.push(token.text, token_kind),
        }
    }

    /// A break the printer adds where the source had none.
    fn added_gap(&self, previous: Token<'_>, next: Token<'_>) -> Gap {
        let in_braces = matches!(self.opens.last(), None | Some('{'));
        let break_after = match (previous.kind, previous.text) {
            (Kind::Punct, "{") => next.text != "}",
            (Kind::Punct, ";" | ",") => in_braces,
            (Kind::Punct, "}") => {
                in_braces
                    && match next.kind {
                        Kind::Word => !CONTINUATIONS.contains(&next.text),
                        Kind::String | Kind::Template | Kind::Number | Kind::Regex => true,
                        _ => false,
                    }
            }
            _ => false,
        };
        let break_before = next.kind == Kind::Punct && next.text == "}" && previous.text != "{";
        if break_after || break_before {
            Gap::Line
        } else {
            Gap::None
        }
    }

    fn write_gap(&mut self, gap: Gap, next: Token<'_>) {
        match gap {
            Gap::None => {}
            Gap::Space => self.out.push(" ", TokenKind::Text),
            Gap::Line | Gap::BlankLine => {
                if gap == Gap::BlankLine {
                    self.out.push("\n", TokenKind::Text);
                }
                let depth = self.opens.iter().filter(|open| **open == '{').count();
                let closing = next.kind == Kind::Punct && next.text == "}";
                self.out.newline(depth.saturating_sub(usize::from(closing)));
            }
        }
    }

    fn track_brackets(&mut self, token: Token<'_>) {
        if token.kind != Kind::Punct {
            return;
        }
        match token.text {
            "{" => self.opens.push('{'),
            "(" => self.opens.push('('),
            "[" => self.opens.push('['),
            // The lexer has already checked that brackets match.
            ")" | "]" | "}" => {
                self.opens.pop();
            }
            _ => {}
        }
    }
}

/// The break that whitespace from the source asks for: line ends are kept
/// (at most one blank line), other whitespace becomes one space.
fn space_gap(space: &str) -> Gap {
    let line_ends = space
        .chars()
        .filter(|c| matches!(c, '\n' | '\u{2028}' | '\u{2029}'))
        .count()
        + usize::from(space.contains('\r') && !space.contains('\n'));
    match line_ends {
        0 => Gap::Space,
        1 => Gap::Line,
        _ => Gap::BlankLine,
    }
}

/// How a token is highlighted, given the significant token before it.
fn kind(token: Token<'_>, previous: Option<Token<'_>>) -> TokenKind {
    match token.kind {
        Kind::Space | Kind::Other => TokenKind::Text,
        Kind::LineComment | Kind::BlockComment => TokenKind::Comment,
        Kind::String | Kind::Template => TokenKind::String,
        Kind::Regex => TokenKind::Literal,
        Kind::Number => TokenKind::Number,
        Kind::Punct => TokenKind::Punctuation,
        Kind::Word => {
            let property = previous.is_some_and(|previous| matches!(previous.text, "." | "?."));
            if property {
                TokenKind::Text
            } else if LITERALS.contains(&token.text) {
                TokenKind::Literal
            } else if KEYWORDS.contains(&token.text) {
                TokenKind::Key
            } else {
                TokenKind::Text
            }
        }
    }
}

/// The URL of the last `sourceMappingURL` comment, shortened for display.
fn source_map_url(tokens: &[Token<'_>]) -> Option<String> {
    let url = tokens.iter().rev().find_map(|token| {
        let body = match token.kind {
            Kind::LineComment => token.text.strip_prefix("//")?,
            Kind::BlockComment => token.text.strip_prefix("/*")?.strip_suffix("*/")?,
            _ => return None,
        };
        let url = body
            .strip_prefix("# sourceMappingURL=")
            .or_else(|| body.strip_prefix("@ sourceMappingURL="))?;
        Some(url.trim())
    })?;
    if url.starts_with("data:") {
        return Some("inline data: URL".to_owned());
    }
    let mut shown: String = url.chars().take(SOURCE_MAP_URL_CHARS).collect();
    if shown.len() < url.len() {
        shown.push('…');
    }
    Some(shown)
}

#[cfg(test)]
mod tests;
