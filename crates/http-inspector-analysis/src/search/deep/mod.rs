//! Explicit full-body searches. Body bytes never leave the worker thread.

use http_inspector_content::{binary, view::VIEW_BODY_LIMIT_BYTES};
use http_inspector_exchange::{BodySide, BodySource, Exchange, Outcome, ReadBodyOutcome, RecordId};

use super::{BodyCache, Query, document};

mod worker;
pub use worker::{DeepReport, DeepSearchWorker};

/// Result for one body direction. Only `Incomplete` counts as partly stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeepOutcome {
    Searched,
    Binary,
    Incomplete,
    TooLarge,
    DecodeFailed,
    Unavailable,
    NotFound,
}

/// Compact result; decoded buffers are dropped before reporting it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeepChecked {
    pub id: RecordId,
    pub matched: bool,
    pub request: DeepOutcome,
    pub response: DeepOutcome,
}

fn check(
    record: &Exchange,
    query: &Query,
    source: &dyn BodySource,
    current: &impl Fn() -> bool,
) -> Option<DeepChecked> {
    if !current() {
        return None;
    }
    let mut result = DeepChecked {
        id: record.id(),
        matched: false,
        request: DeepOutcome::Incomplete,
        response: DeepOutcome::Incomplete,
    };
    if !document::is_settled(record) {
        return Some(result);
    }
    let mut cache = BodyCache::default();
    let mut hits: Vec<_> = query
        .terms
        .matchers()
        .map(|(matcher, excluded)| {
            let checked = document::check(record, matcher, query.scope, &mut cache);
            checked.matched || (excluded && checked.retry)
        })
        .collect();
    for side in [BodySide::Request, BodySide::Response] {
        if !current() {
            return None;
        }
        let outcome = read(record, side, source, |bytes| {
            if current() && query.scope.covers_body(side) {
                for (hit, (matcher, excluded)) in hits.iter_mut().zip(query.terms.matchers()) {
                    if !excluded {
                        *hit |= matcher.is_match(bytes);
                    }
                }
            }
        });
        // BodySource may have waited for the writer for up to 60 seconds.
        if !current() {
            return None;
        }
        match side {
            BodySide::Request => result.request = outcome,
            BodySide::Response => result.response = outcome,
        }
    }
    result.matched = query.terms.supports_deep_search()
        && hits
            .iter()
            .zip(query.terms.matchers())
            .all(|(hit, (_, excluded))| *hit != excluded);
    Some(result)
}

fn read(
    record: &Exchange,
    side: BodySide,
    source: &dyn BodySource,
    search: impl FnOnce(&[u8]),
) -> DeepOutcome {
    let media = match side {
        BodySide::Request => record.request().media_type(),
        BodySide::Response => match record.outcome() {
            Outcome::Response(response) => response.media_type(),
            _ => None,
        },
    };
    if media.is_some_and(binary::is_binary_media_type) {
        return DeepOutcome::Binary;
    }
    match source.read(record, side, VIEW_BODY_LIMIT_BYTES) {
        ReadBodyOutcome::Complete(bytes) => {
            if binary::has_binary_head(&bytes) {
                DeepOutcome::Binary
            } else {
                search(&bytes);
                DeepOutcome::Searched
            }
        }
        ReadBodyOutcome::Incomplete => DeepOutcome::Incomplete,
        ReadBodyOutcome::TooLarge => DeepOutcome::TooLarge,
        ReadBodyOutcome::DecodeFailed => DeepOutcome::DecodeFailed,
        ReadBodyOutcome::Unavailable => DeepOutcome::Unavailable,
        ReadBodyOutcome::NotFound => DeepOutcome::NotFound,
    }
}

#[cfg(test)]
mod tests;
