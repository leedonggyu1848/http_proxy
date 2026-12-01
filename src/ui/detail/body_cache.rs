//! Prepares captured text for display and checks which body changes need a rebuild.

use http_inspector_app::analysis::search::Query;
use http_inspector_app::content::format::{
    BodyFormat, FormatError, Notice, Styled, ViewMode,
    tree::{self, TreeModel},
};
use http_inspector_app::content::view::{self, BodyInput};
use http_inspector_app::exchange::{BodySide, MediaType};
use std::sync::Arc;

use crate::ui::i18n::{Language, domain};

/// How much of a body the retained bytes cover; shared with the command line.
pub(super) use http_inspector_app::content::view::BodyCapture as Capture;

/// A captured body preview to show.
pub(super) struct BodySource<'a> {
    /// [`http_inspector_app::exchange::RecordId::value`] of the exchange the body belongs to.
    pub(super) record: u64,
    pub(super) side: BodySide,
    pub(super) bytes: &'a [u8],
    pub(super) encodings: &'a [&'a str],
    pub(super) media_type: Option<&'a MediaType>,
    /// How much of the body the retained bytes cover.
    pub(super) capture: Capture,
    /// The search whose matches are marked, when it covers this body.
    pub(super) search: Option<&'a Query>,
}

impl BodySource<'_> {
    const fn input(&self) -> BodyInput<'_> {
        BodyInput {
            bytes: self.bytes,
            encodings: self.encodings,
            media_type: self.media_type,
            capture: self.capture,
        }
    }
}

/// Previews only grow, so the retained length identifies one record's body bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct BodyKey {
    record: u64,
    retained: usize,
    capture: Capture,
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
    model: Result<Arc<TreeModel>, FormatError>,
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
                capture: source.capture,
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
        let content = self.prepare(source, key.body, mode, lang);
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
        let mut decoded = match view::decode_body(&source.input()) {
            Ok(decoded) => decoded,
            Err(message) => {
                return PreparedBody::Unavailable(domain::localize_content_notice(lang, &message));
            }
        };
        for notice in &mut decoded.notices {
            notice.text = domain::localize_content_notice(lang, &notice.text);
        }
        if mode == ViewMode::Tree {
            match self.tree(key, decoded.format, &decoded.text) {
                Some(Ok(model)) => {
                    let mut notices = decoded.notices;
                    notices.extend(
                        model
                            .incomplete
                            .as_deref()
                            .map(|msg| Notice::warning(domain::localize_content_notice(lang, msg))),
                    );
                    if source.search.is_some() {
                        notices.push(Notice::info(lang.detail().search_matches_in_text_views));
                    }
                    return PreparedBody::Tree {
                        format: decoded.format,
                        notices,
                        model: Arc::clone(model),
                    };
                }
                Some(Err(reason)) => {
                    decoded
                        .notices
                        .push(crate::ui::i18n::detail::tree_fallback_error(
                            lang,
                            decoded.format,
                            reason,
                        ));
                }
                None => {
                    decoded
                        .notices
                        .push(crate::ui::i18n::detail::tree_fallback_unsupported(
                            lang,
                            decoded.format,
                        ));
                }
            }
        }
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

    // A style, view mode or search change leaves the parsed tree reusable.
    fn tree(
        &mut self,
        key: BodyKey,
        format: BodyFormat,
        text: &str,
    ) -> Option<Result<&Arc<TreeModel>, &FormatError>> {
        if self.tree.as_ref().is_none_or(|entry| entry.key != key) {
            let model = tree::build(format, text)?.map(Arc::new);
            #[cfg(test)]
            {
                self.tree_builds += 1;
            }
            self.tree = Some(TreeEntry { key, model });
        }
        Some(self.tree.as_ref()?.model.as_ref())
    }
}

#[cfg(test)]
pub(super) mod fixtures {
    use super::*;

    pub(in crate::ui::detail) fn partial_capture() -> Notice {
        Notice::warning("Showing the first 8 KiB captured")
    }

    /// Parses a test media type that lives for the whole test run.
    pub(in crate::ui::detail) fn media(value: &str) -> Option<&'static MediaType> {
        MediaType::parse(value).map(|media_type| &*Box::leak(Box::new(media_type)))
    }

    pub(in crate::ui::detail) fn source(record: u64, bytes: &[u8]) -> BodySource<'_> {
        BodySource {
            record,
            side: BodySide::Response,
            bytes,
            encodings: &[],
            media_type: media("application/json"),
            capture: Capture::Whole,
            search: None,
        }
    }
}

#[cfg(test)]
mod tests;
