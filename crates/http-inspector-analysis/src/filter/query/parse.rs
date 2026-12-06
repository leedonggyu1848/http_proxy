use std::ops::Range;

use super::predicate::Predicate;
use super::{FieldTerm, FilterDiagnostic, FilterKey, FilterProblem, FilterQuery, TextTerm};

pub(super) fn query(input: &str) -> FilterQuery {
    let mut result = FilterQuery::default();
    for (span, closed) in spans(input, char::is_whitespace) {
        let Some(term) = input.get(span.clone()).filter(|term| !term.is_empty()) else {
            continue;
        };
        let parsed = if closed {
            parse_term(&mut result, term)
        } else {
            result.unclosed_term_start = Some(span.start);
            Err(FilterProblem::UnclosedQuote)
        };
        if let Err(problem) = parsed {
            result.diagnostics.push(FilterDiagnostic { span, problem });
        }
    }
    result
}

fn parse_term(query: &mut FilterQuery, term: &str) -> Result<(), FilterProblem> {
    let (term, excluded) = split_exclusion(term);
    if let Some((key, values)) = term.split_once(':')
        && key_token(key, values)
    {
        if ["body", "req-body", "res-body"]
            .iter()
            .any(|reserved| reserved.eq_ignore_ascii_case(key))
        {
            return Err(FilterProblem::ReservedKey(key.to_owned()));
        }
        let Some(field) = FilterKey::from_name(key) else {
            return Err(FilterProblem::UnknownKey(key.to_owned()));
        };
        let alternatives = spans(values, |c| c == ',')
            .map(|(span, _)| {
                Predicate::parse(field, &unquote(values.get(span).unwrap_or_default()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        query.fields.push(FieldTerm {
            alternatives,
            excluded,
        });
    } else {
        let text = unquote(term);
        if text.is_empty() {
            return Err(FilterProblem::EmptyTerm);
        }
        query.text.push(TextTerm { text, excluded });
    }
    Ok(())
}

pub(super) fn key_for_completion(input: &str, span: Range<usize>) -> Option<(FilterKey, bool)> {
    let (term, excluded) = split_exclusion(input.get(span.clone())?);
    let key = FilterKey::from_name(term.strip_suffix(':')?)?;
    spans(input, char::is_whitespace)
        .take_while(|(found, _)| found.start <= span.start)
        .any(|(found, closed)| closed && found == span)
        .then_some((key, excluded))
}

fn split_exclusion(term: &str) -> (&str, bool) {
    term.strip_prefix('-')
        .filter(|rest| !rest.is_empty())
        .map_or((term, false), |rest| (rest, true))
}

fn key_token(key: &str, value: &str) -> bool {
    let known = FilterKey::from_name(key).is_some()
        || ["body", "req-body", "res-body"]
            .iter()
            .any(|name| name.eq_ignore_ascii_case(key));
    if known {
        return true;
    }
    let port = value.split(['/', '?', '#']).next().unwrap_or_default();
    !key.is_empty()
        && key.bytes().all(|c| c.is_ascii_alphabetic() || c == b'-')
        && !value.starts_with("//")
        && (port.is_empty() || !port.bytes().all(|c| c.is_ascii_digit()))
}

/// Emits ranges separated by delimiters outside double quotes.
fn spans(
    input: &str,
    separator: impl Fn(char) -> bool,
) -> impl Iterator<Item = (Range<usize>, bool)> {
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    input
        .char_indices()
        .map(Some)
        .chain(std::iter::once(None))
        .filter_map(move |item| {
            let Some((index, c)) = item else {
                return Some((start..input.len(), !quoted));
            };
            if std::mem::take(&mut escaped) {
                return None;
            }
            match c {
                '\\' if quoted => escaped = true,
                '"' => quoted = !quoted,
                _ if !quoted && separator(c) => {
                    let range = start..index;
                    start = index + c.len_utf8();
                    return Some((range, true));
                }
                _ => {}
            }
            None
        })
}

fn unquote(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted && matches!(chars.peek(), Some('"' | '\\')) => {
                output.extend(chars.next());
            }
            _ => output.push(c),
        }
    }
    output
}
