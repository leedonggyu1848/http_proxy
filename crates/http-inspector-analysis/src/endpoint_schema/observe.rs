//! Turns one finished [`Exchange`] into an [`EndpointObservation`].
//!
//! This is the boundary where captured request data enters schema
//! aggregation: header values, query values, credentials and body values are
//! read here only to name their type and are never copied out.

use super::body::{BodyAnalysis, BodyParse, ExclusionReason};
use super::endpoint::{BodyObservation, EndpointObservation, ResponseObservation};
use super::value::ValueShape;
use crate::url::{classify_id_segment, parse_exchange_target, visit_query_values};
use http_inspector_content::detect as content_detect;
use http_inspector_exchange::{
    BodyLifecycle, BodyPreview, BodySide, BodySource, Exchange, HeaderPreview, MediaType, Outcome,
    ReadBodyOutcome,
};

/// Largest decoded body described; larger bodies are excluded as too large.
pub const MAX_ANALYZED_BODY_BYTES: usize = 1024 * 1024;
/// Longest header name kept, in bytes.
const MAX_HEADER_NAME_BYTES: usize = 64;

/// Request headers every client sends or that describe the transport or
/// the body rather than the API. They are left out of the custom header list.
const STANDARD_HEADERS: &[&str] = &[
    "accept",
    "accept-charset",
    "accept-encoding",
    "accept-language",
    "cache-control",
    "connection",
    "content-encoding",
    "content-length",
    "content-type",
    "date",
    "dnt",
    "expect",
    "forwarded",
    "from",
    "host",
    "if-match",
    "if-modified-since",
    "if-none-match",
    "if-range",
    "if-unmodified-since",
    "keep-alive",
    "max-forwards",
    "origin",
    "pragma",
    "priority",
    "proxy-connection",
    "range",
    "referer",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "upgrade-insecure-requests",
    "user-agent",
    "via",
];

/// Headers that carry credentials; they are reported as authentication
/// schemes instead of header names.
const CREDENTIAL_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "x-api-key",
    "api-key",
    "apikey",
    "x-apikey",
    "x-auth-token",
    "x-access-token",
];

/// Describes the structure of a finished exchange, reading structured
/// bodies from `bodies`.
#[must_use]
pub fn observe_exchange(exchange: &Exchange, bodies: &dyn BodySource) -> EndpointObservation {
    let request = exchange.request();
    let path_ids =
        parse_exchange_target(request.target(), exchange.source()).map_or_default(|url| {
            url.segments()
                .iter()
                .enumerate()
                .filter_map(|(position, segment)| {
                    classify_id_segment(segment).map(|kind| (position, kind))
                })
                .collect()
        });
    let mut query = Vec::new();
    visit_query_values(request.target(), |name, value| {
        query.push((name, ValueShape::of_text(value)));
    });
    let request_body = describe_body(
        bodies,
        exchange,
        BodySide::Request,
        request.body(),
        request.headers(),
        request.media_type(),
    );
    let response = match exchange.outcome() {
        Outcome::Response(response) => ResponseObservation::Received {
            status: response.status().as_u16(),
            body: describe_body(
                bodies,
                exchange,
                BodySide::Response,
                Some(response.body()),
                response.headers(),
                response.media_type(),
            ),
        },
        Outcome::InFlight
        | Outcome::Tunnel(_)
        | Outcome::InspectionEstablished
        | Outcome::Failed { .. }
        | Outcome::Cancelled
        | Outcome::Incomplete => ResponseObservation::Missing,
    };
    let timing = exchange.timing();
    EndpointObservation {
        duration: timing.complete().or_else(|| timing.settled()),
        path_ids,
        query,
        headers: custom_header_names(request.headers()),
        auth: request.auth_schemes().to_vec(),
        request_body,
        response,
    }
}

fn describe_body(
    bodies: &dyn BodySource,
    exchange: &Exchange,
    side: BodySide,
    preview: Option<&BodyPreview>,
    headers: &HeaderPreview,
    media: Option<&MediaType>,
) -> BodyObservation {
    let analysis = analyze(
        media,
        headers.get("content-type").next(),
        || bodies.read(exchange, side, MAX_ANALYZED_BODY_BYTES),
        || unread_body(preview),
    );
    BodyObservation {
        content_type: media.map(|media| media.essence().to_owned()),
        analysis,
    }
}

/// Describes a body in the format [`content_detect`] decides, reading it
/// only when that format can carry structure or has to be sniffed.
fn analyze(
    media: Option<&MediaType>,
    raw_content_type: Option<&str>,
    read: impl FnOnce() -> ReadBodyOutcome,
    unread: impl FnOnce() -> BodyAnalysis,
) -> BodyAnalysis {
    let Some(detection) = content_detect::from_content_type(media) else {
        return BodyAnalysis::describe_sniffed(media, read());
    };
    let parse = BodyParse::new(detection, raw_content_type);
    if parse.needs_bytes() {
        BodyAnalysis::describe(&parse, read())
    } else {
        unread()
    }
}

/// Describes a body whose format has no field structure without reading it.
fn unread_body(preview: Option<&BodyPreview>) -> BodyAnalysis {
    let Some(preview) = preview else {
        return BodyAnalysis::Empty;
    };
    match preview.lifecycle() {
        BodyLifecycle::Complete if preview.observed_bytes() == 0 => BodyAnalysis::Empty,
        BodyLifecycle::Complete => BodyAnalysis::Unstructured,
        BodyLifecycle::Streaming | BodyLifecycle::Interrupted | BodyLifecycle::Cancelled => {
            BodyAnalysis::Excluded(ExclusionReason::Truncated)
        }
    }
}

/// Lowercase names of request headers that are neither standard nor credential carriers.
fn custom_header_names(headers: &HeaderPreview) -> Vec<String> {
    let mut names: Vec<String> = headers
        .entries()
        .iter()
        .map(|header| header.name().to_ascii_lowercase())
        .filter(|name| is_custom_header(name))
        .map(|name| bounded(&name))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn is_custom_header(name: &str) -> bool {
    !STANDARD_HEADERS.contains(&name)
        && !CREDENTIAL_HEADERS.contains(&name)
        && !name.starts_with("sec-")
}

fn bounded(name: &str) -> String {
    if name.len() <= MAX_HEADER_NAME_BYTES {
        return name.to_owned();
    }
    let cut = name.floor_char_boundary(MAX_HEADER_NAME_BYTES);
    name.get(..cut).unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests;
