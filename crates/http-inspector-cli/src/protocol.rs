//! Messages on the control socket. Each message is one line of JSON.
//!
//! The client sends one request, `{"schema":1,"command":…,"args":{…}}`. The
//! daemon answers with `{"ok":true,"data":{…}}` or
//! `{"ok":false,"error":{…}}`; streaming commands answer with one such line
//! per event. Requests are parsed into domain types here, at the boundary,
//! before the daemon acts on them.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::error::{CliError, ErrorCode};

mod fields;
mod names;
mod types;

pub(crate) use names::{side_name, view_name};
pub(crate) use types::{
    BodyRequest, BodyView, CAPABILITY_EXPORT_REDACT_QUERY, ExportRequest, FilterSpec, HlsRequest,
    Kind, MAX_REQUEST_BYTES, MAX_WAIT, Part, RecordRef, ReplayRequest, SCHEMA_VERSION,
    StartOptions, TreePath,
};

use fields::Args;
use names::{kind_name, parse_part, part_name, scope_name};

/// One validated daemon request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Request {
    Status,
    Start(StartOptions),
    Stop,
    SetHttpsInspection(bool),
    List {
        filter: FilterSpec,
        since: Option<RecordRef>,
        limit: Option<usize>,
        full: bool,
    },
    Show {
        id: RecordRef,
        part: Part,
    },
    Body(BodyRequest),
    Watch {
        filter: FilterSpec,
        since: Option<RecordRef>,
        full: bool,
    },
    Wait {
        filter: FilterSpec,
        since: Option<RecordRef>,
        timeout: Duration,
    },
    Clear,
    SaveLog(PathBuf),
    Replay(ReplayRequest),
    Curl {
        id: RecordRef,
        placeholders: bool,
    },
    Export(ExportRequest),
    Endpoints {
        filter: FilterSpec,
        openapi: bool,
    },
    Hls(HlsRequest),
}

impl Request {
    /// Command name on the wire.
    const fn command(&self) -> &'static str {
        match self {
            Self::Status => "proxy.status",
            Self::Start(_) => "proxy.start",
            Self::Stop => "proxy.stop",
            Self::SetHttpsInspection(_) => "proxy.set",
            Self::List { .. } => "records.list",
            Self::Show { .. } => "records.show",
            Self::Body(_) => "records.body",
            Self::Watch { .. } => "records.watch",
            Self::Wait { .. } => "records.wait",
            Self::Clear => "records.clear",
            Self::SaveLog(_) => "log.save",
            Self::Replay(_) => "records.replay",
            Self::Curl { .. } => "records.curl",
            Self::Export(_) => "records.export",
            Self::Endpoints { .. } => "records.endpoints",
            Self::Hls(_) => "records.hls",
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        let args = match self {
            Self::Status | Self::Stop | Self::Clear => json!({}),
            Self::Start(options) => json!({
                "port": options.port,
                "https_inspection": options.https_inspection,
            }),
            Self::SetHttpsInspection(enabled) => json!({ "https_inspection": enabled }),
            Self::List {
                filter,
                since,
                limit,
                full,
            } => json!({
                "filter": filter_json(filter),
                "since": since.map(RecordRef::value),
                "limit": limit,
                "full": full,
            }),
            Self::Show { id, part } => json!({ "id": id.value(), "part": part_name(*part) }),
            Self::Body(body) => body_json(body),
            Self::Watch {
                filter,
                since,
                full,
            } => json!({
                "filter": filter_json(filter),
                "since": since.map(RecordRef::value),
                "full": full,
            }),
            Self::Wait {
                filter,
                since,
                timeout,
            } => json!({
                "filter": filter_json(filter),
                "since": since.map(RecordRef::value),
                "timeout_ms": u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
            }),
            Self::SaveLog(path) => json!({ "path": path.to_string_lossy() }),
            Self::Replay(replay) => replay_json(replay),
            Self::Curl { id, placeholders } => {
                json!({ "id": id.value(), "placeholders": placeholders })
            }
            Self::Export(export) => json!({
                "filter": filter_json(&export.filter),
                "output": export.output.as_ref().map(|path| path.to_string_lossy()),
                "include_bodies": export.include_bodies,
                "include_redacted_headers": export.include_redacted_headers,
                "redact_query": export.redact_query,
            }),
            Self::Endpoints { filter, openapi } => {
                json!({ "filter": filter_json(filter), "openapi": openapi })
            }
            Self::Hls(hls) => json!({
                "id": hls.id.value(),
                "variant": hls.variant,
                "output": hls.output.as_ref().map(|path| path.to_string_lossy()),
            }),
        };
        json!({ "schema": SCHEMA_VERSION, "command": self.command(), "args": args })
    }

    /// Validates a request line from a client.
    pub(crate) fn from_json(value: &Value) -> Result<Self, CliError> {
        if value.get("schema").and_then(Value::as_u64) != Some(SCHEMA_VERSION) {
            return Err(invalid("unsupported request schema version"));
        }
        let command = value
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("the request has no command"))?;
        let empty = Map::new();
        let args = Args(
            value
                .get("args")
                .and_then(Value::as_object)
                .unwrap_or(&empty),
        );
        Ok(match command {
            "proxy.status" => Self::Status,
            "proxy.stop" => Self::Stop,
            "records.clear" => Self::Clear,
            "proxy.start" => Self::Start(StartOptions {
                port: args.optional_u16("port")?,
                https_inspection: args.flag("https_inspection")?,
            }),
            "proxy.set" => Self::SetHttpsInspection(args.flag("https_inspection")?),
            "records.list" => Self::List {
                filter: args.filter()?,
                since: args.optional_id("since")?,
                limit: args.optional_usize("limit")?,
                full: args.flag("full")?,
            },
            "records.show" => Self::Show {
                id: args.id("id")?,
                part: parse_part(args.optional_str("part")?.unwrap_or("all"))?,
            },
            "records.body" => Self::Body(args.body()?),
            "records.watch" => Self::Watch {
                filter: args.filter()?,
                since: args.optional_id("since")?,
                full: args.flag("full")?,
            },
            "records.wait" => Self::Wait {
                filter: args.filter()?,
                since: args.optional_id("since")?,
                timeout: args.timeout()?,
            },
            "log.save" => Self::SaveLog(args.absolute_path("path")?),
            "records.replay" => Self::Replay(args.replay()?),
            "records.curl" => Self::Curl {
                id: args.id("id")?,
                placeholders: args.flag("placeholders")?,
            },
            "records.export" => Self::Export(ExportRequest {
                filter: args.filter()?,
                output: args.optional_absolute_path("output")?,
                include_bodies: args.flag("include_bodies")?,
                include_redacted_headers: args.flag("include_redacted_headers")?,
                redact_query: args.strings("redact_query")?,
            }),
            "records.endpoints" => Self::Endpoints {
                filter: args.filter()?,
                openapi: args.flag("openapi")?,
            },
            "records.hls" => Self::Hls(HlsRequest {
                id: args.id("id")?,
                variant: args.optional_usize("variant")?,
                output: args.optional_absolute_path("output")?,
            }),
            other => return Err(invalid(&format!("unknown command {other:?}"))),
        })
    }
}

fn invalid(message: &str) -> CliError {
    CliError::new(ErrorCode::Usage, message)
}

fn filter_json(filter: &FilterSpec) -> Value {
    json!({
        "text": filter.text,
        "scope": scope_name(filter.scope),
        "case_sensitive": filter.options.case_sensitive,
        "regex": filter.options.regex,
        "kind": kind_name(filter.kind.0),
    })
}

fn replay_json(replay: &ReplayRequest) -> Value {
    json!({
        "id": replay.id.value(),
        "method": replay.method,
        "url": replay.url,
        "headers": replay
            .headers
            .iter()
            .map(|(name, value)| json!([name, value]))
            .collect::<Vec<_>>(),
        "remove_headers": replay.remove_headers,
        "body_file": replay.body_file.as_ref().map(|path| path.to_string_lossy()),
        "yes": replay.yes,
        "dry_run": replay.dry_run,
        "timeout_ms": u64::try_from(replay.timeout.as_millis()).unwrap_or(u64::MAX),
    })
}

fn body_json(body: &BodyRequest) -> Value {
    let (json_path, xpath) = match &body.path {
        Some(TreePath::Json(path)) => (Some(path.as_str()), None),
        Some(TreePath::Xml(path)) => (None, Some(path.as_str())),
        None => (None, None),
    };
    json!({
        "id": body.id.value(),
        "side": side_name(body.side),
        "view": body.view.map(view_name),
        "max_bytes": body.max_bytes,
        "json_path": json_path,
        "xpath": xpath,
    })
}

/// A successful reply line.
pub(crate) fn ok_line(data: &Value) -> Value {
    json!({ "ok": true, "data": data })
}

/// A failed reply line.
pub(crate) fn error_line(error: &CliError) -> Value {
    json!({ "ok": false, "error": error.to_json() })
}

/// Reads a reply line into its data or error.
pub(crate) fn read_reply(value: &Value) -> Result<Value, CliError> {
    match value.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(value.get("data").cloned().unwrap_or(Value::Null)),
        Some(false) => Err(CliError::from_json(
            value.get("error").unwrap_or(&Value::Null),
        )),
        None => Err(CliError::new(
            ErrorCode::DaemonUnavailable,
            "The daemon sent a malformed reply",
        )),
    }
}

#[cfg(test)]
mod tests;
