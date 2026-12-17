//! Applies actions to the application and advances capture between frames.

use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use crate::detail::detail_tabs::DetailTab;
use crate::detail::search::SearchSettings;
use crate::dialogs::range_merge::RangeAction;
use crate::dialogs::save::SaveMenuAction;
use crate::requests::timeline::TimelineCache;
use crate::terminal::TerminalAction;
use eframe::egui;
use http_inspector_app::analysis::filter::RecordFilter;
use http_inspector_app::content::format::ViewMode;
use http_inspector_app::exchange::Exchange;
use http_inspector_app::exchange::ProcessIdentity;
use http_inspector_app::exchange::{BodySide, RecordId};
use http_inspector_app::host::{ShellTarget, shell_target};
use http_inspector_app::interop::curl::RedactedHeaders;
use http_inspector_app::storage::SaveFormat;
use http_inspector_app::storage::map_export_text;

use super::stacked::StackedState;
use super::state::{DashSessionError, HlsSessionError, SessionError};
use super::{InspectorApp, MainView};
use crate::dialogs::{
    browser_panel::BrowserAction, bulk_save::BulkAction, ca_panel, dash_dialog::DashAction,
    har_dialog, hls_dialog::HlsAction, replay_panel::ReplayAction, save::BrowseSource,
};
use crate::i18n::LanguagePreference;
use crate::map::{MapAction, MapExportFormat};

const LIVE_REPAINT: Duration = Duration::from_millis(250);
const IDLE_REPAINT: Duration = Duration::from_secs(1);

pub(crate) enum AppAction {
    StartProxy,
    StopProxy,
    SetPort(String),
    SetHttpsInspection(bool),
    SetCacheDisabled(bool),
    SetCredentialsShown(bool),
    DismissCaNotice,
    SaveMenu(SaveMenuAction),
    SetTheme(egui::ThemePreference),
    SetLanguage(LanguagePreference),
    SetBodyStorageLimit(u64),
    Browser(BrowserAction),
    Terminal(TerminalAction),
    Ca(ca_panel::Action),
    Har(har_dialog::HarAction),
    Replay(ReplayAction),
    ConfirmBodySave(bool),
    BulkSave(BulkAction),
    CancelBulkSave,
    SwitchView(MainView),
    ClearSession,
    ClearMapFilter,
    ProcessFilter(Option<ProcessIdentity>),
    Filter(RecordFilter),
    SelectRecord(RecordId),
    OpenOriginal(RecordId),
    Back,
    BackToRequests,
    DetailTab(DetailTab),
    BodyMode(ViewMode),
    OpenReplay(RecordId),
    OpenHls(RecordId),
    Hls(HlsAction),
    Downloads(crate::dialogs::downloads::Action),
    OpenDash(RecordId),
    Dash(DashAction),
    CopyCurl(RecordId),
    CopyText(String),
    SetCurlRedactions(RedactedHeaders),
    DismissCurlNotice,
    DismissSaveNotice,
    DismissBodySaveNotice,
    DismissBulkSaveNotice,
    SaveBody(Exchange, BodySide, SaveFormat),
    PlanRanges(Exchange),
    Range(RangeAction),
    Search(SearchSettings),
    StartDeepSearch,
    CancelDeepSearch,
    AppendFilter(String),
    ConfirmDeleteDomains(bool),
    Map(MapAction),
}

impl InspectorApp {
    pub(super) fn update(&mut self, context: &egui::Context) {
        self.update_capture(context);
        if self.layout.main_view == MainView::Requests {
            self.requests
                .update_filters(self.session.records(), context);
        }
        self.detail.curl.expire_notice();
        if let Some(result) = self.dialogs.save.poll() {
            let path = result.directory.as_deref();
            match result.source {
                BrowseSource::SaveDirectory => (),
                BrowseSource::HarPath => self.dialogs.har.browse_finished(path),
                BrowseSource::MediaDirectory => self.dialogs.downloads.picked(path),
            }
        }
        self.dialogs.save.expire_notice();
        self.dialogs.downloads.poll();
        self.dialogs
            .hls
            .poll(context, &self.dialogs.downloads.manager);
        self.dialogs
            .dash
            .poll(context, &self.dialogs.downloads.manager);
        self.session.body_saving.poll(context);
        self.session.body_saving.expire_notice();
        self.poll_range_plan(context);
        self.terminal.poll();
        if self.dialogs.browsers.receive() {
            self.dialogs.ca_panel.refresh();
        }
        if self.session.capture().https_inspection() {
            self.dialogs
                .ca_panel
                .poll(context, self.session.capture().ca_directory());
        }
        // The proxy wakes the UI on capture events. Check periodically for
        // in-flight values and engine failures with no event of their own.
        if self.session.records().iter().any(Exchange::is_live) {
            context.request_repaint_after(LIVE_REPAINT);
        } else if self.session.capture().is_running() {
            context.request_repaint_after(IDLE_REPAINT);
        }
    }

    pub(super) fn dispatch(
        &mut self,
        context: &egui::Context,
        frame: &eframe::Frame,
        actions: Vec<AppAction>,
    ) {
        if !actions.is_empty() {
            context.request_repaint();
        }
        for action in actions {
            self.apply_action(context, frame, action);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Dispatch keeps action handling in one match"
    )]
    fn apply_action(&mut self, context: &egui::Context, frame: &eframe::Frame, action: AppAction) {
        match action {
            AppAction::StartProxy => self.start_proxy(),
            AppAction::StopProxy => self.stop_proxy(),
            AppAction::SetPort(text) => {
                self.session.capture_mut().set_port_text(text);
            }
            AppAction::SetHttpsInspection(enabled) => {
                self.session.capture_mut().set_https_inspection(enabled);
            }
            AppAction::SetCacheDisabled(disabled) => {
                self.session.capture_mut().set_cache_disabled(disabled);
            }
            AppAction::SetCredentialsShown(shown) => {
                self.session.capture_mut().set_credentials_shown(shown);
            }
            AppAction::DismissCaNotice => self.dialogs.ca_panel.dismiss_notice(),
            AppAction::SaveMenu(action) => self.apply_save_menu(context, frame, action),
            AppAction::SetTheme(preference) => {
                self.layout.theme.set_preference(context, preference);
            }
            AppAction::SetLanguage(preference) => {
                self.layout.language.set_preference(context, preference);
            }
            AppAction::SetBodyStorageLimit(limit) => self.session.body_saving.set_limit(limit),
            AppAction::Browser(action) => self.apply_browser(action),
            AppAction::Terminal(TerminalAction::Toggle) => {
                let target = self.shell_target();
                self.terminal.toggle(target, context);
            }
            AppAction::Terminal(TerminalAction::Restart) => {
                if let Some(target) = self.shell_target() {
                    self.terminal.restart(target, context);
                }
            }
            AppAction::Ca(action) => {
                if let Some(directory) = self.session.capture().ca_directory() {
                    self.dialogs.ca_panel.start(action, directory, context);
                }
            }
            AppAction::Har(action) => self.apply_har_action(context, frame, action),
            AppAction::Replay(action) => self.detail.apply_replay(action, self.session.capture()),
            AppAction::ConfirmBodySave(choice) => {
                self.session
                    .body_saving
                    .apply_confirmation(choice, self.dialogs.save.directory());
            }
            AppAction::BulkSave(action) => self.apply_bulk_action(action),
            AppAction::CancelBulkSave => self.session.body_saving.cancel_bulk(),
            AppAction::SwitchView(view) => self.switch_view(view),
            AppAction::Back => self.go_back(),
            AppAction::Downloads(action) => {
                self.dialogs
                    .downloads
                    .apply(action, context, frame, &mut self.dialogs.save);
            }
            AppAction::ClearSession => self.clear_session(),
            AppAction::ClearMapFilter => self.requests.clear_map_filter(),
            AppAction::ProcessFilter(filter) => self.requests.process_filter = filter,
            AppAction::Filter(filter) => self.requests.record_filter = filter,
            AppAction::Search(settings) => self.requests.search.set_settings(settings),
            AppAction::StartDeepSearch => {
                self.requests.search.start_deep_search(
                    self.session.records(),
                    self.session.body_saving.storage(),
                    context,
                );
            }
            AppAction::CancelDeepSearch => self.requests.search.cancel_deep_search(),
            AppAction::AppendFilter(term) => self.requests.search.append_filter(&term),
            AppAction::SelectRecord(id) => self.requests.selected = Some(id),
            AppAction::OpenOriginal(id) => self.open_request_link(id),
            AppAction::BackToRequests => self.back_to_request_list(context),
            AppAction::DetailTab(tab) => self.detail.tab = tab,
            AppAction::BodyMode(mode) => self.detail.body_mode = mode,
            AppAction::OpenReplay(id) => self.open_replay_record(id),
            AppAction::OpenHls(id) => self.open_hls(context, id),
            AppAction::Hls(action) => self.apply_hls_action(context, frame, action),
            AppAction::OpenDash(id) => self.open_dash(context, id),
            AppAction::Dash(action) => self.apply_dash_action(context, frame, action),
            AppAction::CopyText(text) => context.copy_text(text),
            AppAction::CopyCurl(id) => {
                if let Some(record) = self.record(id).cloned() {
                    self.detail.curl.copy(context, &record);
                }
            }
            AppAction::SetCurlRedactions(redactions) => self.detail.curl.set_redactions(redactions),
            AppAction::DismissCurlNotice => self.detail.curl.dismiss_notice(),
            AppAction::DismissSaveNotice => self.dialogs.save.dismiss_notice(),
            AppAction::DismissBodySaveNotice => self.session.body_saving.dismiss_notice(),
            AppAction::DismissBulkSaveNotice => self.session.body_saving.dismiss_bulk_notice(),
            AppAction::SaveBody(record, side, format) => {
                self.session.body_saving.request(
                    &record,
                    side,
                    format,
                    self.dialogs.save.directory(),
                );
            }
            AppAction::PlanRanges(record) => self.start_range_plan(&record),
            AppAction::Range(action) => self.apply_range_action(action),
            AppAction::Map(MapAction::SaveMenu(action)) => {
                self.apply_save_menu(context, frame, action);
            }
            AppAction::ConfirmDeleteDomains(confirmed) => self.confirm_delete_domains(confirmed),
            AppAction::Map(action) => self.handle_map_action(context, action),
        }
    }

    fn open_replay_record(&mut self, id: RecordId) {
        if let Some(record) = self.record(id).cloned()
            && let Err(error) = self.detail.open_replay(record)
        {
            self.report_error(SessionError::Replay(error));
        }
    }

    fn apply_browser(&mut self, action: BrowserAction) {
        if matches!(action, BrowserAction::Close) {
            self.dialogs.ca_panel.refresh();
        }
        let capture = self.session.capture();
        self.dialogs.browsers.apply(
            action,
            capture.proxy_addr(),
            capture
                .ca_directory()
                .filter(|_| capture.https_inspection()),
        );
    }

    /// The proxy a new inspection shell uses, while it runs.
    pub(super) fn shell_target(&self) -> Option<ShellTarget> {
        let capture = self.session.capture();
        capture.proxy_addr().map(|address| {
            shell_target(
                address,
                capture
                    .ca_directory()
                    .filter(|_| capture.https_inspection()),
            )
        })
    }

    fn apply_save_menu(
        &mut self,
        context: &egui::Context,
        frame: &eframe::Frame,
        action: SaveMenuAction,
    ) {
        match action {
            SaveMenuAction::Browse => {
                self.dialogs
                    .save
                    .start_browse(context, frame, BrowseSource::SaveDirectory);
            }
            SaveMenuAction::EditDirectory(directory) => {
                self.dialogs.save.edit_directory(directory);
            }
            SaveMenuAction::Directory(directory) => self.dialogs.save.set_directory(directory),
            SaveMenuAction::SavePng => self.dialogs.save.start_screenshot(context),
            SaveMenuAction::SaveLogs => {
                if self.session.capture().has_session_log() {
                    self.dialogs.save.save_logs(self.session.capture());
                }
            }
            SaveMenuAction::ExportHar => self
                .dialogs
                .har
                .open(self.dialogs.save.suggested_path("har")),
            SaveMenuAction::SaveBodies => self.session.body_saving.open_bulk(),
        }
    }

    pub(crate) fn report_error(&mut self, error: SessionError) {
        self.session.error = Some(error);
        self.session.capture_mut().clear_notice();
    }

    fn record(&self, id: RecordId) -> Option<&Exchange> {
        self.session.service.record(id)
    }

    pub(super) fn start_proxy(&mut self) {
        self.session.error = None;
        self.session
            .service
            .start_proxy(self.session.body_saving.storage());
    }

    pub(crate) fn stop_proxy(&mut self) {
        self.dialogs.close_proxy_controls();
        self.terminal.clear_error();
        self.session.service.stop_proxy();
    }

    fn update_capture(&mut self, context: &egui::Context) {
        let events = self.session.service.poll();
        self.dialogs.downloads.manager.capture(
            &self.session.service,
            events.arrived,
            self.session.body_saving.storage(),
            crate::dialogs::background_task::wake(context),
        );
        self.requests.records_evicted(&events.evicted);
    }

    pub(crate) fn clear_session(&mut self) {
        self.dialogs.downloads.reset();
        self.dialogs.hls.close();
        self.dialogs.dash.close();
        self.dialogs.delete_domains.close();
        self.session.service.clear();
        self.requests.clear();
        self.map.clear();
        self.layout.history = super::navigation::History::default();
        self.layout.stacked = StackedState::List;
    }

    fn request_delete_domains(&mut self, hosts: &BTreeSet<String>) {
        if let Ok(preview) = self
            .session
            .service
            .preview_delete_domains(hosts.iter().map(String::as_str))
            && !preview.domains.is_empty()
        {
            self.dialogs.delete_domains.open(preview);
        }
    }

    pub(super) fn confirm_delete_domains(&mut self, confirmed: bool) {
        let Some(preview) = self.dialogs.delete_domains.take() else {
            return;
        };
        if !confirmed || preview.record_ids.is_empty() {
            return;
        }
        let removed_ids = self.session.service.delete_records(preview.record_ids);
        if removed_ids.is_empty() {
            return;
        }
        self.apply_removed_records(&removed_ids);
    }

    fn apply_removed_records(&mut self, removed_ids: &[RecordId]) {
        let removed: HashSet<RecordId> = removed_ids.iter().copied().collect();
        self.dialogs.downloads.manager.records_removed(&removed);
        let selected_removed = self
            .requests
            .records_removed(&removed, self.session.records());
        if selected_removed
            && self.layout.stacked.pane() == super::stacked::Pane::Detail
            && let Some(offset) = self.layout.stacked.on_evicted(true)
        {
            self.request_table.restore_scroll(offset);
        }
        self.timeline_cache = TimelineCache::default();
        self.detail.records_removed(&removed);
        self.session.body_saving.records_removed(&removed);
        if self
            .dialogs
            .hls
            .source_record_id()
            .is_some_and(|id| removed.contains(&id))
        {
            self.dialogs.hls.close();
        }
        if self
            .dialogs
            .dash
            .source_record_id()
            .is_some_and(|id| removed.contains(&id))
        {
            self.dialogs.dash.close();
        }
        self.layout.history.records_removed(&removed);
        self.map.records_removed(self.session.analysis().url_map());
    }

    fn open_hls(&mut self, context: &egui::Context, id: RecordId) {
        let Some(record) = self.record(id).cloned() else {
            return;
        };
        let records: Vec<Exchange> = self.session.records().iter().cloned().collect();
        let store = self.session.body_saving.storage().clone();
        self.dialogs.hls.open(record, records, store, context);
    }

    fn apply_hls_action(
        &mut self,
        context: &egui::Context,
        frame: &eframe::Frame,
        action: HlsAction,
    ) {
        match action {
            HlsAction::SelectVariant(index) => self.dialogs.hls.select_variant(index),
            HlsAction::Refresh => {
                if let Some(id) = self.dialogs.hls.source_record_id() {
                    self.open_hls(context, id);
                }
            }
            HlsAction::Download => match self.dialogs.save.directory() {
                Ok(directory) => {
                    let store = self.session.body_saving.storage().clone();
                    let proxy_addr = self.session.capture().proxy_addr();
                    self.dialogs.hls.start_download(
                        directory,
                        &store,
                        proxy_addr,
                        context,
                        &mut self.dialogs.downloads.manager,
                    );
                }
                Err(error) => {
                    self.dialogs.hls.discard_manual();
                    self.report_error(SessionError::HlsDownload(HlsSessionError::Directory(error)));
                }
            },
            HlsAction::CancelDownload => self
                .dialogs
                .hls
                .cancel_download(&mut self.dialogs.downloads.manager),
            HlsAction::Close => self.dialogs.hls.close(),
            HlsAction::SaveMenu(action) => self.apply_save_menu(context, frame, action),
        }
    }

    fn open_dash(&mut self, context: &egui::Context, id: RecordId) {
        let Some(record) = self.record(id).cloned() else {
            return;
        };
        let records: Vec<Exchange> = self.session.records().iter().cloned().collect();
        let store = self.session.body_saving.storage().clone();
        self.dialogs.dash.open(record, records, store, context);
    }

    fn apply_dash_action(
        &mut self,
        context: &egui::Context,
        frame: &eframe::Frame,
        action: DashAction,
    ) {
        match action {
            DashAction::SelectPrimary(index) => {
                let records: Vec<Exchange> = self.session.records().iter().cloned().collect();
                let store = self.session.body_saving.storage().clone();
                self.dialogs.dash.select_primary(index, &records, &store);
            }
            DashAction::SelectAudio(audio) => {
                let records: Vec<Exchange> = self.session.records().iter().cloned().collect();
                let store = self.session.body_saving.storage().clone();
                self.dialogs.dash.select_audio(audio, &records, &store);
            }
            DashAction::Refresh => {
                if let Some(id) = self.dialogs.dash.source_record_id() {
                    self.open_dash(context, id);
                }
            }
            DashAction::Download => match self.dialogs.save.directory() {
                Ok(directory) => {
                    let store = self.session.body_saving.storage().clone();
                    let proxy_addr = self.session.capture().proxy_addr();
                    self.dialogs.dash.start_download(
                        directory,
                        &store,
                        proxy_addr,
                        context,
                        &mut self.dialogs.downloads.manager,
                    );
                }
                Err(error) => {
                    self.dialogs.dash.discard_manual();
                    self.report_error(SessionError::DashDownload(DashSessionError::Directory(
                        error,
                    )));
                }
            },
            DashAction::CancelDownload => self
                .dialogs
                .dash
                .cancel_download(&mut self.dialogs.downloads.manager),
            DashAction::Close => self.dialogs.dash.close(),
            DashAction::SaveMenu(action) => self.apply_save_menu(context, frame, action),
        }
    }

    pub(super) fn handle_map_action(&mut self, ctx: &egui::Context, action: MapAction) {
        match action {
            MapAction::Navigate(target) => {
                self.remember_position();
                self.map
                    .panel
                    .navigate(self.session.analysis().url_map(), target);
            }
            MapAction::SetHostQuery(query) => self.map.panel.set_host_query(query),
            MapAction::FitGraphMatches => self.map.panel.request_fit_matches(),
            MapAction::ShowInRequests(key) => {
                self.switch_view(MainView::Requests);
                self.requests.show_map_scope(key, self.session.records());
                ctx.request_repaint();
            }
            MapAction::AppendRequestFilter(term) => {
                self.switch_view(MainView::Requests);
                self.requests.search.append_filter(&term);
                ctx.request_repaint();
            }
            MapAction::ShowRequestsOnly(term) => {
                self.switch_view(MainView::Requests);
                self.requests.show_only(&term);
                ctx.request_repaint();
            }
            MapAction::RequestDeleteDomains(hosts) => {
                self.request_delete_domains(&hosts);
                ctx.request_repaint();
            }
            MapAction::SelectRequest(id) => self.open_request_link(id),
            MapAction::Export(format) => {
                let content = self.map_export_text(format);
                self.dialogs.save.save_text_file(
                    ctx,
                    format.file_prefix(),
                    format.extension(),
                    content,
                );
            }
            MapAction::SaveMenu(_) => unreachable!("save menu actions are handled by apply_action"),
            MapAction::Copy(format) => ctx.copy_text(self.map_export_text(format)),
            MapAction::ClearAll => {
                self.clear_session();
                ctx.request_repaint();
            }
        }
    }

    fn map_export_text(&self, format: MapExportFormat) -> String {
        map_export_text(
            self.session.analysis().url_map(),
            self.map.panel.fold_ids(),
            self.map.panel.max_graph_domains(),
            format,
        )
    }

    fn apply_har_action(
        &mut self,
        context: &egui::Context,
        frame: &eframe::Frame,
        action: har_dialog::HarAction,
    ) {
        match action {
            har_dialog::HarAction::Browse => {
                if self
                    .dialogs
                    .save
                    .start_browse(context, frame, BrowseSource::HarPath)
                {
                    self.dialogs.har.browse_started();
                }
            }
            har_dialog::HarAction::Close => self.dialogs.har.close(),
            har_dialog::HarAction::Export(export) => {
                self.dialogs.har.close();
                self.export_har(context, export);
            }
        }
    }

    fn export_har(&mut self, context: &egui::Context, export: har_dialog::HarExport) {
        let records: Vec<Exchange> = match export.scope {
            har_dialog::HarScope::All => self.session.records().iter().cloned().collect(),
            har_dialog::HarScope::Filtered => {
                self.filtered_records().into_iter().cloned().collect()
            }
        };
        self.dialogs
            .save
            .export_har(context, records, export.options, export.path);
    }
}
