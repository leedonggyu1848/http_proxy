//! The `records body` document: a body prepared by the same code as the
//! desktop Body tab, cut to the requested size.

use http_inspector_app::analysis::search::is_binary_media_type;
use http_inspector_app::content::format::json_child_path;
use http_inspector_app::content::format::{
    BodyFormat, Notice, NoticeLevel, ViewMode, tree::TreeModel,
};
use http_inspector_app::content::hex::{self, HEX_VIEW_BYTES};
use http_inspector_app::content::view::{self, BodyCapture, BodyInput, BodyView as Prepared};
use http_inspector_app::exchange::{
    BodyPreview, BodyRetention, BodySide, BodySnapshot, Exchange, HeaderPreview, MediaType, Outcome,
};
use serde_json::{Map, Value, json};

use crate::error::{CliError, ErrorCode};
use crate::protocol::{BodyRequest, BodyView, TreePath, side_name, view_name};

/// Leading decoded bytes checked for NUL, as list search does.
const SNIFF_BYTES: usize = 1024;

/// The selected body of one record.
struct Selected<'a> {
    body: &'a BodyPreview,
    headers: &'a HeaderPreview,
    media_type: Option<&'a MediaType>,
}

fn select(record: &Exchange, side: BodySide) -> Result<Selected<'_>, CliError> {
    match (side, record.outcome()) {
        (BodySide::Request, _) => {
            let request = record.request();
            let body = request.body().ok_or_else(|| {
                CliError::new(ErrorCode::BodyUnavailable, "The request has no body")
            })?;
            Ok(Selected {
                body,
                headers: request.headers(),
                media_type: request.media_type(),
            })
        }
        (BodySide::Response, Outcome::Response(response)) => Ok(Selected {
            body: response.body(),
            headers: response.headers(),
            media_type: response.media_type(),
        }),
        (BodySide::Response, outcome) => Err(CliError::new(
            ErrorCode::BodyUnavailable,
            format!("The record has no response ({outcome})"),
        )),
    }
}

/// Builds the `records body` document for `request`.
pub(crate) fn render(record: &Exchange, request: &BodyRequest) -> Result<Value, CliError> {
    let selected = select(record, request.side)?;
    let snapshot = selected.body.snapshot().ok_or_else(|| {
        CliError::new(ErrorCode::Busy, "The body is being written").with_hint("retry shortly")
    })?;
    if snapshot.retention() == BodyRetention::Omitted {
        return Err(CliError::new(
            ErrorCode::BodyUnavailable,
            "The body was not retained in memory",
        )
        .with_hint("save the full session log with `http-proxy log save`"));
    }
    let encodings: Vec<&str> = selected.headers.get("content-encoding").collect();
    let view = if request.path.is_some() {
        BodyView::Tree
    } else {
        request.view.unwrap_or(BodyView::Pretty)
    };
    let mut document = json!({
        "id": record.id().value(),
        "side": side_name(request.side),
        "view": view_name(view),
        "media_type": selected.media_type.map(MediaType::essence),
        "content_encoding": encodings,
        "observed_bytes": snapshot.observed_bytes(),
        "retained_bytes": snapshot.bytes().len(),
        "capture": BodyCapture::of(&snapshot).name(),
    });
    let content = match view {
        BodyView::Hex => hex_view(&snapshot, request.max_bytes),
        BodyView::Pretty | BodyView::Raw | BodyView::Tree => {
            if selected.media_type.is_some_and(is_binary_media_type) {
                return Err(binary());
            }
            let input = BodyInput {
                bytes: snapshot.bytes(),
                encodings: &encodings,
                media_type: selected.media_type,
                capture: BodyCapture::of(&snapshot),
            };
            text_view(&input, view, request)?
        }
    };
    if let (Some(document), Value::Object(content)) = (document.as_object_mut(), content) {
        document.extend(content);
    }
    Ok(document)
}

fn binary() -> CliError {
    CliError::new(ErrorCode::BinaryBody, "The body is binary")
        .with_hint("use `--view hex`, or save the session log with `http-proxy log save`")
}

/// Cuts `text` to at most `max` bytes at a character boundary.
fn cut(text: &str, max: Option<usize>) -> (&str, bool) {
    let Some(max) = max.filter(|max| *max < text.len()) else {
        return (text, false);
    };
    let end = (0..=max)
        .rev()
        .find(|end| text.is_char_boundary(*end))
        .unwrap_or(0);
    (text.get(..end).unwrap_or_default(), true)
}

fn text_document(text: &str, max: Option<usize>) -> Map<String, Value> {
    let (shown, truncated) = cut(text, max);
    let mut map = Map::new();
    map.insert("text".to_owned(), json!(shown));
    map.insert("text_bytes".to_owned(), json!(text.len()));
    map.insert("truncated".to_owned(), json!(truncated));
    map
}

fn hex_view(snapshot: &BodySnapshot, max_bytes: Option<usize>) -> Value {
    let bytes = snapshot.bytes();
    let limit = max_bytes.unwrap_or(HEX_VIEW_BYTES);
    let (shown, _) = bytes.split_at(bytes.len().min(limit));
    json!({
        "format": "Hex",
        "notices": notices(&[Notice::info(format!(
            "First {} of {} kept bytes, as received (before Content-Encoding is removed).",
            shown.len(),
            bytes.len()
        ))]),
        "text": hex::dump(shown),
        "shown_bytes": shown.len(),
        "truncated": shown.len() < bytes.len(),
    })
}

fn text_view(
    input: &BodyInput<'_>,
    view: BodyView,
    request: &BodyRequest,
) -> Result<Value, CliError> {
    let mode = match view {
        BodyView::Raw => ViewMode::Raw,
        BodyView::Tree => ViewMode::Tree,
        _ => ViewMode::Pretty,
    };
    let prepared = view::prepare(input, mode);
    let (format, notice_list, content) = match prepared {
        Prepared::Unavailable(message) => {
            return Err(CliError::new(ErrorCode::ViewUnavailable, message));
        }
        Prepared::Text(text) => {
            let sniffed = text
                .styled
                .text()
                .get(..SNIFF_BYTES)
                .unwrap_or_else(|| text.styled.text());
            if sniffed.contains('\0') {
                return Err(binary());
            }
            if request.path.is_some() {
                return Err(CliError::new(
                    ErrorCode::ViewUnavailable,
                    format!("{} bodies have no tree", text.format.label()),
                ));
            }
            let content = text_document(text.styled.text(), request.max_bytes);
            (text.format, text.notices, content)
        }
        Prepared::Tree {
            format,
            notices,
            model,
        } => (format, notices, tree_document(format, &model, request)?),
    };
    let mut document = Map::new();
    document.insert("format".to_owned(), json!(format.label()));
    document.insert("notices".to_owned(), notices(&notice_list));
    document.extend(content);
    Ok(Value::Object(document))
}

fn tree_document(
    format: BodyFormat,
    model: &TreeModel,
    request: &BodyRequest,
) -> Result<Map<String, Value>, CliError> {
    if let Some(path) = &request.path {
        let wanted_json = matches!(path, TreePath::Json(_));
        if wanted_json != (format == BodyFormat::Json) {
            return Err(CliError::new(
                ErrorCode::ViewUnavailable,
                if wanted_json {
                    "--json-path needs a JSON body"
                } else {
                    "--xpath needs an XML body"
                },
            ));
        }
        let wanted = match path {
            TreePath::Json(text) => canonical_json_path(text),
            TreePath::Xml(text) => text.clone(),
        };
        let node = model
            .nodes()
            .iter()
            .find(|node| node.path.as_deref() == Some(wanted.as_str()))
            .ok_or_else(|| {
                CliError::new(
                    ErrorCode::PathNotFound,
                    format!("No tree row has the path {}", path.text()),
                )
                .with_hint("list the paths with `--view tree`")
            })?;
        let mut map = text_document(&node.value, request.max_bytes);
        map.insert("path".to_owned(), json!(path.text()));
        return Ok(map);
    }
    let nodes: Vec<Value> = model
        .nodes()
        .iter()
        .map(|node| {
            json!({
                "depth": node.depth,
                "label": node.label.text(),
                "path": node.path,
            })
        })
        .collect();
    let mut map = Map::new();
    map.insert("nodes".to_owned(), Value::Array(nodes));
    Ok(map)
}

/// Rewrites dot segments that are not identifiers, such as `.x-client`,
/// to the bracket form the Tree view uses (`["x-client"]`), so both
/// spellings select the same row. Bracket segments are kept as written.
fn canonical_json_path(path: &str) -> String {
    let Some(rest) = path.strip_prefix('$') else {
        return path.to_owned();
    };
    let mut out = String::from("$");
    let mut chars = rest.chars().peekable();
    while let Some(next) = chars.next() {
        match next {
            '.' => {
                let mut name = String::new();
                while let Some(&c) = chars.peek() {
                    if c == '.' || c == '[' {
                        break;
                    }
                    name.push(c);
                    chars.next();
                }
                out = json_child_path(&out, &name);
            }
            '[' => {
                out.push('[');
                let mut quoted = false;
                let mut escaped = false;
                for c in chars.by_ref() {
                    out.push(c);
                    match c {
                        _ if escaped => escaped = false,
                        '\\' if quoted => escaped = true,
                        '"' => quoted = !quoted,
                        ']' if !quoted => break,
                        _ => {}
                    }
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn notices(list: &[Notice]) -> Value {
    Value::Array(
        list.iter()
            .map(|notice| {
                json!({
                    "level": match notice.level {
                        NoticeLevel::Info => "info",
                        NoticeLevel::Warning => "warning",
                    },
                    "text": notice.text,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
#[expect(
    clippy::indexing_slicing,
    reason = "indexing a serde_json value by key returns null instead of panicking"
)]
mod tests;
