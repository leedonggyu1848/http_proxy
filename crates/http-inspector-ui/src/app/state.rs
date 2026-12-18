use std::collections::HashSet;
use std::time::Instant;

use eframe::egui;
use http_inspector_app::analysis::filter::{RecordFilter, RecordList};
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url_map::{RequestScope, UrlMap};
use http_inspector_app::content::format::ViewMode;
use http_inspector_app::exchange::ProcessIdentity;
use http_inspector_app::exchange::{Exchange, RecordId};
use http_inspector_app::replay::ReplayError;
use http_inspector_ui_model::timeline::TimeRange;

use crate::detail::detail_tabs::DetailTab;
use crate::detail::{detail_view::DetailWidgets, search::RequestSearch};
use crate::dialogs::{
    body_saving::BodySaving,
    browser_panel::BrowserPanel,
    ca_panel::CaPanel,
    copy_curl::CurlCopy,
    dash_dialog::DashDialog,
    delete_domains::DeleteDomainsDialog,
    downloads::Downloads,
    har_dialog::HarDialog,
    hls_dialog::HlsDialog,
    replay_panel::{ReplayAction, ReplayPanel, ReplayView},
    save::SaveControls,
};
use crate::i18n::{Language, LanguageSettings};
use crate::map::{MapPanel, RecordMatchCache};
use crate::requests::filter;
use crate::style::theme::ThemeSettings;

use crate::style::tokens::Layout;

use http_inspector_app::Wake;
use http_inspector_app::capture::Capture;
use http_inspector_app::session::Session;
use http_inspector_app::settings::Settings;

pub(crate) enum RangeMergeError {
    Directory(std::io::Error),
    SavingUnavailable,
    WorkerStopped,
    Io(std::io::Error),
}

#[derive(Clone, Copy)]
pub(crate) enum MediaKind {
    Hls,
    Dash,
}

pub(crate) enum SessionError {
    Replay(ReplayError),
    RangeMerge(RangeMergeError),
    DownloadDirectory(MediaKind, std::io::Error),
}

pub(crate) struct SessionState {
    pub(crate) service: Session,
    pub(crate) body_saving: BodySaving,
    pub(crate) error: Option<SessionError>,
}

impl SessionState {
    pub(super) fn new(wake: Wake) -> Self {
        let body_saving = BodySaving::open();
        let bodies = body_saving.storage().body_source();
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

    /// Freeze the set of retained records for an inspection or export.
    pub(super) fn snapshot_records(&self) -> Vec<Exchange> {
        self.records().iter().cloned().collect()
    }

    pub(super) fn inspection_directory(&self) -> Option<&std::path::Path> {
        let capture = self.capture();
        capture
            .ca_directory()
            .filter(|_| capture.https_inspection())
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
    pub(crate) time_range: Option<TimeRange>,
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
            time_range: None,
        }
    }

    /// Clears the selection when the record it pointed at was evicted.
    pub(super) fn records_evicted(&mut self, evicted: &[RecordId]) {
        if self.selected.is_some_and(|id| evicted.contains(&id)) {
            self.selected = None;
        }
    }

    /// Drops deleted record selection and cached search/map matches while
    /// preserving active filters and unrelated selection. Returns whether the
    /// current selection was cleared.
    pub(super) fn records_removed(
        &mut self,
        removed: &HashSet<RecordId>,
        records: &RecordList<Exchange>,
    ) -> bool {
        let selected_removed = self.selected.is_some_and(|id| removed.contains(&id));
        if selected_removed {
            self.selected = None;
        }
        self.search.records_removed(removed, records);
        if let Some(scope) = self.map_path_filter.as_ref() {
            self.map_filter_cache.sync(scope, records, false);
        } else {
            self.map_filter_cache.clear();
        }
        selected_removed
    }

    pub(super) fn clear(&mut self) {
        self.selected = None;
        self.search.clear_deep_search();
        self.clear_map_filter();
        self.process_filter = None;
        self.time_range = None;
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

    /// Shows exactly the requests `term` matches. Earlier filter text, regex
    /// mode, outcome tab, Map scope, process, and time range could each hide
    /// them, so all are reset, as a Map scope jump starts from its node.
    pub(super) fn show_only(&mut self, term: &str) {
        self.search.replace_filter(term);
        self.record_filter = RecordFilter::All;
        self.clear_map_filter();
        self.process_filter = None;
        self.time_range = None;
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
        self.filtered_records_at(records, Instant::now())
    }

    pub(crate) fn filtered_records_at<'a>(
        &'a self,
        records: &'a RecordList<Exchange>,
        now: Instant,
    ) -> Vec<&'a Exchange> {
        let mut records = self.base_filtered_records(records);
        if let Some(range) = self.time_range {
            records.retain(|record| range.overlaps_exchange(record, now));
        }
        records
    }

    fn base_filtered_records<'a>(&'a self, records: &'a RecordList<Exchange>) -> Vec<&'a Exchange> {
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

    pub(super) const fn replay_back(&mut self) {
        if let Some(panel) = &mut self.replay {
            panel.back();
        }
    }

    pub(super) fn show_replay(
        &mut self,
        context: &egui::Context,
        session: &SessionState,
        save: &SaveControls,
        lang: Language,
    ) -> Vec<crate::AppAction> {
        let Some(panel) = self.replay.as_mut() else {
            return Vec::new();
        };
        panel.show(
            context,
            &ReplayView {
                proxy_running: session.capture().is_running(),
                records: session.records(),
                body_controls: crate::detail::detail_view::BodyControls {
                    saving: &session.body_saving,
                    save,
                },
                lang,
            },
        )
    }

    pub(super) fn apply_replay(&mut self, action: ReplayAction, capture: &Capture) {
        if matches!(action, ReplayAction::Close) {
            self.replay = None;
        } else if let Some(panel) = self.replay.as_mut() {
            panel.apply(action, capture);
        }
    }

    /// Drops detail caches and closes the replay editor if they belonged to a
    /// deleted record, preserving state for unrelated records.
    pub(super) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        self.widgets.records_removed(removed);
        if self
            .replay
            .as_ref()
            .is_some_and(|panel| removed.contains(&panel.original_id()))
        {
            self.replay = None;
        }
    }
}

pub(crate) struct MapState {
    pub(super) panel: MapPanel,
}

impl MapState {
    pub(crate) fn host_query(&self) -> &str {
        self.panel.host_query()
    }

    pub(crate) const fn is_graph_view(&self) -> bool {
        self.panel.is_graph_view()
    }
    pub(super) fn new() -> Self {
        Self {
            panel: MapPanel::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.panel.clear();
    }

    pub(super) fn records_removed(&mut self, map: &UrlMap) {
        self.panel.records_removed(map);
    }
}

pub(crate) struct Dialogs {
    pub(crate) ca_panel: CaPanel,
    pub(crate) browsers: BrowserPanel,
    pub(crate) save: SaveControls,
    pub(crate) har: HarDialog,
    pub(crate) hls: HlsDialog,
    pub(crate) dash: DashDialog,
    pub(crate) downloads: Downloads,
    pub(crate) delete_domains: DeleteDomainsDialog,
}

impl Dialogs {
    pub(super) fn new() -> Self {
        Self::with_settings(Settings::from_environment())
    }

    pub(super) fn with_settings(settings: Settings) -> Self {
        Self {
            ca_panel: CaPanel::default(),
            browsers: BrowserPanel::default(),
            downloads: Downloads::new(settings.clone()),
            save: SaveControls::with_settings(settings),
            har: HarDialog::default(),
            hls: HlsDialog::default(),
            dash: DashDialog::default(),
            delete_domains: DeleteDomainsDialog::default(),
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
    pub(super) history: super::navigation::History,
    pub(super) stacked: super::stacked::StackedState,
    pub(super) focused_input: Option<egui::Id>,
}

impl LayoutState {
    pub(super) fn new(context: &egui::Context) -> Self {
        Self {
            theme: ThemeSettings::new(context),
            language: LanguageSettings::new(),
            main_view: MainView::default(),
            detail_share: Layout::DEFAULT_DETAIL_SHARE,
            history: super::navigation::History::default(),
            stacked: super::stacked::StackedState::default(),
            focused_input: None,
        }
    }
}
