//! Cached body presentation keyed by the capture, mode, search, and font.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui::{self, Galley, text::LayoutJob};
use http_inspector_app::analysis::search::Query;
use http_inspector_app::content::format::{BodyFormat, Notice, NoticeLevel, ViewMode};
use http_inspector_app::content::view::{self, VIEW_BODY_LIMIT_BYTES};
use http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES;
use http_inspector_app::exchange::{BodySide, RecordId};

use crate::detail::body_cache::{BodyCache, BodyCoverage, BodySource, Capture, PreparedBody};
use crate::detail::body_matches::BodyMatches;
use crate::detail::body_render::loader::{
    BodyLoader, ExchangeBody, LoaderOutcome, PrepareKey, RenderKey, needs_background_load,
};
use crate::detail::body_render::virtual_text::VirtualText;
use crate::detail::highlight;
use crate::detail::tree_view::TreeView;
use crate::i18n::{Language, domain};
use crate::style::theme::{self, MatchColors, SyntaxPalette, Theme};

#[derive(Clone, PartialEq)]
pub(super) struct RenderStyle {
    pub(super) theme: Theme,
    pub(super) font: egui::FontId,
    pub(super) language: Language,
}

impl RenderStyle {
    /// The theme, monospace font, and UI language `ui` draws with this frame.
    pub(super) fn of(ui: &egui::Ui, language: Language) -> Self {
        Self {
            theme: ui.ctx().theme(),
            font: egui::TextStyle::Monospace.resolve(ui.style()),
            language,
        }
    }
}

pub(super) enum Content {
    Unavailable(String),
    Tree {
        format: BodyFormat,
        notices: Vec<Notice>,
    },
    Ready {
        format: BodyFormat,
        /// Shown above the text in order.
        notices: Vec<Notice>,
        job: LayoutJob,
        /// One layout per line for formats shown with line numbers.
        lines: Option<Vec<LayoutJob>>,
        /// Search matches, with `job` and `lines` before they were marked.
        matches: Option<Box<Marked>>,
        /// The last laid-out galley and the wrap width it was laid out for.
        galley: Option<(u32, Arc<Galley>)>,
    },
    /// A large body drawn row by row: only the rows scrolled into view are
    /// laid out each frame.
    Rows(Box<RowsView>),
}

/// Most matches marked in a row view; a search for a very common term in a
/// multi-megabyte body stops here instead of holding millions of ranges.
pub(super) const MAX_ROW_MATCHES: usize = 100_000;

/// A large body shown through the virtualized row viewer.
pub(super) struct RowsView {
    pub(super) format: BodyFormat,
    /// Shown above the text in order.
    pub(super) notices: Vec<Notice>,
    pub(super) text: Arc<VirtualText>,
    /// Search matches by visual row; only visible rows are marked.
    pub(super) matches: Option<BodyMatches>,
    /// Measured widths of continuation indent prefixes for this style.
    pub(super) prefix_widths: HashMap<String, f32>,
    /// Rows laid out by the last drawn frame.
    #[cfg(test)]
    pub(super) laid_out_rows: std::ops::Range<usize>,
}

/// Search matches in a body view and the text before marking, so moving to
/// another match marks it again from the original.
pub(super) struct Marked {
    pub(super) matches: BodyMatches,
    pub(super) job: LayoutJob,
    pub(super) lines: Option<Vec<LayoutJob>>,
}

#[derive(Default)]
pub(super) struct SideView {
    pub(super) cache: BodyCache<RenderStyle>,
    pub(super) loader: BodyLoader,
    pub(super) is_loading: bool,
    pub(super) shown: Option<Content>,
    /// [`http_inspector_app::exchange::RecordId::value`] of the body shown.
    pub(super) record: u64,
    /// The record the last drawn frame showed.
    pub(super) drawn_record: Option<u64>,
    /// The background preparation `shown` was built from.
    shown_key: Option<PrepareKey>,
    /// Views built into `shown`, counted to check idle frames build none.
    #[cfg(test)]
    pub(super) content_builds: u64,
    pub(super) tree: Option<TreeView>,
}

/// Body text and widget state for the request and response shown together.
#[derive(Default)]
pub(crate) struct BodyViewCache {
    pub(super) request: SideView,
    pub(super) response: SideView,
}

impl BodyViewCache {
    pub(super) const fn side(&mut self, side: BodySide) -> &mut SideView {
        match side {
            BodySide::Request => &mut self.request,
            BodySide::Response => &mut self.response,
        }
    }

    pub(crate) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        self.request.records_removed(removed);
        self.response.records_removed(removed);
    }
}

impl SideView {
    pub(super) fn clear(&mut self) {
        self.cache.clear();
        self.loader.clear();
        self.is_loading = false;
        self.shown = None;
        self.shown_key = None;
        self.tree = None;
    }

    pub(super) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        let record_removed = removed.iter().any(|id| id.value() == self.record);
        let drawn_removed = self
            .drawn_record
            .is_some_and(|drawn| removed.iter().any(|id| id.value() == drawn));
        if record_removed || drawn_removed {
            self.clear();
            if drawn_removed {
                self.drawn_record = None;
            }
        }
    }

    /// Builds a new presentation synchronously when inputs change and reports
    /// when the old selection refers to different text.
    #[cfg(test)]
    pub(super) fn update(
        &mut self,
        ctx: &egui::Context,
        source: &BodySource<'_>,
        mode: ViewMode,
        style: &RenderStyle,
    ) -> bool {
        self.loader.clear();
        self.is_loading = false;
        self.shown_key = None;
        self.record = source.record;
        self.update_sync(ctx, source, mode, style, NoticeFilter::All)
    }

    /// Prepares one exchange body for display, loading full stored or encoded
    /// bodies on a background thread while keeping streaming and small complete
    /// bodies responsive on the UI thread.
    pub(super) fn update_exchange(
        &mut self,
        ctx: &egui::Context,
        body: &ExchangeBody<'_>,
        mode: ViewMode,
        style: &RenderStyle,
    ) -> bool {
        self.record = body.record.id().value();
        if !needs_background_load(body) {
            return self.update_in_memory(ctx, body, mode, style);
        }

        match self.loader.poll_or_start(ctx, body, mode, style.language) {
            LoaderOutcome::Loading {
                reset_selection,
                reformatting,
            } => {
                if reformatting && self.shown_key.is_some() {
                    // The full body is already read: keep showing it until the
                    // new mode or language is formatted instead of flashing the
                    // loading line and the 8 KiB preview.
                    self.is_loading = false;
                    return reset_selection;
                }
                self.is_loading = true;
                self.shown_key = None;
                let preview = preview_source(body);
                let preview_reset =
                    self.update_sync(ctx, &preview, mode, style, NoticeFilter::WithoutWarnings);
                reset_selection || preview_reset
            }
            LoaderOutcome::Ready {
                key,
                prepared,
                rendered,
            } => {
                self.is_loading = false;
                let render_key = RenderKey {
                    prepare: key,
                    search: body.search.map(|query| query.generation),
                    style: style.clone(),
                };
                if rendered.as_ref() == Some(&render_key) {
                    return false;
                }
                self.cache.clear();
                let content = build_content(ctx, style, prepared, body.search, &mut self.tree);
                self.shown = Some(content);
                #[cfg(test)]
                {
                    self.content_builds += 1;
                }
                let reset = self.shown_key.is_none_or(|prev| {
                    prev.load.record != key.load.record
                        || prev.mode != key.mode
                        || prev.load.lifecycle != key.load.lifecycle
                });
                self.shown_key = Some(key);
                *rendered = Some(render_key);
                reset
            }
            LoaderOutcome::Fallback => {
                self.is_loading = false;
                self.shown_key = None;
                let fallback = preview_source(body);
                self.update_sync(ctx, &fallback, mode, style, NoticeFilter::All)
            }
        }
    }

    /// Prepares a body read wholly from memory: a small complete body, or a
    /// body still arriving, which shows the preview until it settles.
    fn update_in_memory(
        &mut self,
        ctx: &egui::Context,
        body: &ExchangeBody<'_>,
        mode: ViewMode,
        style: &RenderStyle,
    ) -> bool {
        let is_streaming =
            body.snapshot.lifecycle() == http_inspector_app::exchange::BodyLifecycle::Streaming;
        let limit = if is_streaming {
            BODY_PREVIEW_BYTES
        } else {
            VIEW_BODY_LIMIT_BYTES
        };
        let source = BodySource {
            record: body.record.id().value(),
            #[cfg(test)]
            side: body.side,
            bytes: body.snapshot.bytes(),
            encodings: body.encodings,
            media_type: body.media_type,
            coverage: if is_streaming {
                BodyCoverage::Receiving
            } else {
                BodyCoverage::Whole
            },
            limit,
            search: body.search,
        };
        let filter = if is_streaming {
            NoticeFilter::WithoutViewLimit(limit)
        } else {
            NoticeFilter::All
        };
        self.loader.clear();
        self.is_loading = false;
        self.shown_key = None;
        self.update_sync(ctx, &source, mode, style, filter)
    }

    fn update_sync(
        &mut self,
        ctx: &egui::Context,
        source: &BodySource<'_>,
        mode: ViewMode,
        style: &RenderStyle,
        filter: NoticeFilter,
    ) -> bool {
        let Some(update) = self.cache.update(source, mode, style, style.language) else {
            return false;
        };
        if filter == NoticeFilter::WithoutWarnings
            && matches!(update.content, PreparedBody::Unavailable(_))
        {
            // While the full body is still being read from storage, don't flash
            // a transient preview decompression failure; the loading line alone
            // is shown until the background read settles.
            self.shown = None;
            return update.reset_selection;
        }
        let content = match update.content {
            PreparedBody::Unavailable(message) => Content::Unavailable(message),
            PreparedBody::Tree {
                format,
                mut notices,
                model,
            } => {
                filter.apply(&mut notices, style.language);
                if self.tree.as_ref().is_none_or(|view| !view.displays(&model)) {
                    self.tree = Some(TreeView::new(model));
                }
                Content::Tree { format, notices }
            }
            PreparedBody::Text {
                format,
                mut notices,
                styled,
            } => {
                filter.apply(&mut notices, style.language);
                layout_text(ctx, style, format, notices, &styled, source.search)
            }
        };
        self.shown = Some(content);
        #[cfg(test)]
        {
            self.content_builds += 1;
        }
        update.reset_selection
    }
}

fn preview_source<'a>(body: &ExchangeBody<'a>) -> BodySource<'a> {
    BodySource {
        record: body.record.id().value(),
        #[cfg(test)]
        side: body.side,
        bytes: body.snapshot.bytes(),
        encodings: body.encodings,
        media_type: body.media_type,
        coverage: BodyCoverage::from(Capture::of(body.snapshot)),
        limit: BODY_PREVIEW_BYTES,
        search: body.search,
    }
}

/// Which notices of a synchronously prepared body to keep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NoticeFilter {
    All,
    /// Drops warnings from the temporary 8 KiB preview shown while the full
    /// body loads, so the loading line is not joined by a premature
    /// truncation warning.
    WithoutWarnings,
    /// Drops the notices that a body still arriving was cut at the given
    /// limit: "Still receiving" already says the view is partial.
    WithoutViewLimit(usize),
}

impl NoticeFilter {
    fn apply(self, notices: &mut Vec<Notice>, lang: Language) {
        match self {
            Self::All => {}
            Self::WithoutWarnings => {
                notices.retain(|notice| notice.level != NoticeLevel::Warning);
            }
            Self::WithoutViewLimit(limit) => {
                let limited =
                    domain::localize_content_notice(lang, &view::body_view_limited(limit));
                // The decoding line ("Content-Encoding: gzip · first 8 KiB of
                // decoded bytes") names the same cut.
                let cut_at = format!(" {} KiB", limit / 1024);
                notices.retain(|notice| {
                    notice.text != limited
                        && !(notice.level == NoticeLevel::Info && notice.text.contains(&cut_at))
                });
            }
        }
    }
}

fn build_content(
    ctx: &egui::Context,
    style: &RenderStyle,
    prepared: &PreparedBody,
    search: Option<&Query>,
    tree: &mut Option<TreeView>,
) -> Content {
    match prepared {
        PreparedBody::Unavailable(message) => Content::Unavailable(message.clone()),
        PreparedBody::Tree {
            format,
            notices,
            model,
        } => {
            let mut notices = notices.clone();
            if search.is_some() {
                notices.push(Notice::info(
                    style.language.detail().search_matches_in_text_views,
                ));
            }
            if tree.as_ref().is_none_or(|view| !view.displays(model)) {
                *tree = Some(TreeView::new(Arc::clone(model)));
            }
            Content::Tree {
                format: *format,
                notices,
            }
        }
        PreparedBody::Text {
            format,
            notices,
            styled,
        } => layout_text(ctx, style, *format, notices.clone(), styled, search),
    }
}

fn layout_text(
    ctx: &egui::Context,
    style: &RenderStyle,
    format: BodyFormat,
    notices: Vec<Notice>,
    text: &Arc<VirtualText>,
    search: Option<&Query>,
) -> Content {
    if text.is_virtual() {
        let matches = search.map(|query| {
            BodyMatches::find_in_rows(
                &query.terms,
                (0..text.row_count()).map(|row| text.row_text(row)),
                MatchColors::for_theme(style.theme),
                MAX_ROW_MATCHES,
            )
        });
        return Content::Rows(Box::new(RowsView {
            format,
            notices,
            text: Arc::clone(text),
            matches,
            prefix_widths: HashMap::new(),
            #[cfg(test)]
            laid_out_rows: 0..0,
        }));
    }
    let styled = text.styled();
    // The frame style still belongs to the previous theme after a theme switch.
    let text_color = theme::text_in_theme(ctx, style.theme);
    let palette = SyntaxPalette::for_theme(style.theme);
    let job = highlight::layout_job(ctx, styled, &palette, text_color, &style.font);
    let lines = format
        .spec()
        .numbered
        .then(|| highlight::line_jobs(ctx, styled, &palette, text_color, &style.font));
    let Some(query) = search else {
        return Content::Ready {
            format,
            notices,
            job,
            lines,
            matches: None,
            galley: None,
        };
    };
    let matches = BodyMatches::find(
        &query.terms,
        &job,
        lines.as_deref(),
        MatchColors::for_theme(style.theme),
    );
    let (marked_job, marked_lines) = matches.mark(&job, lines.as_deref());
    Content::Ready {
        format,
        notices,
        job: marked_job,
        lines: marked_lines,
        matches: Some(Box::new(Marked {
            matches,
            job,
            lines,
        })),
        galley: None,
    }
}
