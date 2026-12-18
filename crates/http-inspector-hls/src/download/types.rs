//! Public HLS download types: job configuration, phase, per-segment status,
//! progress snapshot, summary, error, and final outcome.

use std::net::SocketAddr;
use std::path::PathBuf;

use thiserror::Error;

use super::super::plan::{HlsBlockedReason, MediaDownloadPlan};
use crate::Origin;
use crate::transport::DownloadPolicy;
use http_inspector_store::BodyStore;

const DEFAULT_MAX_CONCURRENCY: usize = 4;

/// Parameters required to start an HLS media download.
#[derive(Clone, Debug)]
pub struct HlsDownloadConfig {
    pub plan: MediaDownloadPlan,
    pub output_directory: PathBuf,
    pub body_store: Option<BodyStore>,
    pub additional_upstream_root: Option<PathBuf>,
    pub proxy_addr: Option<SocketAddr>,
    pub max_concurrency: usize,
    pub(super) policy: DownloadPolicy,
}

impl HlsDownloadConfig {
    #[must_use]
    pub const fn new(
        plan: MediaDownloadPlan,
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

/// High-level execution phase of an HLS download job.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HlsDownloadPhase {
    Downloading,
    Merging,
    Converting,
    Finished,
}

/// Per-segment runtime status displayed in the UI table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SegmentStatus {
    Cached,
    Queued,
    Downloading,
    Done,
    Failed {
        status: Option<u16>,
        message: String,
    },
    Cancelled,
}

/// Non-blocking progress snapshot of a running HLS download.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HlsDownloadProgress {
    pub phase: HlsDownloadPhase,
    pub total_segments: usize,
    pub completed_segments: usize,
    pub reused_segments: usize,
    pub downloaded_segments: usize,
    pub downloaded_bytes: u64,
    pub cancelled: bool,
    pub segment_statuses: Vec<SegmentStatus>,
}

/// Summary of a successfully published media file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HlsDownloadSummary {
    pub path: PathBuf,
    pub total_bytes: u64,
    pub total_segments: usize,
    pub reused_segments: usize,
    pub downloaded_segments: usize,
}

/// Reason an HLS download failed before producing a complete media file.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum HlsDownloadError {
    #[error("{0}")]
    NotReady(HlsBlockedReason),
    #[error("HTTP {status} {reason} on segment #{segment_number} ({segment_name})")]
    HttpStatus {
        segment_index: usize,
        segment_number: usize,
        segment_name: String,
        segment_url: String,
        status: u16,
        reason: String,
    },
    #[error("Too many redirects on segment #{segment_number} ({segment_name})")]
    TooManyRedirects {
        segment_index: usize,
        segment_number: usize,
        segment_name: String,
    },
    #[error("Invalid redirect on segment #{segment_number} ({segment_name}): {detail}")]
    InvalidRedirect {
        segment_index: usize,
        segment_number: usize,
        segment_name: String,
        detail: String,
    },
    #[error("Network error on segment #{segment_number} ({segment_name}): {detail}")]
    Network {
        segment_index: usize,
        segment_number: usize,
        segment_name: String,
        detail: String,
    },
    #[error("Decoding failed on segment #{segment_number} ({segment_name}): {detail}")]
    Decode {
        segment_index: usize,
        segment_number: usize,
        segment_name: String,
        detail: String,
    },
    #[error("Cached segment #{segment_number} ({segment_name}) could not be read: {detail}")]
    CacheRead {
        segment_index: usize,
        segment_number: usize,
        segment_name: String,
        detail: String,
    },
    #[error(
        "Segment #{segment_number} ({segment_name}) is not MPEG-TS: no 0x47 sync pattern found"
    )]
    NotMpegTs {
        segment_index: usize,
        segment_number: usize,
        segment_name: String,
    },
    #[error("MP4 conversion failed (FFmpeg): {0}")]
    Conversion(String),
    #[error("Invalid fMP4 segment ({0})")]
    InvalidFmp4(String),
    #[error("TLS setup failed: {0}")]
    TlsSetup(String),
    #[error("File write failed: {0}")]
    Io(String),
}

/// Final outcome of an HLS download job.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HlsDownloadOutcome {
    Completed(HlsDownloadSummary),
    Cancelled,
    Failed(HlsDownloadError),
}
