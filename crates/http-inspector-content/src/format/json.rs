//! Token-based JSON pretty printer that tolerates truncated input.

use super::{Styled, TokenKind, split_while};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Lexeme<'a> {
    Open(&'a str),
    Close(&'a str),
    Comma,
    Colon,
    String(&'a str),
    Number(&'a str),
    Literal(&'a str),
}

impl<'a> Lexeme<'a> {
    pub(super) const fn text(self) -> &'a str {
        match self {
            Self::Open(text)
            | Self::Close(text)
            | Self::String(text)
            | Self::Number(text)
            | Self::Literal(text) => text,
            Self::Comma => ",",
            Self::Colon => ":",
        }
    }
}

const LITERALS: [&str; 3] = ["true", "false", "null"];

/// Reason JSON input could not be formatted or parsed into a tree.
#[derive(Debug, thiserror::Error)]
pub enum JsonFormatError {
    #[error("unexpected {found:?} at byte {offset}")]
    UnexpectedChar { found: char, offset: usize },
    #[error("unexpected word {word:?} at byte {offset}")]
    UnexpectedWord { word: String, offset: usize },
    #[error("JSON preview nesting exceeds 64 levels")]
    PreviewNestingTooDeep,
    #[error("unexpected data after JSON value")]
    TrailingData,
    #[error("invalid JSON offset")]
    InvalidOffset,
    #[error("unfinished JSON value")]
    UnfinishedValue,
    #[error("invalid JSON whitespace")]
    InvalidWhitespace,
    #[error("unexpected JSON token")]
    UnexpectedToken,
    #[error("tree limit exceeded ({max_depth} levels, {max_nodes} nodes)")]
    TreeLimitExceeded { max_depth: usize, max_nodes: usize },
    #[error(transparent)]
    InvalidString(#[from] serde_json::Error),
    #[error("invalid JSON value")]
    InvalidValue,
    #[error("invalid JSON span")]
    InvalidSpan,
    #[error("missing JSON node")]
    MissingNode,
    #[error("expected JSON key")]
    ExpectedKey,
    #[error("expected comma or closing bracket")]
    ExpectedSeparatorOrClose,
}

/// Indents JSON two spaces per level. Unbalanced brackets and an unfinished
/// last token are shown as they are; characters that cannot start a JSON
/// token fail with their byte offset.
pub(super) fn pretty(text: &str) -> Result<Styled, JsonFormatError> {
    let lexemes = lex(text)?;
    let mut out = Styled::default();
    let mut depth = 0_usize;
    let mut lexemes = lexemes.into_iter().peekable();
    while let Some(lexeme) = lexemes.next() {
        let next = lexemes.peek().copied();
        match lexeme {
            Lexeme::Open(open) => {
                out.push(open, TokenKind::Punctuation);
                if let Some(Lexeme::Close(close)) = next {
                    out.push(close, TokenKind::Punctuation);
                    lexemes.next();
                } else {
                    depth += 1;
                    if depth > 64 {
                        return Err(JsonFormatError::PreviewNestingTooDeep);
                    }
                    if next.is_some() {
                        out.newline(depth);
                    }
                }
            }
            Lexeme::Close(close) => {
                depth = depth.saturating_sub(1);
                if !out.text().is_empty() {
                    out.newline(depth);
                }
                out.push(close, TokenKind::Punctuation);
            }
            Lexeme::Comma => {
                out.push(",", TokenKind::Punctuation);
                if next.is_some() {
                    out.newline(depth);
                }
            }
            Lexeme::Colon => {
                out.push(":", TokenKind::Punctuation);
                out.push(" ", TokenKind::Text);
            }
            Lexeme::String(string) => {
                let kind = if next == Some(Lexeme::Colon) {
                    TokenKind::Key
                } else {
                    TokenKind::String
                };
                out.push_quoted_multiline(string, kind);
            }
            Lexeme::Number(number) => out.push(number, TokenKind::Number),
            Lexeme::Literal(literal) => out.push(literal, TokenKind::Literal),
        }
    }
    Ok(out)
}

pub(super) fn lex(text: &str) -> Result<Vec<Lexeme<'_>>, JsonFormatError> {
    let mut lexemes = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let offset = text.len() - rest.len();
        let (piece, after) = match first {
            '{' | '[' | '}' | ']' | ',' | ':' => rest.split_at(1),
            '"' => rest.split_at(string_len(rest)),
            '-' | '0'..='9' => split_while(rest, |c| {
                c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')
            }),
            'a'..='z' => split_while(rest, |c| c.is_ascii_alphabetic()),
            other => {
                return Err(JsonFormatError::UnexpectedChar {
                    found: other,
                    offset,
                });
            }
        };
        let lexeme = match first {
            '{' | '[' => Lexeme::Open(piece),
            '}' | ']' => Lexeme::Close(piece),
            ',' => Lexeme::Comma,
            ':' => Lexeme::Colon,
            '"' => Lexeme::String(piece),
            'a'..='z' if is_literal(piece, after.is_empty()) => Lexeme::Literal(piece),
            'a'..='z' => {
                return Err(JsonFormatError::UnexpectedWord {
                    word: piece.to_owned(),
                    offset,
                });
            }
            _ => Lexeme::Number(piece),
        };
        lexemes.push(lexeme);
        rest = after.trim_start();
    }
    Ok(lexemes)
}

/// Accepts JSON literals, and their prefixes when the input was cut there.
fn is_literal(word: &str, at_end: bool) -> bool {
    LITERALS
        .iter()
        .any(|literal| *literal == word || (at_end && literal.starts_with(word)))
}

/// Length of the string starting at the opening quote of `text`, including
/// the closing quote, or the rest of `text` when the string is unterminated.
fn string_len(text: &str) -> usize {
    let mut escaped = false;
    for (index, c) in text.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            return index + 1;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests;
