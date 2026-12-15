//! Concurrent HLS segment downloader, cache reuser, and playlist-order `.ts` merger.

mod handle;
mod merge;
mod mp4;
mod progress;
mod segments;
mod types;

pub use handle::{HlsDownloadHandle, start_hls_download};
pub use types::{
    HlsDownloadConfig, HlsDownloadError, HlsDownloadOutcome, HlsDownloadPhase, HlsDownloadProgress,
    HlsDownloadSummary, SegmentStatus,
};
