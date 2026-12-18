//! `records` subcommands that act on captured records, and their
//! conversion into protocol requests.

use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Subcommand, ValueEnum};

use super::filter::{BodyArgs, FilterArgs, ListArgs, PartArg, ShowArgs, WaitArgs, WatchArgs};
use super::{parse_duration, parse_header};
use crate::error::CliError;
use crate::protocol::{
    BodyRequest, ExportRequest, FilterSpec, HlsRequest, Part, RecordRef, ReplayRequest, Request,
    StreamRequest,
};

#[derive(Debug, Subcommand)]
pub(crate) enum RecordsCommand {
    /// List retained records, oldest first.
    #[command(after_help = "Example:\n  http-proxy records list --filter 'status:4xx' --limit 20")]
    List(ListArgs),
    /// Show headers, query parameters, timing, and the outcome of a record.
    Show(ShowArgs),
    /// Print a body as Pretty, Raw, Tree, Hex, or image information.
    #[command(
        after_help = "Examples:\n  http-proxy records body 42 --view pretty --max-bytes 4096\n  http-proxy records body 42 --json-path '$.data.items[3].id'\n  http-proxy records body 42 --xpath '/rss/channel/item[2]/title'"
    )]
    Body(BodyArgs),
    /// Stream new and changed records as NDJSON until interrupted.
    Watch(WatchArgs),
    /// Wait until a completed record matches, print it, and exit.
    #[command(
        after_help = "Example:\n  http-proxy records wait --filter 'method:POST url:/login' --timeout 10s"
    )]
    Wait(WaitArgs),
    /// Remove every retained record, as the app's Clear does.
    Clear,
    /// Send a captured request again, optionally changed, and print the new record.
    #[command(
        after_help = "Examples:\n  http-proxy records replay 42 --header 'X-Debug: 1'\n  http-proxy records replay 42 --method POST --body-file body.json --yes\n  http-proxy records replay 42 --dry-run --json"
    )]
    Replay(ReplayArgs),
    /// Print a captured request as a `curl` command.
    Curl(CurlArgs),
    /// Write matching records as a HAR 1.2 file, or print it.
    #[command(
        after_help = "Examples:\n  http-proxy records export --output session.har\n  http-proxy records export --filter 'host:api.example.test' --include-bodies > api.har"
    )]
    Export(ExportArgs),
    /// Show the request and response structure of each endpoint, or an `OpenAPI` document.
    #[command(
        after_help = "Examples:\n  http-proxy records endpoints --filter 'host:api.example.test' --json\n  http-proxy records endpoints --filter 'host:api.example.test' --format openapi > api.json"
    )]
    Endpoints(EndpointsArgs),
    /// Inspect a captured HLS playlist, or download a variant as MP4 (TS conversion requires `FFmpeg`).
    #[command(
        after_help = "Examples:\n  http-proxy records hls 12\n  http-proxy records hls 12 --variant 1 --output video.mp4"
    )]
    Hls(HlsArgs),
}

#[derive(Debug, Args)]
pub(crate) struct ExportArgs {
    #[command(flatten)]
    pub(crate) filter: FilterArgs,
    /// File format. HAR 1.2 is the only one.
    #[arg(long, value_enum, default_value = "har")]
    pub(crate) format: ExportFormat,
    /// Write to this new file; an existing file is never overwritten. Without it, print the HAR.
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
    /// Include body previews, which may be truncated, as in the app's export.
    #[arg(long)]
    pub(crate) include_bodies: bool,
    /// Include credential headers with their `[REDACTED]` marker instead of leaving them out.
    #[arg(long)]
    pub(crate) include_redacted_headers: bool,
    /// Replace the value of this query parameter with `[REDACTED]` in `url` and `queryString`. Repeatable.
    #[arg(long = "redact-query", value_name = "KEY")]
    pub(crate) redact_query: Vec<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ExportFormat {
    Har,
}

#[derive(Debug, Args)]
pub(crate) struct EndpointsArgs {
    #[command(flatten)]
    pub(crate) filter: FilterArgs,
    /// `summary` lists observed structure; `openapi` prints an `OpenAPI` 3.1 document for one host.
    #[arg(long, value_enum, default_value = "summary")]
    pub(crate) format: EndpointsFormat,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum EndpointsFormat {
    Summary,
    Openapi,
}

#[derive(Debug, Args)]
pub(crate) struct HlsArgs {
    /// ID of a captured `.m3u8` playlist record.
    pub(crate) id: u64,
    /// Variant index from the inspection; defaults to the app's choice.
    #[arg(long)]
    pub(crate) variant: Option<usize>,
    /// Save to a new MP4 file. For MPEG-TS input, use a `.ts` path to skip conversion.
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct ReplayArgs {
    /// Record ID from `records list`.
    pub(crate) id: u64,
    /// Replace the method.
    #[arg(long)]
    pub(crate) method: Option<String>,
    /// Replace the absolute http:// or https:// URL.
    #[arg(long)]
    pub(crate) url: Option<String>,
    /// Set a header, replacing captured headers of the same name: `'Name: value'`.
    #[arg(long = "header", value_parser = parse_header)]
    pub(crate) headers: Vec<(String, String)>,
    /// Remove every captured header with this name.
    #[arg(long = "remove-header")]
    pub(crate) remove_headers: Vec<String>,
    /// Send this file as the complete body (at most 16 MiB).
    #[arg(long)]
    pub(crate) body_file: Option<PathBuf>,
    /// Confirm a request that may change server state (methods other than GET, HEAD, OPTIONS).
    #[arg(long)]
    pub(crate) yes: bool,
    /// Print the request that would be sent, without sending it.
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// How long to wait for the replayed exchange to finish.
    #[arg(long, default_value = "60s", value_parser = parse_duration)]
    pub(crate) timeout: Duration,
}

#[derive(Debug, Args)]
pub(crate) struct CurlArgs {
    /// Record ID from `records list`.
    pub(crate) id: u64,
    /// Keep redacted headers as `<REDACTED>` placeholders instead of omitting them.
    #[arg(long)]
    pub(crate) placeholders: bool,
}

impl RecordsCommand {
    /// Resolve paths on the client because the daemon runs in `/`.
    pub(crate) fn request(&self) -> Result<Request, CliError> {
        Ok(match self {
            Self::List(args) => Request::List {
                filter: FilterSpec::from(&args.filter),
                since: args.since.map(RecordRef::new),
                limit: args.limit,
                full: args.full,
            },
            Self::Show(args) => Request::Show {
                id: RecordRef::new(args.id),
                part: match args.part {
                    PartArg::All => Part::All,
                    PartArg::Request => Part::Request,
                    PartArg::Response => Part::Response,
                },
            },
            Self::Body(args) => Request::Body(BodyRequest::from(args)),
            Self::Watch(args) => Request::Stream(StreamRequest::Watch {
                filter: FilterSpec::from(&args.filter),
                since: args.since.map(RecordRef::new),
                full: args.full,
            }),
            Self::Wait(args) => Request::Wait {
                filter: FilterSpec::from(&args.filter),
                since: args.since.map(RecordRef::new),
                timeout: args.timeout,
            },
            Self::Clear => Request::Clear,
            Self::Replay(args) => Request::Replay(ReplayRequest {
                id: RecordRef::new(args.id),
                method: args.method.clone(),
                url: args.url.clone(),
                headers: args.headers.clone(),
                remove_headers: args.remove_headers.clone(),
                body_file: args.body_file.as_deref().map(crate::absolute).transpose()?,
                yes: args.yes,
                dry_run: args.dry_run,
                timeout: args.timeout,
            }),
            Self::Curl(args) => Request::Curl {
                id: RecordRef::new(args.id),
                placeholders: args.placeholders,
            },
            Self::Export(args) => Request::Export(ExportRequest {
                filter: FilterSpec::from(&args.filter),
                output: args.output.as_deref().map(crate::absolute).transpose()?,
                include_bodies: args.include_bodies,
                include_redacted_headers: args.include_redacted_headers,
                redact_query: args.redact_query.clone(),
            }),
            Self::Endpoints(args) => Request::Endpoints {
                filter: FilterSpec::from(&args.filter),
                openapi: matches!(args.format, EndpointsFormat::Openapi),
            },
            Self::Hls(args) => Request::hls(
                HlsRequest {
                    id: RecordRef::new(args.id),
                    variant: args.variant,
                },
                args.output.as_deref().map(crate::absolute).transpose()?,
            ),
        })
    }
}
