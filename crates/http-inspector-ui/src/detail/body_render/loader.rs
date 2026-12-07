//! Background reading and formatting of full bodies from session storage.

use std::sync::Arc;

use eframe::egui;
use http_inspector_app::analysis::search::Query;
use http_inspector_app::content::format::ViewMode;
use http_inspector_app::content::view::{self, VIEW_BODY_LIMIT_BYTES, ViewBodyInput};
use http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES;
use http_inspector_app::exchange::{
    BodyLifecycle, BodySide, BodySnapshot, Exchange, MediaType, RecordId,
};
use http_inspector_app::storage::{Storage, ViewRead};

use crate::detail::body_cache::{
    BodyCoverage, CachedTree, Capture, PreparedBody, coverage_from_view, prepare_view,
};
use crate::detail::body_render::view_cache::RenderStyle;
use crate::dialogs::background_task::{BackgroundTask, TaskPoll};
use crate::i18n::{self, Language, domain};

/// Inputs for displaying one side's text body from an [`Exchange`] and [`Storage`].
pub(in crate::detail) struct ExchangeBody<'a> {
    pub(in crate::detail) record: &'a Exchange,
    pub(in crate::detail) side: BodySide,
    pub(in crate::detail) snapshot: &'a BodySnapshot,
    pub(in crate::detail) encodings: &'a [&'a str],
    pub(in crate::detail) media_type: Option<&'a MediaType>,
    pub(in crate::detail) storage: &'a Storage,
    pub(in crate::detail) search: Option<&'a Query>,
}

/// Reports whether `body` should be read and formatted on a background thread.
///
/// Streaming bodies stay on the in-memory preview until their lifecycle settles
/// (`Complete`, `Interrupted`, or `Cancelled`). Small complete uncompressed
/// bodies are already wholly in memory and need neither disk I/O nor
/// decompression.
pub(super) fn needs_background_load(body: &ExchangeBody<'_>) -> bool {
    if body.snapshot.lifecycle() == BodyLifecycle::Streaming {
        return false;
    }
    let small_complete_unencoded = body.snapshot.is_complete()
        && body.encodings.is_empty()
        && body.snapshot.bytes().len() <= BODY_PREVIEW_BYTES;
    !small_complete_unencoded
}

/// Identifies one body's stored bytes and lifecycle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LoadKey {
    pub(super) record: RecordId,
    pub(super) side: BodySide,
    pub(super) lifecycle: BodyLifecycle,
    pub(super) observed_bytes: u64,
}

impl LoadKey {
    fn of(body: &ExchangeBody<'_>) -> Self {
        Self {
            record: body.record.id(),
            side: body.side,
            lifecycle: body.snapshot.lifecycle(),
            observed_bytes: body.snapshot.observed_bytes(),
        }
    }
}

/// Identifies one background preparation (body bytes + view mode + language).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PrepareKey {
    pub(super) load: LoadKey,
    pub(super) mode: ViewMode,
    pub(super) lang: Language,
}

/// Identifies the UI-thread layout built from a finished background preparation.
#[derive(Clone, PartialEq)]
pub(super) struct RenderKey {
    pub(super) prepare: PrepareKey,
    pub(super) search: Option<u64>,
    pub(super) style: RenderStyle,
}

/// Raw result of [`Storage::read_for_view`] kept across mode/language switches.
struct LoadedRead {
    read: ViewRead,
    fallback_bytes: Vec<u8>,
    fallback_coverage: BodyCoverage,
    encodings: Vec<String>,
    media_type: Option<MediaType>,
}

struct PreparedOutput {
    loaded: Arc<LoadedRead>,
    prepared: PreparedBody,
    tree: Option<CachedTree>,
}

#[derive(Default)]
enum LoaderState {
    #[default]
    Idle,
    Loading {
        key: PrepareKey,
        task: BackgroundTask<PreparedOutput>,
    },
    Ready {
        key: PrepareKey,
        prepared: PreparedBody,
    },
    Failed {
        key: PrepareKey,
    },
}

impl LoaderState {
    const fn key(&self) -> Option<PrepareKey> {
        match self {
            Self::Idle => None,
            Self::Loading { key, .. } | Self::Ready { key, .. } | Self::Failed { key } => {
                Some(*key)
            }
        }
    }
}

/// Outcome of polling or starting the background body loader for one frame.
pub(super) enum LoaderOutcome<'a> {
    Loading {
        reset_selection: bool,
        /// The body bytes are already read; only the view mode or language
        /// changed, so the current view can stay until the new one is ready.
        reformatting: bool,
    },
    Ready {
        key: PrepareKey,
        prepared: &'a PreparedBody,
        rendered: &'a mut Option<RenderKey>,
    },
    Fallback,
}

/// Manages background full-body reading and formatting for one body side.
#[derive(Default)]
pub(super) struct BodyLoader {
    loaded: Option<(LoadKey, Arc<LoadedRead>)>,
    tree: Option<(LoadKey, CachedTree)>,
    state: LoaderState,
    pub(super) rendered: Option<RenderKey>,
    #[cfg(test)]
    pub(super) limit_override: Option<usize>,
    #[cfg(test)]
    pub(super) loads_started: u64,
}

impl BodyLoader {
    /// Reports whether a background preparation is still running.
    #[cfg(test)]
    pub(super) const fn is_pending(&self) -> bool {
        matches!(self.state, LoaderState::Loading { .. })
    }

    pub(super) fn clear(&mut self) {
        self.loaded = None;
        self.tree = None;
        self.state = LoaderState::Idle;
        self.rendered = None;
    }

    /// Polls an active background load or starts a new one when inputs change.
    ///
    /// Dropping a previous `Loading` state discards any in-flight worker result
    /// for a prior selection, lifecycle, mode, or language.
    pub(super) fn poll_or_start(
        &mut self,
        ctx: &egui::Context,
        body: &ExchangeBody<'_>,
        mode: ViewMode,
        lang: Language,
    ) -> LoaderOutcome<'_> {
        let load = LoadKey::of(body);
        let key = PrepareKey { load, mode, lang };
        #[cfg(test)]
        let limit = self.limit_override.unwrap_or(VIEW_BODY_LIMIT_BYTES);
        #[cfg(not(test))]
        let limit = VIEW_BODY_LIMIT_BYTES;
        if self.state.key() != Some(key) {
            return self.start(ctx, body, key, limit);
        }

        if let LoaderState::Loading { task, .. } = &self.state {
            match task.poll() {
                TaskPoll::Pending => {
                    return LoaderOutcome::Loading {
                        reset_selection: false,
                        reformatting: self
                            .loaded
                            .as_ref()
                            .is_some_and(|(cached, _)| *cached == load),
                    };
                }
                TaskPoll::Ready(Ok(output)) => {
                    self.loaded = Some((load, output.loaded));
                    if let Some(tree) = output.tree {
                        self.tree = Some((load, tree));
                    }
                    self.rendered = None;
                    self.state = LoaderState::Ready {
                        key,
                        prepared: output.prepared,
                    };
                }
                TaskPoll::Ready(Err(_)) | TaskPoll::Disconnected => {
                    self.rendered = None;
                    self.state = LoaderState::Failed { key };
                }
            }
        }

        match &self.state {
            LoaderState::Ready { key, prepared } => LoaderOutcome::Ready {
                key: *key,
                prepared,
                rendered: &mut self.rendered,
            },
            LoaderState::Failed { .. } => LoaderOutcome::Fallback,
            LoaderState::Idle | LoaderState::Loading { .. } => LoaderOutcome::Loading {
                reset_selection: false,
                reformatting: false,
            },
        }
    }

    /// Starts preparing `key`, reusing the bytes already read for the same
    /// body and the tree already parsed from them.
    fn start(
        &mut self,
        ctx: &egui::Context,
        body: &ExchangeBody<'_>,
        key: PrepareKey,
        limit: usize,
    ) -> LoaderOutcome<'_> {
        let load = key.load;
        let mode = key.mode;
        let reset_selection = self.state.key().is_some_and(|prev| {
            prev.load.record != key.load.record
                || prev.mode != key.mode
                || prev.load.lifecycle != key.load.lifecycle
        });
        if self
            .loaded
            .as_ref()
            .is_some_and(|(cached, _)| *cached != load)
        {
            self.loaded = None;
            self.tree = None;
        }
        self.rendered = None;
        let existing_loaded = self
            .loaded
            .as_ref()
            .filter(|(cached, _)| *cached == load)
            .map(|(_, loaded)| Arc::clone(loaded));
        let cached_tree = (mode == ViewMode::Tree)
            .then(|| {
                self.tree
                    .as_ref()
                    .filter(|(cached, _)| *cached == load)
                    .map(|(_, tree)| tree.clone())
            })
            .flatten();
        #[cfg(test)]
        if existing_loaded.is_none() {
            self.loads_started += 1;
        }
        let reformatting = existing_loaded.is_some();
        let task = start_task(ctx, body, key, limit, existing_loaded, cached_tree);
        self.state = LoaderState::Loading { key, task };
        LoaderOutcome::Loading {
            reset_selection,
            reformatting,
        }
    }
}

fn start_task(
    ctx: &egui::Context,
    body: &ExchangeBody<'_>,
    key: PrepareKey,
    limit: usize,
    existing_loaded: Option<Arc<LoadedRead>>,
    cached_tree: Option<CachedTree>,
) -> BackgroundTask<PreparedOutput> {
    let exchange = body.record.clone();
    let side = body.side;
    let storage = body.storage.clone();
    let fallback_bytes = body.snapshot.bytes().to_vec();
    let fallback_coverage = BodyCoverage::from(Capture::of(body.snapshot));
    let encodings: Vec<String> = body.encodings.iter().map(|&enc| enc.to_owned()).collect();
    let media_type = body.media_type.cloned();

    BackgroundTask::start("body-view", ctx, move || {
        let loaded = existing_loaded.unwrap_or_else(|| {
            let read = if !storage.is_available() && !fallback_coverage.is_whole() {
                ViewRead::Unavailable
            } else {
                storage.read_for_view(&exchange, side, limit)
            };
            Arc::new(LoadedRead {
                read,
                fallback_bytes,
                fallback_coverage,
                encodings,
                media_type,
            })
        });
        let (prepared, tree) = prepare_loaded(&loaded, key.mode, key.lang, cached_tree, limit);
        Ok(PreparedOutput {
            loaded,
            prepared,
            tree,
        })
    })
}

fn prepare_loaded(
    loaded: &LoadedRead,
    mode: ViewMode,
    lang: Language,
    cached_tree: Option<CachedTree>,
    limit: usize,
) -> (PreparedBody, Option<CachedTree>) {
    match &loaded.read {
        ViewRead::Bytes { bytes, coverage } => {
            let input = ViewBodyInput {
                bytes,
                // `Storage::read_for_view` already removed Content-Encoding.
                encodings: &[],
                media_type: loaded.media_type.as_ref(),
                coverage: coverage_from_view(*coverage, limit),
                limit,
            };
            prepare_view(&input, mode, false, lang, cached_tree)
        }
        ViewRead::DecodeFailed => (decode_failed_body(loaded, lang, limit), cached_tree),
        ViewRead::Unavailable | ViewRead::NotFound => {
            let enc_refs: Vec<&str> = loaded.encodings.iter().map(String::as_str).collect();
            let input = ViewBodyInput {
                bytes: &loaded.fallback_bytes,
                encodings: &enc_refs,
                media_type: loaded.media_type.as_ref(),
                coverage: loaded.fallback_coverage.clone(),
                limit,
            };
            prepare_view(&input, mode, false, lang, cached_tree)
        }
    }
}

/// Produces a localized error message when [`Storage::read_for_view`] returns
/// [`ViewRead::DecodeFailed`].
fn decode_failed_body(loaded: &LoadedRead, lang: Language, limit: usize) -> PreparedBody {
    let enc_refs: Vec<&str> = loaded.encodings.iter().map(String::as_str).collect();
    // Validate encoding tokens (unsupported / too many layers) or get the exact
    // decompression error when the in-memory preview holds the whole body.
    let probe_bytes = if loaded.fallback_coverage.is_whole() {
        loaded.fallback_bytes.as_slice()
    } else {
        &[]
    };
    let probe = ViewBodyInput {
        bytes: probe_bytes,
        encodings: &enc_refs,
        media_type: loaded.media_type.as_ref(),
        coverage: loaded.fallback_coverage.clone(),
        limit,
    };
    if let Err(message) = view::decode_body_for_view(&probe) {
        return PreparedBody::Unavailable(domain::localize_content_notice(lang, &message));
    }
    PreparedBody::Unavailable(i18n::detail::body_decode_failed(lang, &loaded.encodings))
}
