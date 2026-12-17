//! Back follows explicit screen changes. Row selection, edits and live
//! updates stay within a screen and never add to the history.

use super::stacked::{MainLayout, Pane, StackedState, layout_for};
use super::{AppAction, InspectorApp, MainView};
use crate::detail::detail_tabs::DetailTab;
use crate::map::MapPosition;
use eframe::egui::{self, Event, Key, Modifiers, PointerButton};
use http_inspector_app::analysis::url_map::RequestScope;
use http_inspector_app::content::format::ViewMode;
use http_inspector_app::exchange::RecordId;
use std::collections::{HashSet, VecDeque};

const HISTORY_LIMIT: usize = 64;

enum Position {
    Map(MapPosition),
    Requests {
        selected: Option<RecordId>,
        scope: Option<RequestScope>,
        offset: f32,
        stacked: StackedState,
        tab: DetailTab,
        mode: ViewMode,
    },
}

#[derive(Default)]
pub(super) struct History(VecDeque<Position>);

impl History {
    /// Clears any remembered request selection pointing to a deleted record.
    pub(super) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        for position in &mut self.0 {
            if let Position::Requests { selected, .. } = position
                && selected.is_some_and(|id| removed.contains(&id))
            {
                *selected = None;
            }
        }
    }
}

impl InspectorApp {
    pub(super) fn remember_position(&mut self) {
        let position = match self.layout.main_view {
            MainView::Map => Position::Map(self.map.panel.position()),
            MainView::Requests => Position::Requests {
                selected: self.requests.selected,
                scope: self.requests.map_path_filter.clone(),
                offset: self.request_table.scroll_offset(),
                stacked: self.layout.stacked,
                tab: self.detail.tab,
                mode: self.detail.body_mode,
            },
        };
        let history = &mut self.layout.history.0;
        if history.len() == HISTORY_LIMIT {
            history.pop_front();
        }
        history.push_back(position);
    }

    pub(super) fn switch_view(&mut self, target: MainView) {
        self.dialogs.downloads.close();
        if target != self.layout.main_view {
            self.remember_position();
            self.layout.main_view = target;
            if target == MainView::Requests {
                // Only a direct request link should bypass the list.
                self.layout.stacked = StackedState::List;
            }
        }
    }

    pub(super) fn open_request_link(&mut self, id: RecordId) {
        if self.session.service.record(id).is_none() {
            return;
        }
        self.remember_position();
        self.layout.main_view = MainView::Requests;
        self.requests.selected = Some(id);
        self.layout.stacked = StackedState::FromLink;
    }

    pub(crate) fn show_toolbar_back(&self, width: f32) -> bool {
        self.dialogs.downloads.visible()
            || (!self.layout.history.0.is_empty() && !self.back_to_list(width))
    }

    pub(super) fn back_to_list(&self, width: f32) -> bool {
        self.layout.main_view == MainView::Requests
            && layout_for(width) == MainLayout::Stacked
            && self.layout.stacked.pane() == Pane::Detail
            && (matches!(self.layout.stacked, StackedState::FromList { .. })
                || self.layout.history.0.is_empty())
    }

    pub(super) fn go_back(&mut self) {
        if self.dialogs.downloads.visible() {
            self.dialogs.downloads.back();
            return;
        }
        match self.layout.history.0.pop_back() {
            Some(Position::Map(position)) => {
                self.map.panel.restore(position);
                self.layout.main_view = MainView::Map;
            }
            Some(Position::Requests {
                selected,
                scope,
                offset,
                stacked,
                tab,
                mode,
            }) => {
                self.layout.main_view = MainView::Requests;
                if let Some(scope) = scope {
                    self.requests.show_map_scope(scope, self.session.records());
                } else {
                    self.requests.clear_map_filter();
                }
                self.requests.selected =
                    selected.filter(|&id| self.session.service.record(id).is_some());
                self.layout.stacked = stacked;
                self.detail.tab = tab;
                self.detail.body_mode = mode;
                self.request_table.restore_scroll(offset);
            }
            None => {}
        }
    }

    /// Route back to the frontmost layer. A modal's existing Escape handler
    /// owns its cancellation rules, including nested save confirmations.
    pub(super) fn overlay_back(&mut self, ctx: &egui::Context, body_dialog: bool) {
        if !self.back_pressed(ctx) || self.terminal.has_focus(ctx) {
            return;
        }
        let popup = egui::Popup::is_any_open(ctx);
        ctx.input_mut(|input| input.events.retain(|event| !is_back_event(event)));
        if popup {
            egui::Popup::close_all(ctx);
        } else if body_dialog
            || self.dialogs.har.is_open()
            || self.dialogs.hls.is_open()
            || self.dialogs.dash.is_open()
            || self.dialogs.delete_domains.is_open()
        {
            ctx.input_mut(|input| {
                input.events.push(Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            });
        } else {
            self.detail.replay_back();
        }
    }

    fn back_pressed(&self, ctx: &egui::Context) -> bool {
        // Escape can surrender TextEdit focus before the app sees the key.
        ctx.input(|input| input.events.iter().any(is_back_event))
            && !self
                .layout
                .focused_input
                .is_some_and(|id| ctx.memory(|m| m.had_focus_last_frame(id)))
            && ctx
                .memory(egui::Memory::focused)
                .is_none_or(|id| egui::TextEdit::load_state(ctx, id).is_none())
    }

    pub(super) fn back_shortcut(&self, ui: &egui::Ui) -> Option<AppAction> {
        let action = if self.dialogs.downloads.visible() {
            AppAction::Back
        } else if self.back_to_list(ui.available_width()) {
            AppAction::BackToRequests
        } else if !self.layout.history.0.is_empty() {
            AppAction::Back
        } else {
            return None;
        };
        self.back_pressed(ui.ctx()).then_some(action)
    }
}

fn is_back_event(event: &Event) -> bool {
    match event {
        Event::PointerButton {
            button: PointerButton::Extra1,
            pressed: true,
            ..
        } => true,
        Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
            ..
        } => match key {
            Key::Escape | Key::BrowserBack => modifiers.is_none(),
            Key::ArrowLeft => *modifiers == Modifiers::ALT,
            Key::OpenBracket => {
                modifiers.mac_cmd && !modifiers.alt && !modifiers.shift && !modifiers.ctrl
            }
            _ => false,
        },
        _ => false,
    }
}
