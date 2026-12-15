//! Limits and validated domain types carried by control-socket requests.

use std::path::PathBuf;
use std::time::Duration;

use http_inspector_analysis::filter::RecordFilter;
use http_inspector_analysis::search::{MatchOptions, SearchScope};
use http_inspector_exchange::{BodySide, RecordId};

/// Version of the request, response, and output documents.
pub(crate) const SCHEMA_VERSION: u64 = 1;
/// Capability advertised in `proxy.status` when `records.export` honours `redact_query`.
pub(crate) const CAPABILITY_EXPORT_REDACT_QUERY: &str = "export_redact_query";
/// Longest request line the daemon reads.
pub(crate) const MAX_REQUEST_BYTES: u64 = 1024 * 1024;
/// Longest `records wait` timeout.
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(3600);

/// A record ID typed by the user. Record identities are allocated only by
/// the capture; a reference just names one to look up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RecordRef(u64);

impl RecordRef {
    pub(crate) const fn new(value: u64) -> Self {
        Self(value)
    }

    pub(crate) const fn value(self) -> u64 {
        self.0
    }

    /// Whether `id` is the record this reference names.
    pub(crate) const fn names(self, id: RecordId) -> bool {
        id.value() == self.0
    }

    /// Whether `id` comes after this reference.
    pub(crate) const fn precedes(self, id: RecordId) -> bool {
        id.value() > self.0
    }
}

/// Options for starting the proxy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StartOptions {
    /// Listener port; `None` uses the saved or default port.
    pub(crate) port: Option<u16>,
    pub(crate) https_inspection: bool,
}

/// Filter text, where it is searched, and which outcomes are shown.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct FilterSpec {
    pub(crate) text: String,
    pub(crate) scope: SearchScope,
    pub(crate) options: MatchOptions,
    pub(crate) kind: Kind,
}

/// Outcome kind filter, as [`RecordFilter`] with a default.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Kind(pub(crate) RecordFilter);

impl Default for Kind {
    fn default() -> Self {
        Self(RecordFilter::All)
    }
}

/// Which part of a record `records show` prints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Part {
    All,
    Request,
    Response,
}

/// How `records body` shows a body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BodyView {
    Pretty,
    Raw,
    Tree,
    Hex,
}

/// A tree row to select instead of printing the whole body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TreePath {
    Json(String),
    Xml(String),
}

impl TreePath {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Json(path) | Self::Xml(path) => path,
        }
    }
}

/// `records replay`: changes to the captured request and how to send it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReplayRequest {
    pub(crate) id: RecordRef,
    pub(crate) method: Option<String>,
    pub(crate) url: Option<String>,
    /// Headers that replace every captured header of the same name.
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) remove_headers: Vec<String>,
    /// Absolute path of a complete replacement body.
    pub(crate) body_file: Option<PathBuf>,
    /// Confirms a request that may change server state.
    pub(crate) yes: bool,
    /// Prints the request without sending it.
    pub(crate) dry_run: bool,
    /// How long to wait for the replayed exchange to finish.
    pub(crate) timeout: Duration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BodyRequest {
    pub(crate) id: RecordRef,
    pub(crate) side: BodySide,
    /// `None` picks Pretty.
    pub(crate) view: Option<BodyView>,
    pub(crate) max_bytes: Option<usize>,
    pub(crate) path: Option<TreePath>,
}

/// `records export`: which records go into the HAR and where it goes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ExportRequest {
    pub(crate) filter: FilterSpec,
    /// Absolute destination; `None` returns the document.
    pub(crate) output: Option<PathBuf>,
    pub(crate) include_bodies: bool,
    pub(crate) include_redacted_headers: bool,
    pub(crate) redact_query: Vec<String>,
}

/// `records hls`: inspect a playlist, or download one variant to `output`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HlsRequest {
    pub(crate) id: RecordRef,
    pub(crate) variant: Option<usize>,
    /// Absolute destination of the merged `.ts` or `.mp4` file; `None` only inspects.
    pub(crate) output: Option<PathBuf>,
}
