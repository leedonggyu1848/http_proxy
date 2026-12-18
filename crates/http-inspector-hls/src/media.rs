//! Download settings, progress and media checks shared by HLS and DASH.

use std::net::SocketAddr;
use std::path::PathBuf;

use http_inspector_store::BodyStore;

use crate::Origin;
use crate::transport::DownloadPolicy;

mod boxes;
mod worker;

pub use crate::download::{FfmpegError, TsSyncWriter, copy_cached_segment, run_ffmpeg};
pub use crate::pause::PauseGate;
pub use boxes::{valid_fmp4, valid_whole_fmp4};
pub use worker::{DownloadControl, DownloadNotify, DownloadWorker, FetchFailure};

const DEFAULT_MAX_CONCURRENCY: usize = 4;

/// Parameters required to start a media download, without credentials.
#[derive(Clone, Debug)]
pub struct DownloadConfig<P> {
    pub plan: P,
    pub output_directory: PathBuf,
    pub body_store: Option<BodyStore>,
    pub additional_upstream_root: Option<PathBuf>,
    pub proxy_addr: Option<SocketAddr>,
    /// Parallel fetches per job, clamped to 1..=8.
    pub max_concurrency: usize,
    policy: DownloadPolicy,
}

impl<P> DownloadConfig<P> {
    #[must_use]
    pub const fn new(plan: P, output_directory: PathBuf, body_store: Option<BodyStore>) -> Self {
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

    /// The policy also applies to redirects and local file writes.
    #[must_use]
    pub const fn policy(&self) -> &DownloadPolicy {
        &self.policy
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

/// Aggregate progress without the per-segment table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DownloadTotals {
    pub completed: usize,
    pub reused: usize,
    pub downloaded_bytes: u64,
}
