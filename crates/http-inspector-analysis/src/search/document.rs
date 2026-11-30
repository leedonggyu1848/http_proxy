//! What one exchange offers to search, and whether it matches a query.
//!
//! Bodies are searched in their decoded preview: the first 8 KiB that the
//! detail panel shows, after removing `Content-Encoding` under the same
//! limits as the preview. Binary bodies are skipped.

use std::collections::HashMap;
use std::sync::Arc;

use super::SearchScope;
use super::text_search::Matcher;
use http_inspector_content::binary;
use http_inspector_content::decode as body_view;
use http_inspector_exchange::{
    BodyLifecycle, BodyPreview, BodySide, Exchange, HeaderPreview, MediaType, Outcome, RecordId,
};

/// The command line uses the same rule to decide when a body is printed as text.
pub use http_inspector_content::binary::is_binary_media_type;

/// Why a body that did not match may still contain the query.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Coverage {
    /// Only the first part of a body was searched.
    pub partial: bool,
    /// A body was binary and was not searched.
    pub binary: bool,
    /// A body could not be decoded and was not searched.
    pub undecodable: bool,
}

impl Coverage {
    const fn add(&mut self, body: &BodyText) {
        match body {
            BodyText::Searchable { partial, .. } => self.partial |= *partial,
            BodyText::Binary => self.binary = true,
            BodyText::Undecodable => self.undecodable = true,
            BodyText::Empty => {}
        }
    }
}

/// The result of checking one exchange.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Checked {
    /// Identifier of the checked exchange.
    pub id: RecordId,
    /// Whether the exchange matched the query.
    pub matched: bool,
    /// Nothing searched can change any more, so the result is final.
    pub settled: bool,
    /// A preview was locked during this check and needs another attempt.
    pub retry: bool,
    /// Set when a term was absent from the searched fields.
    pub coverage: Coverage,
}

/// The searchable form of one body.
#[derive(Debug)]
enum BodyText {
    Searchable { bytes: Vec<u8>, partial: bool },
    Binary,
    Undecodable,
    Empty,
}

/// Decoded bodies of settled exchanges, so a new query does not decompress
/// them again.
#[derive(Default)]
pub struct BodyCache {
    bodies: HashMap<(RecordId, BodySide), Arc<BodyText>>,
}

impl BodyCache {
    /// Forgets bodies of exchanges older than `oldest`. Record ids grow, and
    /// the list drops its oldest records first, so these are no longer shown.
    pub fn forget_before(&mut self, oldest: RecordId) {
        self.bodies
            .retain(|(id, _), _| id.value() >= oldest.value());
    }

    /// Number of cached decoded body previews.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bodies.len()
    }

    /// Reports whether the cache holds no decoded body previews.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }
}

/// Reports whether every part of `record` that search reads is final.
#[must_use]
pub fn is_settled(record: &Exchange) -> bool {
    let ended = |body: &BodyPreview| body.lifecycle() != BodyLifecycle::Streaming;
    let request = record.request().body().is_none_or(ended);
    request
        && match record.outcome() {
            Outcome::InFlight => false,
            Outcome::Response(response) => ended(response.body()),
            _ => true,
        }
}

/// Checks `record` against `matcher` in `scope`.
#[must_use]
pub fn check(
    record: &Exchange,
    matcher: &Matcher,
    scope: SearchScope,
    cache: &mut BodyCache,
) -> Checked {
    let settled = is_settled(record);
    let mut retry = false;
    let mut coverage = Coverage::default();
    let hit = metadata_matches(record, matcher, scope)
        || [BodySide::Request, BodySide::Response]
            .into_iter()
            .filter(|side| scope.covers_body(*side))
            .any(|side| {
                let body = match body_text(record, side, settled, cache) {
                    Ok(Some(body)) => body,
                    Ok(None) => return false,
                    Err(()) => {
                        retry = true;
                        return false;
                    }
                };
                coverage.add(&body);
                matches!(&*body, BodyText::Searchable { bytes, .. } if matcher.is_match(bytes))
            });
    Checked {
        id: record.id(),
        matched: hit,
        settled: settled && (hit || !retry),
        retry: retry && !hit,
        coverage: if hit { Coverage::default() } else { coverage },
    }
}

fn metadata_matches(record: &Exchange, matcher: &Matcher, scope: SearchScope) -> bool {
    let request = record.request();
    let response_headers = match record.outcome() {
        Outcome::Response(response) => Some(response.headers()),
        _ => None,
    };
    let text = |value: &str| matcher.is_match(value.as_bytes());
    (scope.covers_url() && text(request.target()))
        || (scope.covers_headers()
            && (headers_match(request.headers(), matcher)
                || response_headers.is_some_and(|headers| headers_match(headers, matcher))))
        || (scope == SearchScope::All
            && (text(request.method().as_str()) || outcome_matches(record.outcome(), matcher)))
}

/// Matches the status code, failure stage and message, or the keyword of
/// an outcome without text, such as `pending` or `tunnel`. Response
/// headers are matched with the other headers.
#[must_use]
pub fn outcome_matches(outcome: &Outcome, matcher: &Matcher) -> bool {
    match outcome {
        Outcome::Response(response) => matcher.is_match(response.status().as_str().as_bytes()),
        Outcome::Failed { stage, message } => {
            matcher.is_match(stage.to_string().as_bytes()) || matcher.is_match(message.as_bytes())
        }
        Outcome::InFlight
        | Outcome::Tunnel(_)
        | Outcome::InspectionEstablished
        | Outcome::Cancelled
        | Outcome::Incomplete => matcher.is_match(outcome_label(outcome).as_bytes()),
    }
}

/// Lowercase search keyword for outcomes that carry no searchable text.
const fn outcome_label(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::InFlight => "pending",
        Outcome::Response(_) => "response",
        Outcome::Tunnel(_) => "tunnel",
        Outcome::InspectionEstablished => "https inspection",
        Outcome::Failed { .. } => "failed",
        Outcome::Cancelled => "cancelled",
        Outcome::Incomplete => "incomplete",
    }
}

/// Matches header names and the values kept at capture. Values such as
/// `Authorization` were replaced before they reached analysis, so their
/// original text cannot be found.
#[must_use]
pub fn headers_match(headers: &HeaderPreview, matcher: &Matcher) -> bool {
    headers.entries().iter().any(|header| {
        matcher.is_match(header.name().as_bytes()) || matcher.is_match(header.value().as_bytes())
    })
}

/// The searchable text of one body, decoded once and cached when settled.
/// `Ok(None)` when no body exists, or `Err(())` when the preview is locked.
fn body_text(
    record: &Exchange,
    side: BodySide,
    settled: bool,
    cache: &mut BodyCache,
) -> Result<Option<Arc<BodyText>>, ()> {
    let key = (record.id(), side);
    if let Some(body) = cache.bodies.get(&key) {
        return Ok(Some(Arc::clone(body)));
    }
    let (body, headers, media_type) = match (side, record.outcome()) {
        (BodySide::Request, _) => {
            let request = record.request();
            let Some(body) = request.body() else {
                return Ok(None);
            };
            (body, request.headers(), request.media_type())
        }
        (BodySide::Response, Outcome::Response(response)) => {
            (response.body(), response.headers(), response.media_type())
        }
        (BodySide::Response, _) => return Ok(None),
    };
    let snapshot = body.snapshot().ok_or(())?;
    let encodings: Vec<&str> = headers.get("content-encoding").collect();
    let text = Arc::new(searchable(
        snapshot.bytes(),
        &encodings,
        media_type,
        !snapshot.is_complete(),
    ));
    if settled {
        cache.bodies.insert(key, Arc::clone(&text));
    }
    Ok(Some(text))
}

/// Decodes retained bytes into searchable text. `incomplete` means the
/// retained bytes are not the whole body.
fn searchable(
    bytes: &[u8],
    encodings: &[&str],
    media_type: Option<&MediaType>,
    incomplete: bool,
) -> BodyText {
    if bytes.is_empty() {
        return if incomplete {
            BodyText::Searchable {
                bytes: Vec::new(),
                partial: true,
            }
        } else {
            BodyText::Empty
        };
    }
    if media_type.is_some_and(is_binary_media_type) {
        return BodyText::Binary;
    }
    let Ok(decoded) = body_view::decode_prefix(bytes, encodings) else {
        return BodyText::Undecodable;
    };
    if binary::has_binary_head(&decoded.bytes) {
        return BodyText::Binary;
    }
    BodyText::Searchable {
        partial: decoded.cut || incomplete,
        bytes: decoded.bytes,
    }
}

#[cfg(test)]
mod tests;
