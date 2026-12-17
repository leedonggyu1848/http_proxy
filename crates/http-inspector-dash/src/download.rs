//! Downloading a planned static DASH selection and muxing it into one MP4.
//!
//! Captured resources are reused; missing ones are fetched through the HLS
//! crate's narrow transport (no captured headers, manual credentials only on
//! the approved manifest origin). Each track is assembled and checked in a
//! private job directory, then `ffmpeg` muxes local files only and the result
//! is published under a new name without overwriting anything.

mod assemble;
mod handle;
mod mux;
mod progress;
mod segments;
mod types;

pub use handle::{DashDownloadHandle, start_dash_download, start_dash_download_with_manual};
pub use types::{
    DashDownloadConfig, DashDownloadError, DashDownloadOutcome, DashDownloadPhase,
    DashDownloadProgress, DashDownloadSummary, DashResource, DashStartError, DashTrackProgress,
};

#[cfg(test)]
mod tests;
