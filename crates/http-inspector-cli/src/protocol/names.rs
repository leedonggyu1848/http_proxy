//! Wire names of the enums in requests and their parsers.

use http_inspector_analysis::filter::RecordFilter;
use http_inspector_analysis::search::SearchScope;
use http_inspector_exchange::BodySide;

use super::{BodyView, Part, invalid};
use crate::error::CliError;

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
