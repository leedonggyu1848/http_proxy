//! Public HLS inspection model: session plan, variant entries and media state,
//! blocked reasons, reference request, and the per-segment download plan.

use std::fmt;

use http_inspector_exchange::{Exchange, RecordId};
use thiserror::Error;

use super::super::headers::SafeRequestHeaders;
use super::super::playlist::{
    MediaPlaylist, MediaSegment, PlaylistParseError, UnsupportedHlsFeature,
};
use super::super::url::{HlsUrl, HlsUrlError, Origin};

/// Reason an HLS playlist record could not be opened for inspection.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum HlsInspectError {
    #[error("invalid playlist URL: {0}")]
    InvalidUrl(#[from] HlsUrlError),
    #[error("playlist response is not a complete 200 OK body")]
    IncompletePlaylist,
    #[error("playlist body is too large to parse")]
    PlaylistTooLarge,
    #[error("playlist body could not be decoded")]
    DecodeFailed,
    #[error("playlist body is not valid UTF-8")]
    InvalidUtf8,
    #[error("{0}")]
    Parse(#[from] PlaylistParseError),
}

/// Complete inspection result for one opened HLS playlist record.
#[derive(Clone, Debug)]
pub struct HlsSessionPlan {
    pub source_record_id: RecordId,
    pub source_url: HlsUrl,
    pub is_master: bool,
    pub variants: Vec<HlsVariantEntry>,
    pub default_variant: usize,
}

/// One selectable quality variant (or the single stream for a media playlist).
#[derive(Clone, Debug)]
pub struct HlsVariantEntry {
    pub quality_label: String,
    pub bandwidth_label: String,
    pub resolution: Option<String>,
    pub codecs: Option<String>,
    pub playlist_url: HlsUrl,
    pub playlist_record_id: Option<RecordId>,
    pub state: VariantMediaState,
}

impl HlsVariantEntry {
    /// Returns the parsed media plan when this variant's media playlist was captured and parsed.
    #[must_use]
    pub fn media(&self) -> Option<&MediaDownloadPlan> {
        match &self.state {
            VariantMediaState::Ready(plan) => Some(plan),
            VariantMediaState::NotCaptured | VariantMediaState::Failed(_) => None,
        }
    }

    /// Reports whether downloading this variant is currently allowed.
    #[must_use]
    pub fn can_download(&self) -> bool {
        self.media().is_some_and(MediaDownloadPlan::can_download)
    }

    /// Returns why downloading is disabled for this variant, if blocked.
    #[must_use]
    pub fn blocked_reason(&self) -> Option<HlsBlockedReason> {
        match &self.state {
            VariantMediaState::NotCaptured => Some(HlsBlockedReason::PlaylistNotCaptured),
            VariantMediaState::Failed(message) => {
                Some(HlsBlockedReason::PlaylistParseFailed(message.clone()))
            }
            VariantMediaState::Ready(plan) => plan.blocked.clone(),
        }
    }
}

/// Availability of a variant's media playlist within the current capture session.
#[derive(Clone, Debug)]
pub enum VariantMediaState {
    NotCaptured,
    Failed(String),
    Ready(Box<MediaDownloadPlan>),
}

/// Reason a variant cannot currently be downloaded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HlsBlockedReason {
    PlaylistNotCaptured,
    PlaylistParseFailed(String),
    Unsupported(UnsupportedHlsFeature),
    NoSegments,
    MissingChromeSegmentRequest,
}

impl fmt::Display for HlsBlockedReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PlaylistNotCaptured => f.write_str(
                "Media playlist not captured yet. Play this quality in Chrome, then refresh.",
            ),
            Self::PlaylistParseFailed(err) => write!(f, "Media playlist could not be parsed: {err}"),
            Self::Unsupported(feature) => write!(f, "Unsupported HLS stream: {feature}."),
            Self::NoSegments => f.write_str("Media playlist lists no segments."),
            Self::MissingChromeSegmentRequest => f.write_str(
                "No Chrome .ts segment request captured for this quality. Play this quality in Chrome, then refresh.",
            ),
        }
    }
}

/// The Chrome `.ts` segment request that unlocks downloading for a media playlist.
#[derive(Clone, Debug)]
pub struct ReferenceRequest {
    pub record_id: RecordId,
    pub url: HlsUrl,
    pub origin: Origin,
    pub same_origin_headers: SafeRequestHeaders,
    pub cross_origin_headers: SafeRequestHeaders,
}

/// Metadata needed to reuse a completely stored segment response without re-fetching.
#[derive(Clone, Debug)]
pub struct CachedSegment {
    pub record_id: RecordId,
    pub exchange: Exchange,
    pub encodings: Vec<String>,
    pub observed_bytes: u64,
}

/// Planned source of one segment in a media playlist.
#[derive(Clone, Debug)]
pub enum SegmentSource {
    Cached(CachedSegment),
    Fetch { headers: SafeRequestHeaders },
}

/// Download plan entry for a single ordered segment.
#[derive(Clone, Debug)]
pub struct SegmentPlan {
    pub segment: MediaSegment,
    pub source: SegmentSource,
}

impl SegmentPlan {
    #[must_use]
    pub const fn is_cached(&self) -> bool {
        matches!(self.source, SegmentSource::Cached(_))
    }
}

/// Complete download plan for one captured media playlist.
#[derive(Clone, Debug)]
pub struct MediaDownloadPlan {
    pub playlist: MediaPlaylist,
    pub segments: Vec<SegmentPlan>,
    pub cached_count: usize,
    pub missing_count: usize,
    pub reference: Option<ReferenceRequest>,
    pub blocked: Option<HlsBlockedReason>,
    pub convert_to_mp4: bool,
    pub suggested_file_name: String,
}

impl MediaDownloadPlan {
    #[must_use]
    pub const fn can_download(&self) -> bool {
        self.blocked.is_none()
    }
}
