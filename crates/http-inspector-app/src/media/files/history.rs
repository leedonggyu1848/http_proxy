//! Keep a bounded record of successful saves in this capture. The key includes
//! the full query but retains neither signed URLs nor request headers.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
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

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let info = path.symlink_metadata().ok()?;
    info.is_file()
        .then_some((info.len(), info.modified().ok()?))
}

#[derive(Clone, Default)]
pub(in crate::media) struct FileHistory(Arc<Mutex<VecDeque<Published>>>);

impl FileHistory {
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
        let mut published = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Never wait for a paused transfer while holding the publication lock.
        if state.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Err(io::Error::other("cancelled"));
        }
        if published.iter().rev().any(|prior| {
            prior.resource == resource
                && prior.digest == digest
                && prior.name == plan.name
                && stamp(&prior.path) == Some(prior.stamp)
        }) {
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
