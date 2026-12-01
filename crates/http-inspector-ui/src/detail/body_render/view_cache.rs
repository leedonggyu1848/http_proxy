//! Cached body presentation keyed by the capture, mode, search, and font.

use std::sync::Arc;

use eframe::egui::{self, Galley, text::LayoutJob};
use http_inspector_app::analysis::search::Query;
use http_inspector_app::content::format::{BodyFormat, Notice, NoticeLevel, Styled, ViewMode};
use http_inspector_app::content::view::VIEW_BODY_LIMIT_BYTES;
use http_inspector_app::exchange::BodySide;
use http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES;

use crate::detail::body_cache::{BodyCache, BodyCoverage, BodySource, Capture, PreparedBody};
use crate::detail::body_matches::BodyMatches;
use crate::detail::body_render::loader::{
    BodyLoader, ExchangeBody, LoaderOutcome, RenderKey, needs_background_load,
};
use crate::detail::highlight;
use crate::detail::tree_view::TreeView;
use crate::i18n::Language;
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
}

impl SideView {
    pub(super) fn clear(&mut self) {
        self.cache.clear();
        self.loader.clear();
        self.is_loading = false;
        self.shown = None;
        self.tree = None;
    }

    /// Builds a new presentation synchronously when inputs change and reports
    /// when the old selection refers to different text.
    pub(super) fn update(
        &mut self,
        ctx: &egui::Context,
        source: &BodySource<'_>,
        mode: ViewMode,
        style: &RenderStyle,
    ) -> bool {
        self.loader.clear();
        self.is_loading = false;
        self.update_sync(ctx, source, mode, style, false)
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
        if !needs_background_load(body) {
            let is_streaming =
                body.snapshot.lifecycle() == http_inspector_app::exchange::BodyLifecycle::Streaming;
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
                limit: if is_streaming {
                    BODY_PREVIEW_BYTES
                } else {
                    VIEW_BODY_LIMIT_BYTES
                },
                search: body.search,
            };
            return self.update(ctx, &source, mode, style);
        }

        match self.loader.poll_or_start(ctx, body, mode, style.language) {
            LoaderOutcome::Loading { reset_selection } => {
                self.is_loading = true;
                let preview = preview_source(body);
                let preview_reset = self.update_sync(ctx, &preview, mode, style, true);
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
                let reset = rendered.as_ref().is_none_or(|prev| {
                    prev.prepare.load.record != key.load.record
                        || prev.prepare.mode != key.mode
                        || prev.prepare.load.lifecycle != key.load.lifecycle
                });
                *rendered = Some(render_key);
                reset
            }
            LoaderOutcome::Fallback => {
                self.is_loading = false;
                let fallback = preview_source(body);
                self.update_sync(ctx, &fallback, mode, style, false)
            }
        }
    }

    fn update_sync(
        &mut self,
        ctx: &egui::Context,
        source: &BodySource<'_>,
        mode: ViewMode,
        style: &RenderStyle,
        loading_preview: bool,
    ) -> bool {
        let Some(update) = self.cache.update(source, mode, style, style.language) else {
            return false;
        };
        if loading_preview && matches!(update.content, PreparedBody::Unavailable(_)) {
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
                if loading_preview {
                    strip_loading_warnings(&mut notices);
                }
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
                if loading_preview {
                    strip_loading_warnings(&mut notices);
                }
                layout_text(ctx, style, format, notices, &styled, source.search)
            }
        };
        self.shown = Some(content);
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

/// Drops warning notices from the temporary 8 KiB preview shown while the full
/// body is actively loading in the background, so the user sees the loading
/// indicator instead of a premature truncation warning.
fn strip_loading_warnings(notices: &mut Vec<Notice>) {
    notices.retain(|notice| notice.level != NoticeLevel::Warning);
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
    styled: &Styled,
    search: Option<&Query>,
) -> Content {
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
