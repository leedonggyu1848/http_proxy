//! Public DASH download types: configuration, phase, progress, summary, error,
//! and outcome. None of them hold URLs or credentials.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use http_inspector_hls::Origin;
use http_inspector_hls::transport::DownloadPolicy;
use http_inspector_hls::{ManualCredentialsError, SegmentStatus};
use http_inspector_store::BodyStore;
use thiserror::Error;

use crate::mpd::DashTrackKind;
use crate::plan::{DashDownloadPlan, DashSegmentRole};

const DEFAULT_MAX_CONCURRENCY: usize = 4;

/// Parameters for one DASH download job.
///
/// Carries no credentials; manual values are passed separately to
/// [`start_dash_download_with_manual`](super::start_dash_download_with_manual).
#[derive(Clone, Debug)]
pub struct DashDownloadConfig {
    pub plan: DashDownloadPlan,
    pub output_directory: PathBuf,
    pub body_store: Option<BodyStore>,
    pub additional_upstream_root: Option<PathBuf>,
    pub proxy_addr: Option<SocketAddr>,
    /// Parallel fetches across all tracks, clamped to `1..=8`.
    pub max_concurrency: usize,
    pub(super) policy: DownloadPolicy,
}

impl DashDownloadConfig {
    #[must_use]
    pub const fn new(
        plan: DashDownloadPlan,
        output_directory: PathBuf,
        body_store: Option<BodyStore>,
    ) -> Self {
        Self {
            plan,
            output_directory,
            body_store,
            additional_upstream_root: None,
            proxy_addr: None,
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
            policy: DownloadPolicy::manual(),
        }
    }

    /// Restricts automatic fetches and redirects to these origins and enables
    /// the free-space reserve. An empty list permits captured bodies only.
    #[must_use]
    pub fn with_automatic_origins(mut self, origins: Vec<Origin>) -> Self {
        self.policy = DownloadPolicy::automatic(origins);
        self
    }

    #[must_use]
    pub const fn with_proxy_addr(mut self, proxy_addr: Option<SocketAddr>) -> Self {
        self.proxy_addr = proxy_addr;
        self
    }

    #[must_use]
    pub fn with_additional_upstream_root(mut self, path: Option<PathBuf>) -> Self {
        self.additional_upstream_root = path;
        self
    }
}

/// Execution phase of a DASH download job.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DashDownloadPhase {
    Downloading,
    /// Joining each track's initialization and media segments.
    Assembling,
    /// Combining the selected tracks into one MP4 with `ffmpeg`.
    Muxing,
    Finished,
}

/// Progress of one selected representation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DashTrackProgress {
    pub kind: DashTrackKind,
    pub representation_id: String,
    /// Resources including the initialization segment.
    pub total: usize,
    pub completed: usize,
    pub reused: usize,
    pub downloaded: usize,
    /// One status per resource, in [`DashTrackPlan::segments`](crate::DashTrackPlan::segments) order.
    pub statuses: Vec<SegmentStatus>,
}

/// Non-blocking snapshot of a running download.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DashDownloadProgress {
    pub phase: DashDownloadPhase,
    /// Primary track first, then audio.
    pub tracks: Vec<DashTrackProgress>,
    pub downloaded_bytes: u64,
    pub cancelled: bool,
}

/// Summary of a published MP4.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DashDownloadSummary {
    pub path: PathBuf,
    pub total_bytes: u64,
    pub total_segments: usize,
    pub reused_segments: usize,
    pub downloaded_segments: usize,
}

/// Position of a resource for error messages: track kind and role only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DashResource {
    pub track: DashTrackKind,
    pub role: DashSegmentRole,
}

impl fmt::Display for DashResource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let track = match self.track {
            DashTrackKind::Video => "video",
            DashTrackKind::Audio => "audio",
            DashTrackKind::Muxed => "audio/video",
        };
        match self.role {
            DashSegmentRole::Init => write!(f, "{track} initialization segment"),
            DashSegmentRole::Media(index) => write!(f, "{track} segment #{}", index + 1),
            DashSegmentRole::Whole => write!(f, "{track} media file"),
        }
    }
}

/// Why a DASH download failed. Messages hold no URLs, paths given by the
/// manifest, or header values.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum DashDownloadError {
    #[error("The selected {0:?} representation has no segments")]
    EmptyTrack(DashTrackKind),
    #[error("The selected {0:?} representation is fMP4 without an initialization segment")]
    MissingInit(DashTrackKind),
    #[error("HTTP {status} on {resource}")]
    HttpStatus { resource: DashResource, status: u16 },
    #[error("Transfer failed on {resource}: {detail}")]
    Transfer {
        resource: DashResource,
        detail: String,
    },
    #[error("Captured {resource} could not be read: {detail}")]
    CacheRead {
        resource: DashResource,
        detail: String,
    },
    #[error("{resource} is not valid media for its declared container")]
    InvalidMedia { resource: DashResource },
    #[error("The selected tracks exceed the 8 GiB download limit")]
    TooLarge,
    #[error("ffmpeg is not installed")]
    FfmpegMissing,
    #[error("MP4 muxing failed (FFmpeg): {0}")]
    Conversion(String),
    #[error("TLS setup failed: {0}")]
    TlsSetup(String),
    #[error("File write failed: {0}")]
    Io(String),
}

/// Why a download with manual credentials could not start.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum DashStartError {
    #[error(transparent)]
    Credentials(ManualCredentialsError),
    #[error(transparent)]
    Download(DashDownloadError),
}

/// Final outcome of a DASH download job.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DashDownloadOutcome {
    Completed(DashDownloadSummary),
    Cancelled,
    Failed(DashDownloadError),
}
