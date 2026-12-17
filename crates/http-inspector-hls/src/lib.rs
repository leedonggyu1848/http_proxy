//! HLS playlist inspection, Chrome segment gating, and MPEG-TS and fMP4 downloading.

#![forbid(unsafe_code)]

mod download;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod fetch;
mod headers;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod manual;
mod pause;
mod plan;
mod playlist;
mod policy;
pub mod transport;
mod url;

/// Media checks, cached-body copying, and the `ffmpeg` runner shared with other
/// streaming formats.
pub mod media {
    pub use super::download::{
        FfmpegError, TsSyncWriter, copy_cached_segment, run_ffmpeg, valid_fmp4,
    };
    pub use super::pause::PauseGate;

    /// Aggregate progress for a background job without its per-segment table.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct DownloadTotals {
        pub completed: usize,
        pub reused: usize,
        pub downloaded_bytes: u64,
    }
}

pub use download::{
    HlsDownloadConfig, HlsDownloadError, HlsDownloadHandle, HlsDownloadOutcome, HlsDownloadPhase,
    HlsDownloadProgress, HlsDownloadSummary, SegmentStatus, start_hls_download,
    start_hls_download_with_manual,
};
pub use headers::{SafeRequestHeaders, is_chrome_request, is_chrome_user_agent};
pub use manual::{ManualCredentials, ManualCredentialsError, ManualStartError};
pub use plan::{
    CachedSegment, HlsBlockedReason, HlsInspectError, HlsSessionPlan, HlsVariantEntry,
    MediaDownloadPlan, ReferenceRequest, SegmentPlan, SegmentSource, VariantMediaState,
    inspect_hls_session, is_hls_playlist_record,
};
pub use playlist::{
    MAX_PLAYLIST_BYTES, MasterPlaylist, MediaPlaylist, MediaSegment, Playlist, PlaylistParseError,
    UnsupportedHlsFeature, VariantStream, parse_playlist,
};
pub use url::{HlsUrl, HlsUrlError, HttpScheme, Origin};
