//! Prepares captured text for display and checks which body changes need a rebuild.

use std::sync::Arc;

use http_inspector_app::analysis::search::Query;
use http_inspector_app::content::format::{
    BodyFormat, FormatError, Notice, Styled, ViewMode,
    tree::{self, TreeModel},
};
use http_inspector_app::content::view::{self, ViewBodyInput};
#[cfg(test)]
use http_inspector_app::exchange::BodySide;
use http_inspector_app::exchange::MediaType;
use http_inspector_app::storage::ViewCoverage;

use crate::i18n::{Language, domain};

/// How much of a body the retained preview bytes cover; shared with the command line.
pub(super) use http_inspector_app::content::view::BodyCapture as Capture;
/// How much of a body a view covers, including full-body store and display-limit states.
pub(super) use http_inspector_app::content::view::BodyCoverage;

/// Cached parsed tree or the parse error that fell back to Pretty.
pub(super) type CachedTree = Result<Arc<TreeModel>, Arc<FormatError>>;

/// Pre-virtualization render cap for the non-virtualized `TextEdit` body view.
///
/// Until line virtualization lands, `TextEdit::multiline` builds one full
/// galley and one AccessKit node per row; capping text-view reads at 512 KiB
/// keeps frame time under ~15 ms (even with AT-SPI enabled) and prevents
/// multi-megabyte bodies from stalling or exhausting memory.
pub(super) const RENDER_BODY_LIMIT_BYTES: usize = 512 * 1024;

/// Maximum decoded text size formatted as Pretty or parsed into a Tree.
///
/// Above 256 KiB, Pretty/Tree formatting is skipped and the body is shown as
/// Raw text so minified JSON/JS/CSS payloads do not expand into hundreds of
/// thousands of highlighted layout sections before line virtualization lands.
pub(super) const FORMAT_BODY_LIMIT_BYTES: usize = 256 * 1024;

/// Maps a storage [`ViewCoverage`] into the content crate's [`BodyCoverage`].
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

/// Decodes and prepares `input` for `mode`, localizing all notices for `lang`.
///
/// Reuses `cached_tree` when `mode == ViewMode::Tree`; returns the prepared
/// content alongside any newly parsed or reused tree entry so callers can
/// cache it across view-mode switches.
pub(super) fn prepare_view(
    input: &ViewBodyInput<'_>,
    mode: ViewMode,
    has_search: bool,
    lang: Language,
    cached_tree: Option<CachedTree>,
) -> (PreparedBody, Option<CachedTree>) {
    let mut decoded = match view::decode_body_for_view(input) {
        Ok(decoded) => decoded,
        Err(message) => {
            return (
                PreparedBody::Unavailable(domain::localize_content_notice(lang, &message)),
                cached_tree,
            );
        }
    };
    for notice in &mut decoded.notices {
        notice.text = domain::localize_content_notice(lang, &notice.text);
    }
    if decoded.text.len() > FORMAT_BODY_LIMIT_BYTES && mode != ViewMode::Raw {
        if mode == ViewMode::Tree || decoded.format != BodyFormat::Text {
            decoded
                .notices
                .push(Notice::info(crate::i18n::detail::raw_fallback_too_large(
                    lang,
                    FORMAT_BODY_LIMIT_BYTES,
                )));
        }
        return (prepare_text_view(decoded, ViewMode::Raw, lang), cached_tree);
    }
    let mut tree_out = cached_tree;
    if mode == ViewMode::Tree {
        if tree_out.is_none() {
            tree_out = tree::build(decoded.format, &decoded.text)
                .map(|result| result.map(Arc::new).map_err(Arc::new));
        }
        match tree_out.as_ref() {
            Some(Ok(model)) => {
                let mut notices = decoded.notices;
                notices.extend(
                    model
                        .incomplete
                        .as_deref()
                        .map(|msg| Notice::warning(domain::localize_content_notice(lang, msg))),
                );
                if has_search {
                    notices.push(Notice::info(lang.detail().search_matches_in_text_views));
                }
                return (
                    PreparedBody::Tree {
                        format: decoded.format,
                        notices,
                        model: Arc::clone(model),
                    },
                    tree_out,
                );
            }
            Some(Err(reason)) => {
                decoded
                    .notices
                    .push(crate::i18n::detail::tree_fallback_error(
                        lang,
                        decoded.format,
                        reason,
                    ));
            }
            None => {
                decoded
                    .notices
                    .push(crate::i18n::detail::tree_fallback_unsupported(
                        lang,
                        decoded.format,
                    ));
            }
        }
    }
    (prepare_text_view(decoded, mode, lang), tree_out)
}

fn prepare_text_view(decoded: view::DecodedBody, mode: ViewMode, lang: Language) -> PreparedBody {
    let prefix_len = decoded.notices.len();
    let mut shown = view::text_view(decoded, mode);
    for notice in shown.notices.iter_mut().skip(prefix_len) {
        notice.text = domain::localize_content_notice(lang, &notice.text);
    }
    PreparedBody::Text {
        format: shown.format,
        notices: shown.notices,
        styled: shown.styled,
    }
}

/// A body to prepare synchronously for display.
pub(super) struct BodySource<'a> {
    /// [`http_inspector_app::exchange::RecordId::value`] of the exchange the body belongs to.
    pub(super) record: u64,
    #[cfg(test)]
    pub(super) side: BodySide,
    pub(super) bytes: &'a [u8],
    pub(super) encodings: &'a [&'a str],
    pub(super) media_type: Option<&'a MediaType>,
    /// How much of the body `bytes` cover.
    pub(super) coverage: BodyCoverage,
    /// Maximum number of decoded bytes to keep in the view.
    pub(super) limit: usize,
    /// The search whose matches are marked, when it covers this body.
    pub(super) search: Option<&'a Query>,
}

impl BodySource<'_> {
    pub(super) fn view_input(&self) -> ViewBodyInput<'_> {
        ViewBodyInput {
            bytes: self.bytes,
            encodings: self.encodings,
            media_type: self.media_type,
            coverage: self.coverage.clone(),
            limit: self.limit,
        }
    }
}

/// Identifies one record's body bytes, coverage, and view limit.
#[derive(Clone, PartialEq, Eq)]
struct BodyKey {
    record: u64,
    retained: usize,
    coverage: BodyCoverage,
    limit: usize,
}

#[derive(PartialEq, Eq)]
struct Key {
    body: BodyKey,
    mode: ViewMode,
    search: Option<u64>,
    lang: Language,
}

pub(super) enum PreparedBody {
    Unavailable(String),
    Tree {
        format: BodyFormat,
        notices: Vec<Notice>,
        model: Arc<TreeModel>,
    },
    Text {
        format: BodyFormat,
        notices: Vec<Notice>,
        styled: Styled,
    },
}

pub(super) struct BodyUpdate {
    pub(super) content: PreparedBody,
    pub(super) reset_selection: bool,
}

struct TreeEntry {
    key: BodyKey,
    model: CachedTree,
}

/// Tracks the last rendered view of one body side. The renderer supplies
/// its style key, so style changes follow the same invalidation rule.
pub(super) struct BodyCache<S> {
    shown: Option<(Key, S)>,
    tree: Option<TreeEntry>,
    #[cfg(test)]
    pub(super) builds: u64,
    #[cfg(test)]
    pub(super) tree_builds: u64,
}

impl<S> Default for BodyCache<S> {
    fn default() -> Self {
        Self {
            shown: None,
            tree: None,
            #[cfg(test)]
            builds: 0,
            #[cfg(test)]
            tree_builds: 0,
        }
    }
}

impl<S: Clone + PartialEq> BodyCache<S> {
    pub(super) fn clear(&mut self) {
        self.shown = None;
        self.tree = None;
    }

    pub(super) fn update(
        &mut self,
        source: &BodySource<'_>,
        mode: ViewMode,
        style: &S,
        lang: Language,
    ) -> Option<BodyUpdate> {
        let key = Key {
            body: BodyKey {
                record: source.record,
                retained: source.bytes.len(),
                coverage: source.coverage.clone(),
                limit: source.limit,
            },
            mode,
            search: source.search.map(|query| query.generation),
            lang,
        };
        if self
            .shown
            .as_ref()
            .is_some_and(|(cached, cached_style)| *cached == key && cached_style == style)
        {
            return None;
        }
        let reset_selection = self.shown.as_ref().is_some_and(|(cached, _)| {
            cached.body.record != key.body.record || cached.mode != key.mode
        });
        #[cfg(test)]
        {
            self.builds += 1;
        }
        let content = self.prepare(source, key.body.clone(), mode, lang);
        self.shown = Some((key, style.clone()));
        Some(BodyUpdate {
            content,
            reset_selection,
        })
    }

    fn prepare(
        &mut self,
        source: &BodySource<'_>,
        key: BodyKey,
        mode: ViewMode,
        lang: Language,
    ) -> PreparedBody {
        // A style, view mode or search change leaves the parsed tree reusable.
        let cached_tree = (mode == ViewMode::Tree)
            .then(|| {
                self.tree
                    .as_ref()
                    .filter(|entry| entry.key == key)
                    .map(|entry| entry.model.clone())
            })
            .flatten();
        let had_cached_tree = cached_tree.is_some();
        let input = source.view_input();
        let (prepared, built_tree) =
            prepare_view(&input, mode, source.search.is_some(), lang, cached_tree);
        if mode == ViewMode::Tree
            && !had_cached_tree
            && let Some(model) = built_tree
        {
            #[cfg(test)]
            {
                self.tree_builds += 1;
            }
            self.tree = Some(TreeEntry { key, model });
        }
        prepared
    }
}

#[cfg(test)]
pub(super) mod fixtures {
    use super::*;
    use http_inspector_app::content::view::VIEW_BODY_LIMIT_BYTES;

    pub(in crate::detail) fn partial_capture() -> Notice {
        Notice::warning("Showing the first 8 KiB captured")
    }

    /// Parses a test media type that lives for the whole test run.
    pub(in crate::detail) fn media(value: &str) -> Option<&'static MediaType> {
        MediaType::parse(value).map(|media_type| &*Box::leak(Box::new(media_type)))
    }

    pub(in crate::detail) fn source(record: u64, bytes: &[u8]) -> BodySource<'_> {
        BodySource {
            record,
            side: BodySide::Response,
            bytes,
            encodings: &[],
            media_type: media("application/json"),
            coverage: BodyCoverage::Whole,
            limit: VIEW_BODY_LIMIT_BYTES,
            search: None,
        }
    }
}

#[cfg(test)]
mod tests;
