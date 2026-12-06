//! Request list and detail rendering inside the existing split panes.

use super::state::{DetailState, SessionState};
use super::{AppAction, InspectorApp, split_panes};
use crate::detail::detail_tabs::DetailTab;
use crate::detail::detail_view::DetailView;
use crate::requests::{filter::ListView, request_table::RequestTable};

use eframe::egui;
use http_inspector_app::exchange::{Exchange, RecordId};

impl InspectorApp {
    /// Requests and details are clipped to disjoint panes.
    pub(super) fn request_area(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        shortcuts_allowed: bool,
        actions: &mut Vec<AppAction>,
    ) -> usize {
        let lang = self.language();
        let rows = self.requests.filtered_records(self.session.records());
        let shown = rows.len();
        let requests = ListView {
            requests: &self.requests,
            records: self.session.records(),
            analysis: self.session.analysis(),
            proxy: self.session.capture().proxy_addr(),
            saving_body: self.session.body_saving.is_busy(),
            lang,
        };
        let mut area = RequestArea {
            list: requests,
            request_table: &mut self.request_table,
            detail: &mut self.detail,
            session: &self.session,
        };
        split_panes(
            ui,
            height,
            &mut self.layout.detail_share,
            ("main-area", "main-split", "requests-pane", "details-pane"),
            lang,
            |left_ui, right_ui| {
                let selected = area.request_list(left_ui, rows, shortcuts_allowed, actions);
                area.request_detail(right_ui, selected, shortcuts_allowed, actions);
            },
        );
        shown
    }
}

struct RequestArea<'a> {
    list: ListView<'a>,
    request_table: &'a mut RequestTable,
    detail: &'a mut DetailState,
    session: &'a SessionState,
}

impl RequestArea<'_> {
    fn request_list(
        &mut self,
        left_ui: &mut egui::Ui,
        rows: Vec<&Exchange>,
        shortcuts_allowed: bool,
        actions: &mut Vec<AppAction>,
    ) -> Option<RecordId> {
        self.list.header(left_ui, self.request_table, actions);
        let websocket_focused = self.detail.tab == DetailTab::WebSocket
            && self.detail.widgets.websocket_has_focus(left_ui.ctx());
        self.list
            .table(
                left_ui,
                self.request_table,
                rows,
                shortcuts_allowed && !websocket_focused,
                actions,
            )
            .or(self.list.requests.selected)
    }

    fn request_detail(
        &mut self,
        right_ui: &mut egui::Ui,
        selected: Option<RecordId>,
        shortcuts_allowed: bool,
        actions: &mut Vec<AppAction>,
    ) {
        let record = selected.and_then(|id| self.session.service.record(id));
        let detail = DetailView {
            record,
            show_selection_hint: !self.session.records().is_empty(),
            search: self.list.requests.search.active_query().map(AsRef::as_ref),
            tab: self.detail.tab,
            process_filter_active: self.list.requests.process_filter.is_some(),
            body_mode: self.detail.body_mode,
            body_saving: &self.session.body_saving,
            field_menu_enabled: self.list.requests.search.field_menu_enabled(),
            lang: self.list.lang,
        };
        detail.show(
            right_ui,
            &mut self.detail.widgets,
            shortcuts_allowed,
            actions,
        );
    }
}
