//! Messages on the control socket. Each message is one line of JSON.
//!
//! The client sends one request, `{"schema":1,"command":…,"args":{…}}`. The
//! daemon answers with `{"ok":true,"data":{…}}` or
//! `{"ok":false,"error":{…}}`; streaming commands answer with one such line
//! per event. Requests are parsed into domain types here, at the boundary,
//! before the daemon acts on them.

use std::path::{Path, PathBuf};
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
use names::{command, field, kind_name, parse_part, part_name, scope_name};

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
    Stream(StreamRequest),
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

/// The client and daemon agree on which requests have multiple reply lines.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StreamRequest {
    Watch {
        filter: FilterSpec,
        since: Option<RecordRef>,
        full: bool,
    },
    Download {
        hls: HlsRequest,
        output: PathBuf,
    },
}

impl Request {
    pub(crate) fn hls(hls: HlsRequest, output: Option<PathBuf>) -> Self {
        match output {
            Some(output) => Self::Stream(StreamRequest::Download { hls, output }),
            None => Self::Hls(hls),
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        match self {
            Self::Status => message(command::STATUS, json!({})),
            Self::Stop => message(command::STOP, json!({})),
            Self::Clear => message(command::CLEAR, json!({})),
            Self::Start(options) => message(
                command::START,
                json!({
                    (field::PORT): options.port,
                    (field::HTTPS_INSPECTION): options.https_inspection,
                }),
            ),
            Self::SetHttpsInspection(enabled) => {
                message(command::SET, json!({ (field::HTTPS_INSPECTION): enabled }))
            }
            Self::List {
                filter,
                since,
                limit,
                full,
            } => message(
                command::LIST,
                json!({
                    (field::FILTER): filter_json(filter),
                    (field::SINCE): since.map(RecordRef::value),
                    (field::LIMIT): limit,
                    (field::FULL): full,
                }),
            ),
            Self::Show { id, part } => message(
                command::SHOW,
                json!({ (field::ID): id.value(), (field::PART): part_name(*part) }),
            ),
            Self::Body(body) => message(command::BODY, body_json(body)),
            Self::Stream(StreamRequest::Watch {
                filter,
                since,
                full,
            }) => message(
                command::WATCH,
                json!({
                    (field::FILTER): filter_json(filter),
                    (field::SINCE): since.map(RecordRef::value),
                    (field::FULL): full,
                }),
            ),
            Self::Wait {
                filter,
                since,
                timeout,
            } => message(
                command::WAIT,
                json!({
                    (field::FILTER): filter_json(filter),
                    (field::SINCE): since.map(RecordRef::value),
                    (field::TIMEOUT_MS): u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                }),
            ),
            Self::SaveLog(path) => message(
                command::SAVE_LOG,
                json!({ (field::PATH): path.to_string_lossy() }),
            ),
            Self::Replay(replay) => message(command::REPLAY, replay_json(replay)),
            Self::Curl { id, placeholders } => message(
                command::CURL,
                json!({ (field::ID): id.value(), (field::PLACEHOLDERS): placeholders }),
            ),
            Self::Export(export) => message(command::EXPORT, export_json(export)),
            Self::Endpoints { filter, openapi } => message(
                command::ENDPOINTS,
                json!({ (field::FILTER): filter_json(filter), (field::OPENAPI): openapi }),
            ),
            Self::Hls(hls) => hls_message(hls, None),
            Self::Stream(StreamRequest::Download { hls, output }) => hls_message(hls, Some(output)),
        }
    }

    /// Validates a request line from a client.
    pub(crate) fn from_json(value: &Value) -> Result<Self, CliError> {
        if value.get(field::SCHEMA).and_then(Value::as_u64) != Some(SCHEMA_VERSION) {
            return Err(invalid("unsupported request schema version"));
        }
        let command = value
            .get(field::COMMAND)
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("the request has no command"))?;
        let empty = Map::new();
        let args = Args(
            value
                .get(field::ARGS)
                .and_then(Value::as_object)
                .unwrap_or(&empty),
        );
        Ok(match command {
            command::STATUS => Self::Status,
            command::STOP => Self::Stop,
            command::CLEAR => Self::Clear,
            command::START => Self::Start(StartOptions {
                port: args.optional_u16(field::PORT)?,
                https_inspection: args.flag(field::HTTPS_INSPECTION)?,
            }),
            command::SET => Self::SetHttpsInspection(args.flag(field::HTTPS_INSPECTION)?),
            command::LIST => Self::List {
                filter: args.filter()?,
                since: args.optional_id(field::SINCE)?,
                limit: args.optional_usize(field::LIMIT)?,
                full: args.flag(field::FULL)?,
            },
            command::SHOW => Self::Show {
                id: args.id(field::ID)?,
                part: parse_part(args.optional_str(field::PART)?.unwrap_or("all"))?,
            },
            command::BODY => Self::Body(args.body()?),
            command::WATCH => Self::Stream(StreamRequest::Watch {
                filter: args.filter()?,
                since: args.optional_id(field::SINCE)?,
                full: args.flag(field::FULL)?,
            }),
            command::WAIT => Self::Wait {
                filter: args.filter()?,
                since: args.optional_id(field::SINCE)?,
                timeout: args.timeout()?,
            },
            command::SAVE_LOG => Self::SaveLog(args.absolute_path(field::PATH)?),
            command::REPLAY => Self::Replay(args.replay()?),
            command::CURL => Self::Curl {
                id: args.id(field::ID)?,
                placeholders: args.flag(field::PLACEHOLDERS)?,
            },
            command::EXPORT => Self::Export(ExportRequest {
                filter: args.filter()?,
                output: args.optional_absolute_path(field::OUTPUT)?,
                include_bodies: args.flag(field::INCLUDE_BODIES)?,
                include_redacted_headers: args.flag(field::INCLUDE_REDACTED_HEADERS)?,
                redact_query: args.strings(field::REDACT_QUERY)?,
            }),
            command::ENDPOINTS => Self::Endpoints {
                filter: args.filter()?,
                openapi: args.flag(field::OPENAPI)?,
            },
            command::HLS => Self::hls(
                HlsRequest {
                    id: args.id(field::ID)?,
                    variant: args.optional_usize(field::VARIANT)?,
                },
                args.optional_absolute_path(field::OUTPUT)?,
            ),
            other => return Err(invalid(&format!("unknown command {other:?}"))),
        })
    }
}

fn message(command: &str, args: Value) -> Value {
    Value::Object(Map::from_iter([
        (field::SCHEMA.to_owned(), Value::from(SCHEMA_VERSION)),
        (field::COMMAND.to_owned(), Value::from(command)),
        (field::ARGS.to_owned(), args),
    ]))
}

fn hls_message(hls: &HlsRequest, output: Option<&Path>) -> Value {
    message(
        command::HLS,
        json!({
            (field::ID): hls.id.value(),
            (field::VARIANT): hls.variant,
            (field::OUTPUT): output.map(Path::to_string_lossy),
        }),
    )
}

fn invalid(message: &str) -> CliError {
    CliError::new(ErrorCode::Usage, message)
}

fn filter_json(filter: &FilterSpec) -> Value {
    json!({
        (field::TEXT): filter.text,
        (field::SCOPE): scope_name(filter.scope),
        (field::CASE_SENSITIVE): filter.options.case_sensitive,
        (field::REGEX): filter.options.regex,
        (field::KIND): kind_name(filter.kind.0),
    })
}

fn export_json(export: &ExportRequest) -> Value {
    json!({
        (field::FILTER): filter_json(&export.filter),
        (field::OUTPUT): export.output.as_ref().map(|path| path.to_string_lossy()),
        (field::INCLUDE_BODIES): export.include_bodies,
        (field::INCLUDE_REDACTED_HEADERS): export.include_redacted_headers,
        (field::REDACT_QUERY): export.redact_query,
    })
}

fn replay_json(replay: &ReplayRequest) -> Value {
    json!({
        (field::ID): replay.id.value(),
        (field::METHOD): replay.method,
        (field::URL): replay.url,
        (field::HEADERS): replay
            .headers
            .iter()
            .map(|(name, value)| json!([name, value]))
            .collect::<Vec<_>>(),
        (field::REMOVE_HEADERS): replay.remove_headers,
        (field::BODY_FILE): replay.body_file.as_ref().map(|path| path.to_string_lossy()),
        (field::YES): replay.yes,
        (field::DRY_RUN): replay.dry_run,
        (field::TIMEOUT_MS): u64::try_from(replay.timeout.as_millis()).unwrap_or(u64::MAX),
    })
}

fn body_json(body: &BodyRequest) -> Value {
    let (json_path, xpath) = match &body.path {
        Some(TreePath::Json(path)) => (Some(path.as_str()), None),
        Some(TreePath::Xml(path)) => (None, Some(path.as_str())),
        None => (None, None),
    };
    json!({
        (field::ID): body.id.value(),
        (field::SIDE): side_name(body.side),
        (field::VIEW): body.view.map(view_name),
        (field::MAX_BYTES): body.max_bytes,
        (field::JSON_PATH): json_path,
        (field::XPATH): xpath,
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
