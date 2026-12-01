//! Bulk body save choices, progress, and result values.

use std::io;
use std::path::{Path, PathBuf};

use http_inspector_core::recording::{
    BodyLayout, BulkSave, BulkSummary as CoreBulkSummary, SaveBody, SaveFormat,
};
use http_inspector_exchange::{BodySide, Exchange};

use super::Storage;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BulkSides {
    #[default]
    Responses,
    Requests,
    Both,
}

impl BulkSides {
    const fn sides(self) -> &'static [BodySide] {
        match self {
            Self::Responses => &[BodySide::Response],
            Self::Requests => &[BodySide::Request],
            Self::Both => &[BodySide::Request, BodySide::Response],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BulkBodyFormat {
    #[default]
    Decoded,
    AsReceived,
}

impl From<BulkBodyFormat> for SaveFormat {
    fn from(value: BulkBodyFormat) -> Self {
        match value {
            BulkBodyFormat::Decoded => Self::Decoded,
            BulkBodyFormat::AsReceived => Self::AsReceived,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BulkLayout {
    #[default]
    Flat,
    HostPath,
}

impl From<BulkLayout> for BodyLayout {
    fn from(value: BulkLayout) -> Self {
        match value {
            BulkLayout::Flat => Self::Flat,
            BulkLayout::HostPath => Self::HostPath,
        }
    }
}

/// A snapshot of the worker's progress.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BulkProgress {
    pub total: usize,
    pub done: usize,
    pub bytes: u64,
    pub cancelled: bool,
}

/// The completed save result, without a core handle in the UI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BulkSummary {
    directory: PathBuf,
    saved: usize,
    incomplete: usize,
    failed: usize,
    cancelled: bool,
}

impl From<CoreBulkSummary> for BulkSummary {
    fn from(summary: CoreBulkSummary) -> Self {
        Self {
            directory: summary.directory().to_path_buf(),
            saved: summary.saved(),
            incomplete: summary.incomplete(),
            failed: summary.failed(),
            cancelled: summary.cancelled(),
        }
    }
}

impl BulkSummary {
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    #[must_use]
    pub const fn saved(&self) -> usize {
        self.saved
    }
    #[must_use]
    pub const fn incomplete(&self) -> usize {
        self.incomplete
    }
    #[must_use]
    pub const fn failed(&self) -> usize {
        self.failed
    }
    #[must_use]
    pub const fn cancelled(&self) -> bool {
        self.cancelled
    }
}

/// Owns a running bulk save and exposes only its UI-facing state.
pub struct BulkRun(BulkSave);

impl BulkRun {
    pub(super) const fn new(run: BulkSave) -> Self {
        Self(run)
    }

    #[must_use]
    pub fn progress(&self) -> BulkProgress {
        let progress = self.0.progress();
        BulkProgress {
            total: progress.total(),
            done: progress.done(),
            bytes: progress.bytes(),
            cancelled: progress.is_cancelled(),
        }
    }

    pub fn cancel(&self) {
        self.0.cancel();
    }

    #[must_use]
    pub fn try_finish(&self) -> Option<io::Result<BulkSummary>> {
        self.0.try_finish().map(|result| result.map(Into::into))
    }
}

/// Selects the same nonempty or incomplete bodies as the former UI helper.
#[must_use]
pub(super) fn bodies_to_save(
    records: &[&Exchange],
    sides: BulkSides,
    format: BulkBodyFormat,
    storage: &Storage,
    folder: &Path,
) -> Vec<SaveBody> {
    records
        .iter()
        .flat_map(|record| sides.sides().iter().map(move |&side| (*record, side)))
        .filter(|(record, side)| {
            storage
                .body(record.id(), *side)
                .is_none_or(|stored| stored.stored_bytes() > 0 || !stored.is_complete())
        })
        .filter_map(|(record, side)| {
            SaveBody::new(record, side, format.into(), folder.to_path_buf())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_cover_the_chosen_bodies() {
        assert_eq!(BulkSides::Responses.sides(), [BodySide::Response]);
        assert_eq!(BulkSides::Requests.sides(), [BodySide::Request]);
        assert_eq!(
            BulkSides::Both.sides(),
            [BodySide::Request, BodySide::Response]
        );
    }
}
