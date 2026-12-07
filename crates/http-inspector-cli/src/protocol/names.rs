//! Wire names of the enums in requests and their parsers.

use http_inspector_analysis::filter::RecordFilter;
use http_inspector_analysis::search::SearchScope;
use http_inspector_exchange::BodySide;

use super::{BodyView, Part, invalid};
use crate::error::CliError;

/// Command names shared by request encoding and decoding.
pub(super) mod command {
    pub(crate) const STATUS: &str = "proxy.status";
    pub(crate) const START: &str = "proxy.start";
    pub(crate) const STOP: &str = "proxy.stop";
    pub(crate) const SET: &str = "proxy.set";
    pub(crate) const LIST: &str = "records.list";
    pub(crate) const SHOW: &str = "records.show";
    pub(crate) const BODY: &str = "records.body";
    pub(crate) const WATCH: &str = "records.watch";
    pub(crate) const WAIT: &str = "records.wait";
    pub(crate) const CLEAR: &str = "records.clear";
    pub(crate) const SAVE_LOG: &str = "log.save";
    pub(crate) const REPLAY: &str = "records.replay";
    pub(crate) const CURL: &str = "records.curl";
    pub(crate) const EXPORT: &str = "records.export";
    pub(crate) const ENDPOINTS: &str = "records.endpoints";
    pub(crate) const HLS: &str = "records.hls";
}

/// Request object keys shared by request encoding and decoding.
pub(super) mod field {
    pub(crate) const SCHEMA: &str = "schema";
    pub(crate) const COMMAND: &str = "command";
    pub(crate) const ARGS: &str = "args";
    pub(crate) const PORT: &str = "port";
    pub(crate) const HTTPS_INSPECTION: &str = "https_inspection";
    pub(crate) const FILTER: &str = "filter";
    pub(crate) const SINCE: &str = "since";
    pub(crate) const LIMIT: &str = "limit";
    pub(crate) const FULL: &str = "full";
    pub(crate) const ID: &str = "id";
    pub(crate) const PART: &str = "part";
    pub(crate) const TIMEOUT_MS: &str = "timeout_ms";
    pub(crate) const PATH: &str = "path";
    pub(crate) const PLACEHOLDERS: &str = "placeholders";
    pub(crate) const OUTPUT: &str = "output";
    pub(crate) const INCLUDE_BODIES: &str = "include_bodies";
    pub(crate) const INCLUDE_REDACTED_HEADERS: &str = "include_redacted_headers";
    pub(crate) const REDACT_QUERY: &str = "redact_query";
    pub(crate) const OPENAPI: &str = "openapi";
    pub(crate) const VARIANT: &str = "variant";
    pub(crate) const TEXT: &str = "text";
    pub(crate) const SCOPE: &str = "scope";
    pub(crate) const CASE_SENSITIVE: &str = "case_sensitive";
    pub(crate) const REGEX: &str = "regex";
    pub(crate) const KIND: &str = "kind";
    pub(crate) const METHOD: &str = "method";
    pub(crate) const URL: &str = "url";
    pub(crate) const HEADERS: &str = "headers";
    pub(crate) const REMOVE_HEADERS: &str = "remove_headers";
    pub(crate) const BODY_FILE: &str = "body_file";
    pub(crate) const YES: &str = "yes";
    pub(crate) const DRY_RUN: &str = "dry_run";
    pub(crate) const SIDE: &str = "side";
    pub(crate) const VIEW: &str = "view";
    pub(crate) const MAX_BYTES: &str = "max_bytes";
    pub(crate) const JSON_PATH: &str = "json_path";
    pub(crate) const XPATH: &str = "xpath";
}

/// Defines the wire names of an enum and their parser.
macro_rules! names {
    ($name_fn:ident, $parse_fn:ident, $ty:ty, $what:literal, [$(($variant:path, $text:literal)),+ $(,)?]) => {
        pub(crate) const fn $name_fn(value: $ty) -> &'static str {
            match value {
                $($variant => $text,)+
            }
        }

        pub(crate) fn $parse_fn(text: &str) -> Result<$ty, CliError> {
            match text {
                $($text => Ok($variant),)+
                other => Err(invalid(&format!(concat!("unknown ", $what, " {:?}"), other))),
            }
        }
    };
}

names!(
    scope_name,
    parse_scope,
    SearchScope,
    "scope",
    [
        (SearchScope::All, "all"),
        (SearchScope::Url, "url"),
        (SearchScope::Headers, "headers"),
        (SearchScope::RequestBody, "request-body"),
        (SearchScope::ResponseBody, "response-body"),
    ]
);

names!(
    kind_name,
    parse_kind,
    RecordFilter,
    "kind",
    [
        (RecordFilter::All, "all"),
        (RecordFilter::Responses, "responses"),
        (RecordFilter::Failures, "failures"),
        (RecordFilter::Tunnels, "tunnels"),
    ]
);

names!(
    side_name,
    parse_side,
    BodySide,
    "side",
    [
        (BodySide::Request, "request"),
        (BodySide::Response, "response"),
    ]
);

names!(
    view_name,
    parse_view,
    BodyView,
    "view",
    [
        (BodyView::Pretty, "pretty"),
        (BodyView::Raw, "raw"),
        (BodyView::Tree, "tree"),
        (BodyView::Hex, "hex"),
    ]
);

names!(
    part_name,
    parse_part,
    Part,
    "part",
    [
        (Part::All, "all"),
        (Part::Request, "request"),
        (Part::Response, "response"),
    ]
);
