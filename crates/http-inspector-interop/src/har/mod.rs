//! HAR 1.2 export of captured exchanges.
//!
//! The export describes what the proxy observed and keeps in memory. It never
//! holds sensitive header values: the engine replaces them with `[REDACTED]`
//! when it captures them. By default the export also leaves out those header
//! fields and every body; [`HarOptions`] turns each back on and can redact
//! named query parameter values in `request.url` and `request.queryString`.
//!
//! Records that are not plain responses are mapped as follows:
//!
//! - In flight, failed, cancelled, or incomplete: `response.status` is `0`,
//!   with the reason in the entry `comment` and in `response._error`, where
//!   Chrome writes the error of a failed request.
//! - `CONNECT`: `request.url` is `https://` plus the requested authority and
//!   `response.status` is the `200` the proxy answered. The tunnel's byte
//!   counts are the request and response `bodySize`, and its open time is
//!   `timings.receive`.
//!
//! The proxy does not keep header sizes, so `headersSize` is `-1` and
//! `response._transferSize`, which Chrome reads, counts body bytes only.

mod content;
mod timings;

use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use http::Version;
use http_inspector_exchange::http_semantics::is_sensitive_header;
use http_inspector_exchange::http_semantics::urlencoded;
use http_inspector_exchange::{CaptureSource, Exchange, HeaderPreview, Outcome, TunnelState};
use http_inspector_file::{ExistingFile, publish};
use serde_json::{Map, Value, json};

use self::timings::{Phases, iso8601, millis};

/// What an export changes on top of the default, which leaves out bodies and
/// sensitive header fields and keeps query parameter values as captured.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HarOptions {
    /// Writes body previews, which may be truncated, as `postData` and
    /// `content.text`.
    pub include_bodies: bool,
    /// Writes sensitive header fields with their `[REDACTED]` marker.
    pub include_sensitive_headers: bool,
    /// Query parameter names whose values are replaced with `[REDACTED]` in
    /// `request.url` and `request.queryString`.
    ///
    /// Names are matched after percent-decoding (`+` as space) and ASCII
    /// case-folding; only pairs with an `=` value are replaced.
    pub redacted_query_keys: Vec<String>,
}

/// Builds the HAR document for `records` in the given order, as observed at `now`.
#[must_use]
pub fn document(records: &[Exchange], options: &HarOptions, now: SystemTime) -> Value {
    let mut redactor = QueryRedactor::from_options(options);
    let entries: Vec<Value> = records
        .iter()
        .map(|record| entry(record, options, &mut redactor, now))
        .collect();
    let redacted_queries = redactor.redacted_names();
    json!({
        "log": {
            "version": "1.2",
            "creator": {
                "name": http_inspector_exchange::APP_NAME,
                "version": env!("CARGO_PKG_VERSION"),
            },
            "pages": [],
            "entries": entries,
            "comment": log_comment(options, &redacted_queries),
        }
    })
}

/// Writes `document` to a new file at `path`, never replacing an existing one.
///
/// The file is written to a temporary file in the same directory first, so a
/// failed export leaves no partial file, and is readable only by its owner.
pub fn write(path: &Path, document: &Value) -> io::Result<PathBuf> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    if !directory.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            format!("{} is not an existing directory", directory.display()),
        ));
    }
    publish(path, ExistingFile::Preserve, |file| {
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, document)?;
        writer.flush()?;
        writer.get_ref().sync_all()
    })?;
    Ok(path.to_path_buf())
}

fn log_comment(options: &HarOptions, redacted_queries: &[&str]) -> String {
    let bodies = if options.include_bodies {
        "Bodies are in-memory previews and may be truncated; see each comment."
    } else {
        "Bodies were left out."
    };
    let headers = if options.include_sensitive_headers {
        "Sensitive headers are listed with the value [REDACTED]."
    } else {
        "Authorization, Proxy-Authorization, Cookie, and Set-Cookie headers were left out."
    };
    let mut comment = format!(
        "Exported by {}. {bodies} {headers} Cookie values are never exported.",
        http_inspector_exchange::APP_NAME
    );
    if !redacted_queries.is_empty() {
        comment.push_str(" Query values for: ");
        comment.push_str(&redacted_queries.join(", "));
        comment.push_str(" were replaced with [REDACTED].");
    }
    comment
}

fn entry(
    record: &Exchange,
    options: &HarOptions,
    redactor: &mut QueryRedactor<'_>,
    now: SystemTime,
) -> Value {
    let phases = Phases::of(record, now);
    let mut entry = Map::new();
    let _ = entry.insert(
        "startedDateTime".into(),
        json!(iso8601(record.started_at())),
    );
    let _ = entry.insert("time".into(), json!(millis(phases.total())));
    let _ = entry.insert("request".into(), request(record, options, redactor));
    let mut response = response(record.outcome(), options);
    if let (Some(error), Value::Object(fields)) = (error_text(record.outcome()), &mut response) {
        let _ = fields.insert("_error".into(), json!(error));
    }
    let _ = entry.insert("response".into(), response);
    let _ = entry.insert("cache".into(), json!({}));
    let _ = entry.insert("timings".into(), phases.to_json());
    if let Some(connection) = record.upstream_connection() {
        let _ = entry.insert(
            "connection".into(),
            json!(connection.id().value().to_string()),
        );
    }
    let notes = entry_notes(record);
    if !notes.is_empty() {
        let _ = entry.insert("comment".into(), json!(notes.join(" ")));
    }
    Value::Object(entry)
}

fn request(record: &Exchange, options: &HarOptions, redactor: &mut QueryRedactor<'_>) -> Value {
    let request = record.request();
    let url = redactor.redact_url(&request_url(record));
    let body = request.body();
    let body_size = match record.outcome() {
        Outcome::Tunnel(tunnel) => json!(tunnel.snapshot().client_to_upstream()),
        _ => content::body_size(body),
    };
    let mut value = Map::new();
    let _ = value.insert("method".into(), json!(request.method().as_str()));
    let _ = value.insert(
        "queryString".into(),
        query_string(&url, request.target_truncated()),
    );
    let _ = value.insert("url".into(), json!(url));
    let _ = value.insert("httpVersion".into(), json!(http_version(request.version())));
    let _ = value.insert("cookies".into(), json!([]));
    let _ = value.insert("headers".into(), headers(request.headers(), options));
    let _ = value.insert("headersSize".into(), json!(-1));
    let _ = value.insert("bodySize".into(), body_size);
    if let Some(post_data) = content::post_data(body, request.headers(), options.include_bodies) {
        let _ = value.insert("postData".into(), post_data);
    }
    Value::Object(value)
}

fn response(outcome: &Outcome, options: &HarOptions) -> Value {
    match outcome {
        Outcome::Response(response) => {
            let mut content = content::response_content(
                response.body(),
                response.headers(),
                options.include_bodies,
            );
            if let Some(upgrade) = response.upgrade()
                && let Value::Object(fields) = &mut content
            {
                content::append_comment(fields, &upgrade_note(&upgrade.snapshot()));
            }
            json!({
            "status": response.status().as_u16(),
            "statusText": response.reason(),
            "httpVersion": http_version(response.version()),
            "cookies": [],
            "headers": headers(response.headers(), options),
            "content": content,
            "redirectURL": response.headers().get("location").next().unwrap_or_default(),
            "headersSize": -1,
            "bodySize": response.body().observed_bytes(),
            "_transferSize": response.body().observed_bytes(),
            })
        }
        Outcome::Tunnel(tunnel) => {
            let received = tunnel.snapshot().upstream_to_client();
            connect_response(received, "Encrypted tunnel bytes were not inspected.")
        }
        Outcome::InspectionEstablished => connect_response(
            0,
            "Decrypted requests of this connection are separate entries.",
        ),
        Outcome::InFlight | Outcome::Failed { .. } | Outcome::Cancelled | Outcome::Incomplete => {
            json!({
                "status": 0,
                "statusText": "",
                "httpVersion": "",
                "cookies": [],
                "headers": [],
                "content": { "size": 0, "mimeType": "x-unknown" },
                "redirectURL": "",
                "headersSize": -1,
                "bodySize": -1,
            })
        }
    }
}

fn http_version(version: Version) -> String {
    format!("{version:?}")
}

/// The `200` the proxy answers to a `CONNECT` it accepted.
fn connect_response(received: u64, comment: &str) -> Value {
    json!({
        "status": 200,
        "statusText": "OK",
        "httpVersion": "HTTP/1.1",
        "cookies": [],
        "headers": [],
        "content": { "size": received, "mimeType": "x-unknown", "comment": comment },
        "redirectURL": "",
        "headersSize": -1,
        "bodySize": received,
        "_transferSize": received,
    })
}

/// Returns an absolute URL. A `CONNECT` target is an authority, so it gets
/// the `https://` scheme browsers use for the tunnels they open.
fn request_url(record: &Exchange) -> String {
    let target = record.request().target();
    if record.source() == CaptureSource::Connect && !target.contains("://") {
        format!("https://{target}")
    } else {
        target.to_owned()
    }
}

/// Splits the query of `url` into raw, still percent-encoded pairs.
fn query_string(url: &str, truncated: bool) -> Value {
    let query = urlencoded::split_target(url).query.unwrap_or_default();
    let mut pairs: Vec<Value> = urlencoded::raw_pairs(query)
        .map(|pair| json!({ "name": pair.name, "value": pair.value.unwrap_or_default() }))
        .collect();
    if truncated && let Some(Value::Object(last)) = pairs.last_mut() {
        let _ = last.insert("comment".into(), json!("Value truncated."));
    }
    Value::Array(pairs)
}

fn headers(headers: &HeaderPreview, options: &HarOptions) -> Value {
    headers
        .entries()
        .iter()
        .filter(|header| options.include_sensitive_headers || !is_sensitive_header(header.name()))
        .map(|header| json!({ "name": header.name(), "value": header.value() }))
        .collect()
}

/// Replaces configured query parameter values in URLs while tracking which
/// user-supplied names were actually redacted across entries.
struct QueryRedactor<'a> {
    names: Vec<&'a str>,
    matched: Vec<bool>,
}

impl<'a> QueryRedactor<'a> {
    fn from_options(options: &'a HarOptions) -> Self {
        let mut names: Vec<&'a str> = Vec::new();
        for raw in &options.redacted_query_keys {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || names
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(trimmed))
            {
                continue;
            }
            names.push(trimmed);
        }
        let matched = vec![false; names.len()];
        Self { names, matched }
    }

    fn redact_url(&mut self, url: &str) -> String {
        if self.names.is_empty() {
            return url.to_owned();
        }
        let parts = urlencoded::split_target(url);
        let Some(query) = parts.query else {
            return url.to_owned();
        };
        let mut out = String::with_capacity(url.len());
        out.push_str(parts.base);
        out.push('?');
        let mut changed = false;
        for (position, raw) in query.split('&').enumerate() {
            if position > 0 {
                out.push('&');
            }
            let pair = urlencoded::RawPair::parse(raw);
            if let Some(index) = pair.value.and_then(|_| self.match_index(pair.name)) {
                if let Some(slot) = self.matched.get_mut(index) {
                    *slot = true;
                }
                out.push_str(pair.name);
                out.push_str("=[REDACTED]");
                changed = true;
            } else {
                out.push_str(raw);
            }
        }
        if !changed {
            return url.to_owned();
        }
        out.push_str(parts.fragment);
        out
    }

    fn match_index(&self, encoded_name: &str) -> Option<usize> {
        let decoded = urlencoded::decode(encoded_name, urlencoded::Plus::Space);
        self.names
            .iter()
            .position(|key| decoded.eq_ignore_ascii_case(key.as_bytes()))
    }

    fn redacted_names(&self) -> Vec<&'a str> {
        self.names
            .iter()
            .zip(&self.matched)
            .filter_map(|(&name, &hit)| hit.then_some(name))
            .collect()
    }
}

fn entry_notes(record: &Exchange) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(note) = outcome_note(record) {
        notes.push(note);
    }
    if let Some(original) = record.replay_of() {
        notes.push(format!("Manual replay of record #{}.", original.value()));
    }
    if record.request().target_truncated() {
        notes.push(
            "URL truncated: only the first 4096 bytes were kept; request.url and queryString are incomplete."
                .into(),
        );
    }
    if record.request().headers().omitted() {
        notes.push("Some request headers were not kept because of the preview limit.".into());
    }
    if let Outcome::Response(response) = record.outcome()
        && response.headers().omitted()
    {
        notes.push("Some response headers were not kept because of the preview limit.".into());
    }
    notes
}

fn outcome_note(record: &Exchange) -> Option<String> {
    Some(match record.outcome() {
        Outcome::Response(response) => {
            let upgrade = response.upgrade()?;
            upgrade_note(&upgrade.snapshot())
        }
        Outcome::InFlight => "Still waiting for a response when exported.".to_owned(),
        Outcome::Tunnel(tunnel) => {
            let snapshot = tunnel.snapshot();
            format!(
                "CONNECT tunnel to {}; encrypted contents were not inspected. {} bytes client to server, {} bytes server to client. Tunnel: {}.",
                record.request().target(),
                snapshot.client_to_upstream(),
                snapshot.upstream_to_client(),
                snapshot.state(),
            )
        }
        Outcome::InspectionEstablished => format!(
            "CONNECT to {} for HTTPS inspection.",
            record.request().target()
        ),
        Outcome::Failed { stage, message } => {
            format!("Failed at {stage}: {message}. No upstream response was received.")
        }
        Outcome::Cancelled => "The client closed the connection before a response arrived.".into(),
        Outcome::Incomplete => "The proxy stopped before a response arrived.".into(),
    })
}

fn upgrade_note(snapshot: &http_inspector_exchange::TunnelSnapshot) -> String {
    format!(
        "WebSocket connection: {} bytes client to server, {} bytes server to client, duration {} ms, state {}.",
        snapshot.client_to_upstream(),
        snapshot.upstream_to_client(),
        millis(snapshot.duration()),
        snapshot.state(),
    )
}

/// Returns the failure for `response._error`, where Chrome writes the
/// error of a failed request.
fn error_text(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Failed { stage, message } => Some(format!("{stage}: {message}")),
        Outcome::Cancelled => Some("Cancelled by the client".into()),
        Outcome::Incomplete => Some("Incomplete because the proxy stopped".into()),
        Outcome::Tunnel(tunnel) => match tunnel.snapshot().state() {
            state @ (TunnelState::Failed { .. } | TunnelState::Incomplete) => {
                Some(state.to_string())
            }
            TunnelState::Open | TunnelState::Closed => None,
        },
        Outcome::Response(response) => {
            response
                .upgrade()
                .and_then(|upgrade| match upgrade.snapshot().state() {
                    state @ (TunnelState::Failed { .. } | TunnelState::Incomplete) => {
                        Some(state.to_string())
                    }
                    TunnelState::Open | TunnelState::Closed => None,
                })
        }
        Outcome::InFlight | Outcome::InspectionEstablished => None,
    }
}

#[cfg(test)]
mod tests;
