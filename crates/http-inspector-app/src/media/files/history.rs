//! Keep a bounded record of successful saves in this capture. The key includes
//! the full query but retains neither signed URLs nor request headers.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use http_inspector_exchange::SessionId;
use http_inspector_hls::HlsUrl;
use http_inspector_store::body_store::persist_unique_file;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::{FilePlan, State};
use crate::session::MAX_RECORDS;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(in crate::media) struct Resource(SessionId, [u8; 32]);

impl Resource {
    pub(in crate::media) fn new(session: SessionId, url: &HlsUrl) -> Self {
        Self(session, Sha256::digest(url.as_str()).into())
    }
}

struct Published {
    resource: Resource,
    name: String,
    digest: [u8; 32],
    path: PathBuf,
    stamp: (u64, SystemTime),
}

impl Published {
    fn matches(&self, plan: &FilePlan, directory: &Path) -> bool {
        Some(self.resource) == plan.resource
            && self.name == plan.name
            && self.path.parent() == Some(directory)
    }

    fn unchanged(&self, digest: &[u8; 32]) -> bool {
        &self.digest == digest && stamp(&self.path) == Some(self.stamp)
    }
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let info = path.symlink_metadata().ok()?;
    info.is_file()
        .then_some((info.len(), info.modified().ok()?))
}

#[derive(Clone, Default)]
pub(in crate::media) struct FileHistory(Arc<Mutex<VecDeque<Published>>>);

impl FileHistory {
    fn published(&self) -> MutexGuard<'_, VecDeque<Published>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    // Common GETs (including retained image bodies) can skip the temporary
    // file entirely. For encoded or disk-backed bodies, hash while decoding.
    pub(super) fn repeated_preview(&self, plan: &FilePlan, directory: &Path) -> bool {
        if plan.resource.is_none()
            || !plan.encodings.is_empty()
            || !self.published().iter().rev().any(|prior| {
                prior.matches(plan, directory) && prior.stamp.0 == plan.body.observed_bytes()
            })
        {
            return false;
        }
        let Some(body) = plan
            .body
            .snapshot()
            .filter(http_inspector_exchange::BodySnapshot::is_complete)
        else {
            return false;
        };
        let digest = Sha256::digest(body.bytes()).into();
        self.published()
            .iter()
            .rev()
            .any(|prior| prior.matches(plan, directory) && prior.unchanged(&digest))
    }

    // Concurrent copies run independently. Serialize only the final decision
    // and publication so a failed or cancelled writer cannot claim a file.
    pub(super) fn publish(
        &self,
        plan: &FilePlan,
        file: NamedTempFile,
        directory: &Path,
        digest: [u8; 32],
        state: &State,
    ) -> io::Result<Option<PathBuf>> {
        let Some(resource) = plan.resource else {
            return persist_unique_file(file, directory, &plan.name).map(Some);
        };
        let mut published = self.published();
        // Never wait for a paused transfer while holding the publication lock.
        if state.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Err(io::Error::other("cancelled"));
        }
        if published
            .iter()
            .rev()
            .any(|prior| prior.matches(plan, directory) && prior.unchanged(&digest))
        {
            return Ok(None);
        }
        let path = persist_unique_file(file, directory, &plan.name)?;
        if let Some(stamp) = stamp(&path) {
            if published.len() >= MAX_RECORDS {
                published.pop_front();
            }
            published.push_back(Published {
                resource,
                name: plan.name.clone(),
                digest,
                path: path.clone(),
                stamp,
            });
        }
        drop(published);
        Ok(Some(path))
    }
}
