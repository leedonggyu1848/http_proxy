//! Background loader for full as-received hexadecimal body views.
//!
//! Kept isolated from `detail/body_render/loader.rs` so the Hex view owns its
//! as-received read path, lifecycle rules, and buffer lifetime independently.

use eframe::egui;
#[cfg(test)]
use http_inspector_app::content::hex::HEX_BYTES_PER_LINE;
use http_inspector_app::content::view::{BodyCoverage, VIEW_BODY_LIMIT_BYTES};
use http_inspector_app::exchange::{BodyLifecycle, BodySide, BodySnapshot, Exchange, RecordId};
use http_inspector_app::storage::{Storage, ViewCoverage, ViewRead};

use crate::dialogs::background_task::{BackgroundTask, TaskPoll};
use crate::i18n::{Language, domain};

/// Inputs for displaying one body as raw as-received hexadecimal rows.
pub(in crate::detail) struct HexBody<'a> {
    pub(in crate::detail) record: &'a Exchange,
    pub(in crate::detail) side: BodySide,
    pub(in crate::detail) snapshot: &'a BodySnapshot,
    pub(in crate::detail) storage: &'a Storage,
    /// Whether the body still carries `Content-Encoding` layers.
    pub(in crate::detail) encoded: bool,
}

/// Resolved slice and metadata ready for virtualized Hex rendering.
pub(super) struct HexViewData<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) loading: bool,
    pub(super) coverage: BodyCoverage,
    pub(super) encoded: bool,
}

impl HexViewData<'_> {
    /// Localized coverage warning line, or `None` when the view covers the whole body.
    #[must_use]
    pub(super) fn notice(&self, lang: Language) -> Option<String> {
        self.coverage
            .notice()
            .map(|notice| domain::localize_content_notice(lang, &notice.text))
    }

    /// Number of 16-byte rows represented by [`Self::bytes`].
    #[cfg(test)]
    #[must_use]
    pub(super) const fn row_count(&self) -> usize {
        self.bytes.len().div_ceil(HEX_BYTES_PER_LINE)
    }
}

/// Identifies one body's stored bytes and lifecycle for Hex caching.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LoadKey {
    record: RecordId,
    side: BodySide,
    lifecycle: BodyLifecycle,
    observed_bytes: u64,
}

impl LoadKey {
    fn of(body: &HexBody<'_>) -> Self {
        Self {
            record: body.record.id(),
            side: body.side,
            lifecycle: body.snapshot.lifecycle(),
            observed_bytes: body.snapshot.observed_bytes(),
        }
    }
}

struct LoadedHex {
    bytes: Vec<u8>,
    coverage: BodyCoverage,
}

#[derive(Default)]
enum LoaderState {
    #[default]
    Idle,
    Loading {
        key: LoadKey,
        task: BackgroundTask<ViewRead>,
    },
    Ready {
        key: LoadKey,
        loaded: LoadedHex,
    },
    Fallback {
        key: LoadKey,
    },
}

impl LoaderState {
    const fn key(&self) -> Option<LoadKey> {
        match self {
            Self::Idle => None,
            Self::Loading { key, .. } | Self::Ready { key, .. } | Self::Fallback { key } => {
                Some(*key)
            }
        }
    }
}

/// Manages background as-received body reading for one Hex viewer slot.
///
/// Buffers up to [`VIEW_BODY_LIMIT_BYTES`] (64 MiB) are dropped on
/// [`Self::finish_frame`] as soon as the viewer is not shown for a frame.
pub(in crate::detail) struct HexLoader {
    state: LoaderState,
    shown: bool,
    /// Display limit in bytes; tests lower it.
    pub(super) limit: usize,
    #[cfg(test)]
    pub(super) loads_started: u64,
}

impl Default for HexLoader {
    fn default() -> Self {
        Self {
            state: LoaderState::Idle,
            shown: false,
            limit: VIEW_BODY_LIMIT_BYTES,
            #[cfg(test)]
            loads_started: 0,
        }
    }
}

impl HexLoader {
    /// Drops any loaded bytes and cancels any in-flight background read.
    pub(in crate::detail) fn clear(&mut self) {
        self.state = LoaderState::Idle;
        self.shown = false;
    }

    /// Releases the loaded buffer if this Hex viewer was not drawn this frame.
    pub(in crate::detail) fn finish_frame(&mut self) {
        if !std::mem::take(&mut self.shown) {
            self.state = LoaderState::Idle;
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(super) const fn holds_loaded_bytes(&self) -> bool {
        matches!(self.state, LoaderState::Ready { .. })
    }

    /// Resolves the bytes and coverage to draw for `body` on this frame.
    ///
    /// Streaming bodies stay on the in-memory preview until their lifecycle
    /// settles (`Complete`, `Interrupted`, or `Cancelled`). Complete bodies
    /// already wholly retained in memory are borrowed directly without disk I/O
    /// or copying. Larger or incomplete stored bodies are read as-received on a
    /// background thread up to [`VIEW_BODY_LIMIT_BYTES`].
    pub(super) fn resolve<'a>(
        &'a mut self,
        ctx: &egui::Context,
        body: &'a HexBody<'a>,
    ) -> HexViewData<'a> {
        self.shown = true;
        let limit = self.limit;
        let snapshot = body.snapshot;

        if snapshot.lifecycle() == BodyLifecycle::Streaming {
            self.state = LoaderState::Idle;
            return preview(body, limit, BodyCoverage::Receiving);
        }

        if snapshot.is_complete() {
            self.state = LoaderState::Idle;
            return preview(body, limit, BodyCoverage::Whole);
        }

        if !body.storage.is_available() {
            self.state = LoaderState::Idle;
            return preview(body, limit, fallback_coverage(snapshot));
        }

        let key = LoadKey::of(body);
        if self.state.key() != Some(key) {
            let exchange = body.record.clone();
            let side = body.side;
            let storage = body.storage.clone();
            #[cfg(test)]
            {
                self.loads_started += 1;
            }
            let task = BackgroundTask::start("hex-body", ctx, move || {
                Ok(storage.read_for_view_as_received(&exchange, side, limit))
            });
            self.state = LoaderState::Loading { key, task };
        }

        if let LoaderState::Loading { task, .. } = &self.state {
            match task.poll() {
                TaskPoll::Pending => {}
                TaskPoll::Ready(Ok(ViewRead::Bytes { bytes, coverage })) => {
                    self.state = LoaderState::Ready {
                        key,
                        loaded: LoadedHex {
                            bytes,
                            coverage: coverage_from_view(coverage, limit),
                        },
                    };
                }
                TaskPoll::Ready(
                    Ok(ViewRead::Unavailable | ViewRead::NotFound | ViewRead::DecodeFailed)
                    | Err(_),
                )
                | TaskPoll::Disconnected => {
                    self.state = LoaderState::Fallback { key };
                }
            }
        }

        match &self.state {
            LoaderState::Ready { loaded, .. } => HexViewData {
                bytes: &loaded.bytes,
                loading: false,
                coverage: loaded.coverage.clone(),
                encoded: body.encoded,
            },
            LoaderState::Loading { .. } => {
                let (bytes, _) = bounded_preview(snapshot.bytes(), limit, BodyCoverage::Whole);
                HexViewData {
                    bytes,
                    loading: true,
                    coverage: BodyCoverage::Whole,
                    encoded: body.encoded,
                }
            }
            LoaderState::Idle | LoaderState::Fallback { .. } => {
                preview(body, limit, fallback_coverage(snapshot))
            }
        }
    }
}

/// Maps storage [`ViewCoverage`] to [`BodyCoverage`] with the same wording
/// vocabulary as the text body view.
#[must_use]
pub(super) fn coverage_from_view(coverage: ViewCoverage, limit: usize) -> BodyCoverage {
    match coverage {
        ViewCoverage::Whole => BodyCoverage::Whole,
        ViewCoverage::Receiving => BodyCoverage::Receiving,
        ViewCoverage::Ended => BodyCoverage::Ended,
        ViewCoverage::Gap(gap) => BodyCoverage::StorePartial {
            reason: Some(domain::store_gap_notice_reason(gap).to_owned()),
        },
        ViewCoverage::TooLarge => BodyCoverage::DisplayLimit { limit },
        ViewCoverage::PreviewOnly => BodyCoverage::PreviewOnly,
    }
}

fn fallback_coverage(snapshot: &BodySnapshot) -> BodyCoverage {
    if snapshot.is_complete() {
        return BodyCoverage::Whole;
    }
    match snapshot.lifecycle() {
        BodyLifecycle::Complete => BodyCoverage::PreviewOnly,
        BodyLifecycle::Streaming => BodyCoverage::Receiving,
        BodyLifecycle::Interrupted | BodyLifecycle::Cancelled => BodyCoverage::Ended,
    }
}

/// The in-memory preview of `body`, cut at `limit`, with `base` coverage.
fn preview<'a>(body: &HexBody<'a>, limit: usize, base: BodyCoverage) -> HexViewData<'a> {
    let (bytes, coverage) = bounded_preview(body.snapshot.bytes(), limit, base);
    HexViewData {
        bytes,
        loading: false,
        coverage,
        encoded: body.encoded,
    }
}

fn bounded_preview(bytes: &[u8], limit: usize, base: BodyCoverage) -> (&[u8], BodyCoverage) {
    if let Some(prefix) = bytes.get(..limit)
        && bytes.len() > limit
    {
        return (prefix, BodyCoverage::DisplayLimit { limit });
    }
    (bytes, base)
}

#[cfg(test)]
pub(super) const fn row_count_for(bytes_len: usize) -> usize {
    bytes_len.div_ceil(HEX_BYTES_PER_LINE)
}
