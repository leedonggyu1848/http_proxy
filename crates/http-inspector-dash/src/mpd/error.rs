//! Parse errors and the fixed limits they report.
//!
//! No variant carries manifest text, attribute values or URLs, so errors are
//! safe to log and show even when the manifest holds signed query strings.

use thiserror::Error;

/// Largest manifest body accepted, in bytes.
pub const MAX_MPD_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_DEPTH: usize = 32;
pub(super) const MAX_ELEMENTS: usize = 50_000;
pub(super) const MAX_ATTRIBUTE_BYTES: usize = 8 * 1024;
pub(super) const MAX_TEXT_BYTES: usize = 8 * 1024;
pub(super) const MAX_REPRESENTATIONS: usize = 128;
pub(super) const MAX_SEGMENTS_PER_REPRESENTATION: u64 = 20_000;
pub(super) const MAX_TOTAL_SEGMENTS: u64 = 200_000;
pub(super) const MAX_TIMELINE_ENTRIES: usize = 20_000;
pub(super) const MAX_URL_BYTES: usize = 8 * 1024;
pub(super) const MAX_TOTAL_URL_BYTES: usize = 64 * 1024 * 1024;
/// Seven days, in nanoseconds.
pub(super) const MAX_DURATION_NANOS: u64 = 7 * 24 * 60 * 60 * 1_000_000_000;

/// Reason a manifest could not be parsed into a downloadable presentation.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum DashParseError {
    #[error("manifest is larger than {MAX_MPD_BYTES} bytes")]
    TooLarge,
    #[error("manifest is not well-formed UTF-8 XML")]
    NotXml,
    #[error("manifest uses a forbidden XML feature: {0}")]
    Forbidden(DashForbidden),
    #[error("manifest exceeds a limit: {0}")]
    LimitExceeded(DashLimit),
    /// The static string names the element or attribute, never its value.
    #[error("manifest has an invalid or missing {0}")]
    Malformed(&'static str),
    #[error("unsupported DASH manifest: {0}")]
    Unsupported(DashUnsupported),
    #[error("manifest contains an invalid or non-HTTP URL")]
    Url,
}

/// XML constructs rejected before any value is interpreted.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum DashForbidden {
    #[error("document type declaration")]
    Doctype,
    #[error("processing instruction")]
    ProcessingInstruction,
    #[error("entity reference")]
    EntityReference,
    #[error("XInclude")]
    XInclude,
}

/// DASH features this downloader does not handle.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum DashUnsupported {
    #[error("live (dynamic) presentation")]
    Dynamic,
    #[error("multiple periods")]
    MultiplePeriods,
    #[error("protected (DRM) content")]
    Protected,
    #[error("remote elements (xlink)")]
    Xlink,
    #[error("byte-range addressing")]
    ByteRange,
    #[error("external SegmentBase initialization or index resource")]
    ExternalSegmentBase,
    #[error("WebM segments")]
    WebM,
    #[error("unknown segment container")]
    UnknownContainer,
    #[error("no downloadable video")]
    NoVideo,
    #[error("unsupported segment template")]
    UnsupportedTemplate,
    #[error("no segment addressing")]
    MissingAddressing,
    #[error("unrecognized essential property")]
    EssentialProperty,
}

/// Fixed resource limit that a manifest exceeded.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum DashLimit {
    #[error("element nesting depth")]
    Depth,
    #[error("element count")]
    Elements,
    #[error("attribute length")]
    AttributeBytes,
    #[error("text length")]
    TextBytes,
    #[error("representation count")]
    Representations,
    #[error("segments per representation")]
    SegmentsPerRepresentation,
    #[error("total segment count")]
    TotalSegments,
    #[error("segment timeline entries")]
    TimelineEntries,
    #[error("URL length")]
    UrlBytes,
    #[error("total URL length")]
    TotalUrlBytes,
    #[error("duration")]
    Duration,
}

impl From<DashUnsupported> for DashParseError {
    fn from(value: DashUnsupported) -> Self {
        Self::Unsupported(value)
    }
}

impl From<DashLimit> for DashParseError {
    fn from(value: DashLimit) -> Self {
        Self::LimitExceeded(value)
    }
}

impl From<DashForbidden> for DashParseError {
    fn from(value: DashForbidden) -> Self {
        Self::Forbidden(value)
    }
}
