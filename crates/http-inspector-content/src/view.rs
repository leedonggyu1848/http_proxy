//! The text view of one captured body: `Content-Encoding` removed, the
//! format settled, and the text prepared for Pretty, Raw, or Tree, with the
//! notices that say how much of the body the view covers.
//!
//! The desktop body tab and the command line share this module so both show
//! the same text and the same notices for the same capture.

use http_inspector_exchange::capture::BODY_PREVIEW_BYTES;
use http_inspector_exchange::{BodyLifecycle, BodyRetention, BodySnapshot, MediaType};

use crate::decode::{self, BodyText};
use crate::detect;
use crate::format::{self, BodyFormat, FormatError, Notice, Styled, ViewMode, tree::TreeModel};

/// Maximum number of decoded bytes shown in the desktop full-body view.
pub const VIEW_BODY_LIMIT_BYTES: usize = 64 * 1024 * 1024;

/// How much of a body the retained bytes cover, and why not all of it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BodyCapture {
    /// The retained bytes are the whole body.
    Whole,
    /// The body was longer than the preview keeps.
    Truncated,
    /// More of the body may still arrive.
    Streaming,
    /// The body stopped before its end: the sender interrupted it or the
    /// receiver cancelled it.
    Ended,
}

impl BodyCapture {
    /// Reads the capture state of a body snapshot. A preview cut at the
    /// retention limit stays cut whatever happens to the stream, so
    /// truncation wins over the lifecycle.
    #[must_use]
    pub fn of(snapshot: &BodySnapshot) -> Self {
        if snapshot.is_complete() {
            return Self::Whole;
        }
        match (snapshot.retention(), snapshot.lifecycle()) {
            (BodyRetention::Prefix, BodyLifecycle::Streaming) => Self::Streaming,
            (BodyRetention::Prefix, BodyLifecycle::Interrupted | BodyLifecycle::Cancelled) => {
                Self::Ended
            }
            (BodyRetention::Truncated | BodyRetention::Omitted, _)
            | (BodyRetention::Prefix, BodyLifecycle::Complete) => Self::Truncated,
        }
    }

    /// Reports whether the retained bytes are the whole body.
    #[must_use]
    pub const fn is_whole(self) -> bool {
        matches!(self, Self::Whole)
    }

    /// Stable lowercase name, used by machine-readable output.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Whole => "whole",
            Self::Truncated => "truncated",
            Self::Streaming => "streaming",
            Self::Ended => "ended",
        }
    }

    /// Why the view ends before the body does; `None` for a whole body.
    #[must_use]
    pub fn notice(self) -> Option<Notice> {
        let text = match self {
            Self::Whole => return None,
            Self::Truncated => body_truncated(BODY_PREVIEW_BYTES / 1024),
            Self::Streaming => BODY_STREAMING.to_owned(),
            Self::Ended => BODY_ENDED.to_owned(),
        };
        Some(Notice::warning(text))
    }
}

/// Body notice: the preview kept only the first `kib` KiB.
#[must_use]
pub fn body_truncated(kib: usize) -> String {
    format!("Showing the first {kib} KiB captured")
}

/// Body notice: the body is still arriving.
pub const BODY_STREAMING: &str = "Still receiving; showing what arrived";

/// Body notice: the body stopped before its end.
pub const BODY_ENDED: &str = "Ended early; showing what arrived";

/// Body notice: the body store kept only a prefix without a specific reason.
pub const BODY_STORE_PARTIAL: &str = "Showing only what the body store kept";

/// Body notice: the body store kept only a prefix, with an optional reason.
#[must_use]
pub fn body_store_partial(reason: Option<&str>) -> String {
    reason
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map_or_else(
            || BODY_STORE_PARTIAL.to_owned(),
            |reason| format!("Showing what the body store kept: {reason}"),
        )
}

/// Body notice: the view stopped at `limit_bytes` because the body is larger.
#[must_use]
pub fn body_view_limited(limit_bytes: usize) -> String {
    format!(
        "Showing the first {}; the body is larger",
        decode::format_byte_limit(limit_bytes)
    )
}

/// How much of a body a view covers, and why it may be partial.
///
/// Unlike [`BodyCapture`], which describes only the in-memory preview,
/// `BodyCoverage` also distinguishes a body cut at the view display limit or
/// partially retained by the body store.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum BodyCoverage {
    /// The view covers the whole body.
    Whole,
    /// Only the in-memory preview is available (for example, no body store).
    PreviewOnly,
    /// More of the body may still arrive.
    Receiving,
    /// The transfer stopped before its end (interrupted or cancelled).
    Ended,
    /// The body store kept only a prefix; `reason` explains why if known.
    StorePartial { reason: Option<String> },
    /// The body exceeded the view display limit and was cut at `limit` bytes.
    DisplayLimit { limit: usize },
}

impl BodyCoverage {
    /// Reports whether the view covers the whole body.
    #[must_use]
    pub const fn is_whole(&self) -> bool {
        matches!(self, Self::Whole)
    }

    /// Why the view ends before the body does; `None` for a whole body.
    #[must_use]
    pub fn notice(&self) -> Option<Notice> {
        let text = match self {
            Self::Whole => return None,
            Self::PreviewOnly => body_truncated(BODY_PREVIEW_BYTES / 1024),
            Self::Receiving => BODY_STREAMING.to_owned(),
            Self::Ended => BODY_ENDED.to_owned(),
            Self::StorePartial { reason } => body_store_partial(reason.as_deref()),
            Self::DisplayLimit { limit } => body_view_limited(*limit),
        };
        Some(Notice::warning(text))
    }
}

impl From<BodyCapture> for BodyCoverage {
    fn from(capture: BodyCapture) -> Self {
        match capture {
            BodyCapture::Whole => Self::Whole,
            BodyCapture::Truncated => Self::PreviewOnly,
            BodyCapture::Streaming => Self::Receiving,
            BodyCapture::Ended => Self::Ended,
        }
    }
}

/// A captured body preview to prepare.
#[derive(Clone, Copy, Debug)]
pub struct BodyInput<'a> {
    /// Retained bytes, still `Content-Encoding` encoded.
    pub bytes: &'a [u8],
    /// `Content-Encoding` tokens in the order they were applied.
    pub encodings: &'a [&'a str],
    /// The declared media type, if any.
    pub media_type: Option<&'a MediaType>,
    /// How much of the body the bytes cover.
    pub capture: BodyCapture,
}

/// A body to prepare for display with an explicit byte limit and coverage.
#[derive(Clone, Debug)]
pub struct ViewBodyInput<'a> {
    /// Body bytes (encoded if `encodings` is non-empty, or already decoded).
    pub bytes: &'a [u8],
    /// `Content-Encoding` tokens in the order they were applied.
    pub encodings: &'a [&'a str],
    /// The declared media type, if any.
    pub media_type: Option<&'a MediaType>,
    /// How much of the body `bytes` cover.
    pub coverage: BodyCoverage,
    /// Maximum number of decoded bytes to include in the text view.
    pub limit: usize,
}

/// Body text with `Content-Encoding` removed and its format settled.
#[derive(Debug, Eq, PartialEq)]
pub struct DecodedBody {
    /// Decoded text, cut to the decode limit.
    pub text: String,
    /// Format detected from the media type and the text.
    pub format: BodyFormat,
    /// The decoding used and why the text may end early, in display order.
    pub notices: Vec<Notice>,
    /// Whether the decoded text was cut at the display/decode limit.
    pub cut: bool,
}

/// Removes `Content-Encoding` up to the default preview limit and settles the
/// format. The error explains why no text can be shown.
pub fn decode_body(input: &BodyInput<'_>) -> Result<DecodedBody, String> {
    decode_body_inner(
        input.bytes,
        input.encodings,
        input.media_type,
        &BodyCoverage::from(input.capture),
        decode::PREVIEW_BYTES,
        true,
    )
}

fn decode_body_checked(input: &BodyInput<'_>) -> Result<Option<DecodedBody>, String> {
    let coverage = BodyCoverage::from(input.capture);
    let decoded = decode::decode_limited_bytes(
        input.bytes,
        input.encodings,
        coverage.is_whole(),
        decode::PREVIEW_BYTES,
    );
    if decoded.has_binary_head() {
        return Ok(None);
    }
    settle_decoded_body(
        decoded.into_text(),
        input.bytes,
        input.encodings,
        input.media_type,
        &coverage,
        DecodeOptions {
            limit: decode::PREVIEW_BYTES,
            preview_mode: true,
        },
    )
    .map(Some)
}

/// Removes `Content-Encoding` up to `limit` decoded bytes and settles the format.
///
/// Keeps the [`BodyInput`] signature while letting callers control the decode
/// limit; if the decoded output exceeds `limit`, a
/// [`BodyCoverage::DisplayLimit`] warning notice is attached.
pub fn decode_body_limited(input: &BodyInput<'_>, limit: usize) -> Result<DecodedBody, String> {
    decode_body_inner(
        input.bytes,
        input.encodings,
        input.media_type,
        &BodyCoverage::from(input.capture),
        limit,
        false,
    )
}

/// Removes `Content-Encoding` up to `input.limit` decoded bytes and settles the format.
///
/// Reports non-limit `input.coverage` notices and attaches a
/// [`BodyCoverage::DisplayLimit`] warning notice when decoding cuts the output
/// at `input.limit`, or when `input.coverage` is
/// [`BodyCoverage::DisplayLimit`] and `input.bytes` reaches that upstream
/// limit (`DecodedBody::cut == true`).
pub fn decode_body_for_view(input: &ViewBodyInput<'_>) -> Result<DecodedBody, String> {
    decode_body_inner(
        input.bytes,
        input.encodings,
        input.media_type,
        &input.coverage,
        input.limit,
        false,
    )
}

fn decode_body_inner(
    bytes: &[u8],
    encodings: &[&str],
    media_type: Option<&MediaType>,
    coverage: &BodyCoverage,
    limit: usize,
    preview_mode: bool,
) -> Result<DecodedBody, String> {
    settle_decoded_body(
        decode::decode_limited(bytes, encodings, coverage.is_whole(), limit),
        bytes,
        encodings,
        media_type,
        coverage,
        DecodeOptions {
            limit,
            preview_mode,
        },
    )
}

#[derive(Clone, Copy)]
struct DecodeOptions {
    limit: usize,
    preview_mode: bool,
}

fn settle_decoded_body(
    body_text: BodyText,
    bytes: &[u8],
    encodings: &[&str],
    media_type: Option<&MediaType>,
    coverage: &BodyCoverage,
    options: DecodeOptions,
) -> Result<DecodedBody, String> {
    let (text, decoding, decode_cut) = match body_text {
        BodyText::Ready { text, notice, cut } => (text, notice, cut),
        BodyText::Unavailable(message) => return Err(message),
    };
    // Upstream (e.g. BodyStore::read_for_view) may already have cut the bytes
    // at `upstream_limit` and reported `BodyCoverage::DisplayLimit`. Honor
    // that only when the input actually reaches `upstream_limit` so an
    // under-limit body cannot produce a false "the body is larger" warning.
    let upstream_limit_cut = match coverage {
        BodyCoverage::DisplayLimit {
            limit: upstream_limit,
        } if bytes.len() >= *upstream_limit => Some(*upstream_limit),
        _ => None,
    };
    let display_limit = match (decode_cut, upstream_limit_cut) {
        (true, Some(upstream)) => Some(options.limit.min(upstream)),
        (true, None) => Some(options.limit),
        (false, Some(upstream)) => Some(upstream),
        (false, None) => None,
    };
    let cut = display_limit.is_some();
    let format = detect::settle(media_type, text.as_bytes());
    let mut notices = Vec::new();
    // In non-preview mode, a cut unencoded body is reported via the
    // DisplayLimit warning below instead of a duplicate Info notice.
    let keep_decoding_notice = options.preview_mode || !decode_cut || !encodings.is_empty();
    if keep_decoding_notice && let Some(info) = decoding {
        notices.push(Notice::info(info));
    }
    if options.preview_mode {
        if let Some(notice) = coverage.notice() {
            notices.push(notice);
        }
    } else {
        if !matches!(coverage, BodyCoverage::DisplayLimit { .. })
            && let Some(notice) = coverage.notice()
        {
            notices.push(notice);
        }
        if let Some(effective_limit) = display_limit
            && let Some(notice) = (BodyCoverage::DisplayLimit {
                limit: effective_limit,
            })
            .notice()
        {
            notices.push(notice);
        }
    }
    Ok(DecodedBody {
        text,
        format,
        notices,
        cut,
    })
}

/// Notice shown when Tree was asked for and Pretty is shown instead.
/// `error` is the reason the tree could not be read, or `None` when the
/// format has no tree.
#[must_use]
pub fn tree_fallback_notice(format: BodyFormat, error: Option<&FormatError>) -> Notice {
    error.map_or_else(
        || {
            Notice::warning(format!(
                "Tree view is not available for {}; showing Pretty.",
                format.label()
            ))
        },
        |reason| Notice::warning(format!("Showing Pretty: could not read a tree: {reason}.")),
    )
}

/// Body text formatted for Pretty or Raw.
#[derive(Debug, Eq, PartialEq)]
pub struct TextView {
    /// Settled body format.
    pub format: BodyFormat,
    /// Everything the reader should know about the view, in display order.
    pub notices: Vec<Notice>,
    /// Formatted text and its token kinds.
    pub styled: Styled,
}

/// Formats decoded text for `mode`. Tree has no text of its own and is
/// formatted as Pretty.
#[must_use]
pub fn text_view(decoded: DecodedBody, mode: ViewMode) -> TextView {
    let DecodedBody {
        text,
        format,
        mut notices,
        cut: _,
    } = decoded;
    let formatted = format::format(format, mode, &text);
    notices.extend(formatted.notices);
    TextView {
        format,
        notices,
        styled: formatted.styled,
    }
}

/// A body prepared for one view mode.
#[derive(Debug)]
pub enum BodyView {
    /// No text can be shown, with the reason.
    Unavailable(String),
    /// A JSON or XML tree.
    Tree {
        /// Settled body format.
        format: BodyFormat,
        /// Everything the reader should know about the view, in display order.
        notices: Vec<Notice>,
        /// The parsed tree.
        model: TreeModel,
    },
    /// Pretty or Raw text, also used when Tree is not available.
    Text(TextView),
}

/// A prepared text view or a decoded body identified as binary.
#[derive(Debug)]
pub enum CheckedBodyView {
    /// The decoded byte head contains NUL.
    Binary,
    /// A text view or its existing unavailability reason.
    View(BodyView),
}

/// Prepares a body for `mode` in one step. The desktop body tab runs the
/// same steps with its own tree cache.
#[must_use]
pub fn prepare(input: &BodyInput<'_>, mode: ViewMode) -> BodyView {
    match decode_body(input) {
        Ok(decoded) => prepare_decoded(decoded, mode),
        Err(message) => BodyView::Unavailable(message),
    }
}

/// Prepares a preview after checking its decoded byte head, in one decode.
#[must_use]
pub fn prepare_checked(input: &BodyInput<'_>, mode: ViewMode) -> CheckedBodyView {
    match decode_body_checked(input) {
        Ok(None) => CheckedBodyView::Binary,
        Ok(Some(decoded)) => CheckedBodyView::View(prepare_decoded(decoded, mode)),
        Err(message) => CheckedBodyView::View(BodyView::Unavailable(message)),
    }
}

/// Prepares a view body for `mode` in one step with an explicit byte limit
/// and coverage.
#[must_use]
pub fn prepare_for_view(input: &ViewBodyInput<'_>, mode: ViewMode) -> BodyView {
    match decode_body_for_view(input) {
        Ok(decoded) => prepare_decoded(decoded, mode),
        Err(message) => BodyView::Unavailable(message),
    }
}

fn prepare_decoded(mut decoded: DecodedBody, mode: ViewMode) -> BodyView {
    if mode == ViewMode::Tree {
        match format::tree::build(decoded.format, &decoded.text) {
            Some(Ok(model)) => {
                let mut notices = decoded.notices;
                notices.extend(model.incomplete.as_deref().map(Notice::warning));
                return BodyView::Tree {
                    format: decoded.format,
                    notices,
                    model,
                };
            }
            Some(Err(reason)) => decoded
                .notices
                .push(tree_fallback_notice(decoded.format, Some(&reason))),
            None => decoded
                .notices
                .push(tree_fallback_notice(decoded.format, None)),
        }
    }
    BodyView::Text(text_view(decoded, mode))
}

#[cfg(test)]
mod tests;
