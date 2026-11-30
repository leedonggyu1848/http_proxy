//! Record filter, listing, and body arguments shared by `records`
//! subcommands, and their conversion into protocol types.

use std::time::Duration;

use clap::{Args, ValueEnum};
use http_inspector_analysis::filter::RecordFilter;
use http_inspector_analysis::search::{MatchOptions, SearchScope};
use http_inspector_exchange::BodySide;

use super::parse_duration;
use crate::protocol::{BodyRequest, BodyView, FilterSpec, Kind, RecordRef, TreePath};

#[derive(Debug, Args)]
pub(crate) struct FilterArgs {
    /// Filter text in the app's syntax, such as `method:GET status:4xx users`.
    #[arg(long, default_value = "")]
    pub(crate) filter: String,
    /// Where free text is searched.
    #[arg(long, value_enum, default_value = "all")]
    pub(crate) scope: ScopeArg,
    /// Match letter case exactly.
    #[arg(long)]
    pub(crate) case_sensitive: bool,
    /// Read the whole filter as one regular expression.
    #[arg(long)]
    pub(crate) regex: bool,
    /// Outcome kind, as the app's All, Responses, Failures, and Tunnels tabs.
    #[arg(long, value_enum, default_value = "all")]
    pub(crate) kind: KindArg,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ScopeArg {
    All,
    Url,
    Headers,
    RequestBody,
    ResponseBody,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum KindArg {
    All,
    Responses,
    Failures,
    Tunnels,
}

#[derive(Debug, Args)]
pub(crate) struct ListArgs {
    #[command(flatten)]
    pub(crate) filter: FilterArgs,
    /// Only records with a larger ID.
    #[arg(long)]
    pub(crate) since: Option<u64>,
    /// Only the newest N matching records.
    #[arg(long)]
    pub(crate) limit: Option<usize>,
    /// Print every record field instead of the summary.
    #[arg(long)]
    pub(crate) full: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ShowArgs {
    /// Record ID from `records list`.
    pub(crate) id: u64,
    /// Show only the request or the response.
    #[arg(long, value_enum, default_value = "all")]
    pub(crate) part: PartArg,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum PartArg {
    All,
    Request,
    Response,
}

#[derive(Debug, Args)]
pub(crate) struct BodyArgs {
    /// Record ID from `records list`.
    pub(crate) id: u64,
    /// Which body to print.
    #[arg(long, value_enum, default_value = "response")]
    pub(crate) side: SideArg,
    /// View mode. Defaults to `image` for images and `pretty` otherwise.
    #[arg(long, value_enum)]
    pub(crate) view: Option<ViewArg>,
    /// Cut the printed text to N bytes; JSON reports `truncated`.
    #[arg(long)]
    pub(crate) max_bytes: Option<usize>,
    /// Print the JSON Tree row with this path, such as `$.items[0].id`.
    #[arg(long, conflicts_with_all = ["xpath", "view"])]
    pub(crate) json_path: Option<String>,
    /// Print the XML Tree row with this `XPath`, such as `/rss/channel/title`.
    #[arg(long, conflicts_with = "view")]
    pub(crate) xpath: Option<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum SideArg {
    Request,
    Response,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ViewArg {
    Pretty,
    Raw,
    Tree,
    Hex,
}

#[derive(Debug, Args)]
pub(crate) struct WatchArgs {
    #[command(flatten)]
    pub(crate) filter: FilterArgs,
    /// Also report retained records with a larger ID. Defaults to new records only.
    #[arg(long)]
    pub(crate) since: Option<u64>,
    /// Print every record field instead of the summary.
    #[arg(long)]
    pub(crate) full: bool,
}

#[derive(Debug, Args)]
pub(crate) struct WaitArgs {
    #[command(flatten)]
    pub(crate) filter: FilterArgs,
    /// Only records with a larger ID. Defaults to every retained record.
    #[arg(long)]
    pub(crate) since: Option<u64>,
    /// How long to wait, such as `500ms`, `10s`, or `2m` (at most 1h).
    #[arg(long, default_value = "30s", value_parser = parse_duration)]
    pub(crate) timeout: Duration,
}

impl From<&FilterArgs> for FilterSpec {
    fn from(args: &FilterArgs) -> Self {
        Self {
            text: args.filter.clone(),
            scope: match args.scope {
                ScopeArg::All => SearchScope::All,
                ScopeArg::Url => SearchScope::Url,
                ScopeArg::Headers => SearchScope::Headers,
                ScopeArg::RequestBody => SearchScope::RequestBody,
                ScopeArg::ResponseBody => SearchScope::ResponseBody,
            },
            options: MatchOptions {
                case_sensitive: args.case_sensitive,
                regex: args.regex,
            },
            kind: Kind(match args.kind {
                KindArg::All => RecordFilter::All,
                KindArg::Responses => RecordFilter::Responses,
                KindArg::Failures => RecordFilter::Failures,
                KindArg::Tunnels => RecordFilter::Tunnels,
            }),
        }
    }
}

impl From<&BodyArgs> for BodyRequest {
    fn from(args: &BodyArgs) -> Self {
        Self {
            id: RecordRef::new(args.id),
            side: match args.side {
                SideArg::Request => BodySide::Request,
                SideArg::Response => BodySide::Response,
            },
            view: args.view.map(|view| match view {
                ViewArg::Pretty => BodyView::Pretty,
                ViewArg::Raw => BodyView::Raw,
                ViewArg::Tree => BodyView::Tree,
                ViewArg::Hex => BodyView::Hex,
            }),
            max_bytes: args.max_bytes,
            path: args
                .json_path
                .clone()
                .map(TreePath::Json)
                .or_else(|| args.xpath.clone().map(TreePath::Xml)),
        }
    }
}
