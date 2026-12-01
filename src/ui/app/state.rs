use std::sync::Arc;

use eframe::egui;
use http_inspector_analysis::filter::{RecordFilter, RecordList};
use http_inspector_analysis::pipeline::AnalysisPipeline;
use http_inspector_analysis::url_map::RequestScope;
use http_inspector_content::format::ViewMode;
use http_inspector_core::interception::ProxyHandle;
use http_inspector_core::recording::PreviewBodies;
use http_inspector_core::replay::ReplayError;
use http_inspector_exchange::ProcessIdentity;
use http_inspector_exchange::{BodySource, Exchange, RecordId};

use crate::ui::detail::detail_tabs::DetailTab;
use crate::ui::detail::{detail_view::DetailWidgets, search::RequestSearch};
use crate::ui::dialogs::{
    body_saving::BodySaving,
    browser_panel::BrowserPanel,
    ca_panel::CaPanel,
    copy_curl::CurlCopy,
    har_dialog::HarDialog,
    hls_dialog::HlsDialog,
    replay_panel::{ReplayAction, ReplayPanel},
    save::SaveControls,
};
use crate::ui::i18n::{Language, LanguageSettings};
use crate::ui::map::{MapPanel, RecordMatchCache};
use crate::ui::requests::filter;
use crate::ui::requests::toolbar::AuthorizationNotice;
use crate::ui::style::theme::ThemeSettings;

use crate::ui::style::tokens::Layout;

use http_inspector_app::Wake;
use http_inspector_app::capture::Capture;
use http_inspector_app::session::Session;

pub(crate) enum RangeMergeError {
    Directory(std::io::Error),
    SavingUnavailable,
    WorkerStopped,
    Io(std::io::Error),
}

pub(crate) enum HlsSessionError {
    Directory(std::io::Error),
}

pub(crate) enum SessionError {
    Replay(ReplayError),
    RangeMerge(RangeMergeError),
    HlsDownload(HlsSessionError),
}

pub(crate) struct SessionState {
    pub(crate) service: Session,
    pub(crate) body_saving: BodySaving,
    pub(crate) error: Option<SessionError>,
}

impl SessionState {
    pub(super) fn new(wake: Wake) -> Self {
        let body_saving = BodySaving::open();
        let bodies: Arc<dyn BodySource> = match body_saving.store() {
            Some(store) => Arc::new(store.clone()),
            None => Arc::new(PreviewBodies),
        };
        Self {
            service: Session::open(bodies, wake),
            body_saving,
            error: None,
        }
    }

    pub(crate) const fn capture(&self) -> &Capture {
        self.service.capture()
    }

    pub(crate) const fn capture_mut(&mut self) -> &mut Capture {
        self.service.capture_mut()
    }

    pub(crate) const fn records(&self) -> &RecordList<Exchange> {
        self.service.records()
    }

    pub(crate) const fn analysis(&self) -> &AnalysisPipeline {
        self.service.analysis()
    }
}

pub(crate) struct RequestsState {
    pub(crate) record_filter: RecordFilter,
    pub(crate) search: RequestSearch,
    pub(crate) selected: Option<RecordId>,
    pub(crate) map_path_filter: Option<RequestScope>,
    pub(crate) process_filter: Option<ProcessIdentity>,
    pub(crate) map_filter_cache: RecordMatchCache,
}

impl RequestsState {
    pub(super) fn new(context: &egui::Context) -> Self {
        Self {
            record_filter: RecordFilter::All,
            search: RequestSearch::new(context),
            selected: None,
            map_path_filter: None,
            process_filter: None,
            map_filter_cache: RecordMatchCache::default(),
        }
    }

    /// Clears the selection when the record it pointed at was evicted.
    pub(super) fn records_evicted(&mut self, evicted: &[RecordId]) {
        if self.selected.is_some_and(|id| evicted.contains(&id)) {
            self.selected = None;
        }
    }

    pub(super) fn clear(&mut self) {
        self.selected = None;
        self.clear_map_filter();
        self.process_filter = None;
    }

    pub(crate) fn update_filters(
        &mut self,
        records: &RecordList<Exchange>,
        context: &egui::Context,
    ) {
        self.search.update(records, context);
        if let Some(scope) = self.map_path_filter.as_ref() {
            self.map_filter_cache.sync(scope, records, false);
        }
    }

    pub(super) fn show_map_scope(&mut self, scope: RequestScope, records: &RecordList<Exchange>) {
        self.map_filter_cache.sync(&scope, records, false);
        self.map_path_filter = Some(scope);
        self.selected = None;
    }

    pub(crate) fn clear_map_filter(&mut self) {
        self.map_path_filter = None;
        self.map_filter_cache.clear();
    }

    pub(crate) fn filtered_records<'a>(
        &'a self,
        records: &'a RecordList<Exchange>,
    ) -> Vec<&'a Exchange> {
        let mut records = filter::visible_records(
            records,
            self.record_filter,
            &self.search,
            self.map_path_filter.as_ref(),
            Some(&self.map_filter_cache),
        );
        if let Some(identity) = self.process_filter {
            records.retain(|record| {
                record
                    .connection()
                    .and_then(|connection| connection.process())
                    .and_then(|result| result.as_ref().ok())
                    .is_some_and(|info| info.identity == identity)
            });
        }
        records
    }
}

pub(crate) struct DetailState {
    pub(crate) tab: DetailTab,
    pub(crate) body_mode: ViewMode,
    pub(crate) widgets: DetailWidgets,
    pub(crate) curl: CurlCopy,
    replay: Option<ReplayPanel>,
}

impl Default for DetailState {
    fn default() -> Self {
        Self {
            tab: DetailTab::Headers,
            body_mode: ViewMode::default(),
            widgets: DetailWidgets::default(),
            curl: CurlCopy::default(),
            replay: None,
        }
    }
}

impl DetailState {
    pub(crate) fn open_replay(&mut self, original: Exchange) -> Result<(), ReplayError> {
        self.replay = Some(ReplayPanel::new(original)?);
        Ok(())
    }

    pub(super) const fn replay_is_open(&self) -> bool {
        self.replay.is_some()
    }

    pub(super) fn show_replay(
        &mut self,
        context: &egui::Context,
        proxy_running: bool,
        records: &RecordList<Exchange>,
        lang: Language,
    ) -> Vec<ReplayAction> {
        let Some(panel) = self.replay.as_mut() else {
            return Vec::new();
        };
        let latest = records
            .iter()
            .rev()
            .find(|record| record.replay_of() == Some(panel.original_id()));
        panel.show(context, proxy_running, latest, lang)
    }

    pub(super) fn apply_replay(&mut self, action: ReplayAction, proxy: Option<&ProxyHandle>) {
        if matches!(action, ReplayAction::Close) {
            self.replay = None;
        } else if let Some(panel) = self.replay.as_mut() {
            panel.apply(action, proxy);
        }
    }
}

pub(crate) struct MapState {
    pub(super) panel: MapPanel,
}

impl MapState {
    pub(super) fn new() -> Self {
        Self {
            panel: MapPanel::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.panel.clear();
    }
}

pub(crate) struct Dialogs {
    pub(crate) ca_panel: CaPanel,
    pub(crate) browsers: BrowserPanel,
    pub(crate) save: SaveControls,
    pub(crate) har: HarDialog,
    pub(crate) hls: HlsDialog,
    pub(crate) authorization_notice: AuthorizationNotice,
}

impl Dialogs {
    pub(super) fn new() -> Self {
        Self {
            ca_panel: CaPanel::default(),
            browsers: BrowserPanel::default(),
            save: SaveControls::new(),
            har: HarDialog::default(),
            hls: HlsDialog::default(),
            authorization_notice: AuthorizationNotice::default(),
        }
    }

    pub(super) fn close_proxy_controls(&mut self) {
        self.browsers.close();
        self.ca_panel.refresh();
    }
}

/// Top-level inspector view switcher (`Requests` list vs `Map` site/relationship map).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum MainView {
    #[default]
    Requests,
    Map,
}

pub(crate) struct LayoutState {
    pub(crate) theme: ThemeSettings,
    pub(crate) language: LanguageSettings,
    pub(crate) main_view: MainView,
    /// Fraction of the main area given to the details pane before clamping.
    /// Updated only when the user drags the divider, so shrinking the window
    /// and widening it again restores the split instead of staying narrow.
    pub(super) detail_share: f32,
}

impl LayoutState {
    pub(super) fn new(context: &egui::Context) -> Self {
        Self {
            theme: ThemeSettings::new(context),
            language: LanguageSettings::new(),
            main_view: MainView::default(),
            detail_share: Layout::DEFAULT_DETAIL_SHARE,
        }
    }
}
