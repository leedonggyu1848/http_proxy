//! Request list and detail rendering in split or full-width panes.

use super::stacked::{MainLayout, Pane, StackedState, layout_for};
use super::state::{DetailState, SessionState};
use super::{AppAction, InspectorApp, paint_pane_surfaces, request_shortcuts_allowed, split_panes};
use crate::detail::detail_tabs::DetailTab;
use crate::detail::detail_view::DetailView;
use crate::dialogs::save::SaveControls;
use crate::i18n::Language;
use crate::requests::{
    filter::ListView,
    request_table::{RequestTable, TableKeys, TableResult},
};
use crate::style::tokens::Space;

use eframe::egui;
use http_inspector_app::exchange::{Exchange, RecordId};
use std::time::Instant;

const AREA_ID: &str = "main-area";
const LIST_PANE_ID: &str = "requests-pane";
const DETAIL_PANE_ID: &str = "details-pane";

impl InspectorApp {
    /// Draws the request area and returns the number of filtered records.
    pub(super) fn request_area(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        shortcuts_allowed: bool,
        actions: &mut Vec<AppAction>,
    ) -> usize {
        let layout = layout_for(ui.available_width());
        if self.layout.stacked.pane() == Pane::Detail {
            let selected_gone = self
                .requests
                .selected
                .is_none_or(|id| self.session.service.record(id).is_none());
            if let Some(offset) = self.layout.stacked.on_evicted(selected_gone) {
                self.request_table.restore_scroll(offset);
            }
        }
        // egui can clear TextEdit focus before we see the Escape event.
        if layout == MainLayout::Stacked
            && self.layout.stacked.pane() == Pane::Detail
            && shortcuts_allowed
            && request_shortcuts_allowed(ui.ctx())
            && !self
                .layout
                .focused_input
                .is_some_and(|id| ui.memory(|memory| memory.had_focus_last_frame(id)))
            && consume_back_shortcut(ui)
        {
            self.back_to_request_list(ui.ctx());
        }

        let lang = self.language();
        let now = Instant::now();
        let timeline_height = self.timeline_strip(ui, layout, now, lang);
        let pane_height = (height - timeline_height).max(0.0);
        let rows = self
            .requests
            .filtered_records_at(self.session.records(), now);
        let shown = rows.len();
        let requests = ListView {
            requests: &self.requests,
            records: self.session.records(),
            analysis: self.session.analysis(),
            proxy: self.session.capture().proxy_addr(),
            saving_body: self.session.body_saving.is_busy(),
            body_storage_available: self.session.body_saving.storage().is_available(),
            save_directory: self.dialogs.save.directory_text(),
            lang,
        };
        let mut area = RequestArea {
            list: requests,
            request_table: &mut self.request_table,
            detail: &mut self.detail,
            session: &self.session,
            save: &self.dialogs.save,
        };
        match layout {
            MainLayout::Split => split_panes(
                ui,
                pane_height,
                &mut self.layout.detail_share,
                (AREA_ID, "main-split", LIST_PANE_ID, DETAIL_PANE_ID),
                lang,
                |left_ui, right_ui| {
                    let result =
                        area.request_list(left_ui, rows, shortcuts_allowed, layout, actions);
                    let selected = result.selected.or(area.list.requests.selected);
                    area.request_detail(right_ui, selected, shortcuts_allowed, layout, actions);
                },
            ),
            MainLayout::Stacked => {
                let stacked = &mut self.layout.stacked;
                let mut pane_ui = full_width_pane(ui, pane_height, stacked.pane());
                area.show_stacked(&mut pane_ui, rows, shortcuts_allowed, stacked, actions);
            }
        }
        shown
    }

    fn timeline_strip(
        &mut self,
        ui: &mut egui::Ui,
        layout: MainLayout,
        now: Instant,
        lang: Language,
    ) -> f32 {
        if layout == MainLayout::Stacked && self.layout.stacked.pane() == Pane::Detail {
            return 0.0;
        }
        let Some((timeline, bars)) =
            self.timeline_cache
                .get(self.session.records(), now, ui.available_width())
        else {
            return 0.0;
        };
        if let Some(change) = self
            .timeline
            .show(ui, timeline, bars, self.requests.time_range, lang)
        {
            self.requests.time_range = change.value();
            ui.ctx().request_repaint();
        }
        crate::requests::timeline::OverviewTimelineWidget::height(timeline)
    }

    pub(super) fn back_to_request_list(&mut self, ctx: &egui::Context) {
        if let Some(offset) = self.layout.stacked.back() {
            self.request_table.restore_scroll(offset);
        }
        ctx.request_repaint();
    }
}

fn consume_back_shortcut(ui: &egui::Ui) -> bool {
    let mut back = false;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            let matched = matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                    ..
                } | egui::Event::Key {
                    key: egui::Key::ArrowLeft,
                    pressed: true,
                    modifiers: egui::Modifiers::ALT,
                    ..
                }
            );
            back |= matched;
            !matched
        });
    });
    back
}

fn full_width_pane(ui: &mut egui::Ui, height: f32, pane: Pane) -> egui::Ui {
    let size = egui::vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let mut main = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(AREA_ID)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    main.shrink_clip_rect(rect);
    paint_pane_surfaces(&main, [rect, egui::Rect::NOTHING]);
    // Keep the widget scope stable across the split and full-width layouts.
    let pane_id = match pane {
        Pane::List => LIST_PANE_ID,
        Pane::Detail => DETAIL_PANE_ID,
    };
    let mut pane = main.new_child(
        egui::UiBuilder::new()
            .id_salt(pane_id)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    pane.shrink_clip_rect(rect);
    pane.spacing_mut().item_spacing.y = Space::XS;
    pane
}

struct RequestArea<'a> {
    list: ListView<'a>,
    request_table: &'a mut RequestTable,
    detail: &'a mut DetailState,
    session: &'a SessionState,
    save: &'a SaveControls,
}

impl RequestArea<'_> {
    fn show_stacked(
        &mut self,
        ui: &mut egui::Ui,
        rows: Vec<&Exchange>,
        shortcuts_allowed: bool,
        stacked: &mut StackedState,
        actions: &mut Vec<AppAction>,
    ) {
        let layout = MainLayout::Stacked;
        match stacked.pane() {
            Pane::List => {
                let result = self.request_list(ui, rows, shortcuts_allowed, layout, actions);
                if result.opened {
                    stacked.open(result.selected, self.request_table.scroll_offset());
                    ui.ctx().request_repaint();
                }
            }
            Pane::Detail => {
                self.request_detail(
                    ui,
                    self.list.requests.selected,
                    shortcuts_allowed,
                    layout,
                    actions,
                );
            }
        }
    }

    fn request_list(
        &mut self,
        left_ui: &mut egui::Ui,
        rows: Vec<&Exchange>,
        shortcuts_allowed: bool,
        layout: MainLayout,
        actions: &mut Vec<AppAction>,
    ) -> TableResult {
        self.list
            .header(left_ui, self.request_table, !rows.is_empty(), actions);
        let websocket_focused = layout == MainLayout::Split
            && self.detail.tab == DetailTab::WebSocket
            && self.detail.widgets.websocket_has_focus(left_ui.ctx());
        let keys = match (shortcuts_allowed && !websocket_focused, layout) {
            (false, _) => TableKeys::Disabled,
            (true, MainLayout::Split) => TableKeys::Navigate,
            (true, MainLayout::Stacked) => TableKeys::NavigateAndOpen,
        };
        self.list
            .table(left_ui, self.request_table, rows, keys, actions)
    }

    fn request_detail(
        &mut self,
        right_ui: &mut egui::Ui,
        selected: Option<RecordId>,
        shortcuts_allowed: bool,
        layout: MainLayout,
        actions: &mut Vec<AppAction>,
    ) {
        let record = selected.and_then(|id| self.session.service.record(id));
        let detail = DetailView {
            record,
            show_selection_hint: !self.session.records().is_empty(),
            back_to_requests: (layout == MainLayout::Stacked)
                .then_some(self.list.lang.requests().back_to_requests),
            search: self.list.requests.search.active_query().map(AsRef::as_ref),
            tab: self.detail.tab,
            process_filter_active: self.list.requests.process_filter.is_some(),
            body_mode: self.detail.body_mode,
            body_saving: &self.session.body_saving,
            save: self.save,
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
