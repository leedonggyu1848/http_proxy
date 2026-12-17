//! Network and free-space limits shared by automatic HLS and DASH jobs.

use std::collections::HashSet;
use std::fmt;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use http_inspector_store::BODY_STORE_MIN_FREE_BYTES;

use crate::Origin;

/// Default manual downloads keep their existing header and origin policy.
#[derive(Clone, Default)]
pub struct DownloadPolicy {
    origins: Option<Arc<HashSet<Origin>>>,
}

impl fmt::Debug for DownloadPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DownloadPolicy")
            .field("automatic", &self.is_automatic())
            .finish()
    }
}

impl DownloadPolicy {
    /// Creates the default policy for manually initiated jobs.
    #[must_use]
    pub const fn manual() -> Self {
        Self { origins: None }
    }

    /// Locks every request in the job to the observed origins. Empty means offline.
    #[must_use]
    pub fn automatic(origins: Vec<Origin>) -> Self {
        Self {
            origins: Some(Arc::new(origins.into_iter().collect())),
        }
    }

    pub(super) const fn is_automatic(&self) -> bool {
        self.origins.is_some()
    }

    pub(super) fn permits(&self, origin: &Origin) -> bool {
        self.origins
            .as_ref()
            .is_none_or(|allowed| allowed.contains(origin))
    }

    /// Automatic jobs use the same disk reserve as the capture store.
    pub fn check_space(&self, directory: &Path, needed: u64) -> io::Result<()> {
        if self.is_automatic()
            && fs2::available_space(directory)?.saturating_sub(needed) < BODY_STORE_MIN_FREE_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "insufficient free space for automatic download",
            ));
        }
        Ok(())
    }

    /// Checks available space before writing, including during decompression.
    pub fn writer<'a, W: Write + 'a>(&'a self, directory: &'a Path, inner: W) -> impl Write + 'a {
        SpaceWriter {
            policy: self,
            directory,
            inner,
            remaining: 0,
        }
    }
}

struct SpaceWriter<'a, W> {
    policy: &'a DownloadPolicy,
    directory: &'a Path,
    inner: W,
    remaining: u64,
}

impl<W: Write> Write for SpaceWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Check in 1 MiB increments so parallel jobs notice each other's writes
        // without a filesystem query for each incoming frame.
        let needed = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if self.remaining < needed {
            let budget = needed.max(1024 * 1024);
            self.policy.check_space(self.directory, budget)?;
            self.remaining = budget;
        }
        let written = self.inner.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_reserve_is_automatic_only() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        DownloadPolicy::default().check_space(dir.path(), u64::MAX)?;
        assert_eq!(
            DownloadPolicy::automatic(vec![])
                .check_space(dir.path(), u64::MAX)
                .err()
                .map(|error| error.kind()),
            Some(io::ErrorKind::StorageFull)
        );
        Ok(())
    }
}
