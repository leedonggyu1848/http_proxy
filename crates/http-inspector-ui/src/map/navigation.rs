//! Map destinations reached through tabs and detail links.

use super::{
    MapPanel, MapSubView, TreeFilter, UrlMap, ViewNodeKey, graph_pane,
    graph_selection::GraphSelection,
};

#[derive(Clone, Debug)]
pub(crate) enum MapDestination {
    Tab(MapSubView),
    ShowInTree(String),
    Host(String),
}

pub(crate) struct MapPosition {
    view: MapSubView,
    filter: TreeFilter,
    selected: Option<ViewNodeKey>,
    selection: GraphSelection,
    viewport: graph_pane::GraphViewport,
    tree_offset: eframe::egui::Vec2,
    endpoint: Option<(ViewNodeKey, String)>,
}

impl MapPanel {
    pub(crate) fn position(&self) -> MapPosition {
        MapPosition {
            view: self.sub_view,
            filter: self.filter.clone(),
            selected: self.selected.clone(),
            selection: self.graph_selection.clone(),
            viewport: self.viewport,
            tree_offset: self.tree_offset,
            // Tree view without a selected node lists every endpoint.
            endpoint: if self.selected.is_some()
                || self.graph_selection.hosts.len() > 1
                || self.sub_view == MapSubView::Tree
            {
                self.endpoint_cache.selected_endpoint()
            } else {
                None
            },
        }
    }

    pub(crate) fn restore(&mut self, position: MapPosition) {
        self.sub_view = position.view;
        self.filter = position.filter;
        self.selected = position.selected;
        self.graph_selection = position.selection;
        self.viewport = position.viewport;
        self.reset_interaction();
        if self.sub_view == MapSubView::Tree {
            self.restore_tree_offset = Some(position.tree_offset);
        }
        self.endpoint_cache.restore_selection(position.endpoint);
    }

    pub(crate) fn navigate(&mut self, map: &UrlMap, target: MapDestination) {
        self.reset_interaction();
        match target {
            MapDestination::Tab(view) => {
                if view == MapSubView::Tree {
                    if self.graph_selection.hosts.len() > 1 {
                        self.selected = None;
                        self.graph_selection.hosts.clear();
                    }
                    self.reveal_selected = self.selected.is_some();
                }
                self.sub_view = view;
            }
            MapDestination::ShowInTree(host) => self.jump_to_host(map, &host),
            MapDestination::Host(host) => {
                self.graph_selection.replace([host]);
                self.sync_graph_detail(map);
            }
        }
    }

    fn reset_interaction(&mut self) {
        self.drag_mode = None;
        self.space_pan = graph_pane::SpacePanState::default();
        self.fit_selection = graph_pane::FitRequest::None;
        self.restore_tree_offset = None;
        self.keyboard_scroll_to = None;
        self.reveal_selected = false;
    }
}
