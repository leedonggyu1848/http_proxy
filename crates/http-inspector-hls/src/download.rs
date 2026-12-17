//! Concurrent HLS segment downloader, cache reuser, and playlist-order media merger.

mod handle;
mod merge;
mod mp4;
mod progress;
mod segments;
mod types;

pub use handle::{HlsDownloadHandle, start_hls_download, start_hls_download_with_manual};
pub use merge::{TsSyncWriter, copy_cached_segment, valid_fmp4};
pub use mp4::{FfmpegError, run_ffmpeg};
pub use types::{
    HlsDownloadConfig, HlsDownloadError, HlsDownloadOutcome, HlsDownloadPhase, HlsDownloadProgress,
    HlsDownloadSummary, SegmentStatus,
};
