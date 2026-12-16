//! URL Map panel: Tree view (host -> path hierarchy) and Relationship Graph view.

mod detail_header;
mod detail_pane;
mod endpoint_cache;
mod endpoint_table;
mod endpoint_view;
mod graph_pane;
mod graph_selection;
mod header_controls;
mod legend_pane;
mod multi_detail;
mod navigation;
mod node_summary;
mod recent_requests;
mod tree_pane;

pub(crate) use detail_pane::RecordMatchCache;
pub(crate) use navigation::{MapDestination, MapPosition};

use crate::dialogs::save::{SaveControls, SaveMenuAction};
use crate::i18n::Language;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, StrokeWidth};
use graph_pane::GraphViewport;

use crate::workbench::{chrome, controls};
use std::collections::{HashMap, HashSet};

use eframe::egui;
use http_inspector_app::analysis::endpoint_schema::EndpointSchemas;
use http_inspector_app::analysis::filter::RecordList;
use http_inspector_app::analysis::url_map::{
    ContentTypeFilter, DEFAULT_MAX_GRAPH_DOMAINS, EdgeKind, ForceLayout, PartyFilter, RequestScope,
    SortDirection, StatusFilter, TreeFilter, TreeSortField, UrlMap, ViewNode, ViewNodeKey,
    VisibleRow, build_view_roots, find_view_node, flatten_visible,
};
use http_inspector_app::exchange::{Exchange, RecordId};
pub(super) use http_inspector_app::storage::MapExportFormat;

/// Active sub-view inside the Map tab.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum MapSubView {
    /// Host -> path segment tree with inline metrics and right detail pane.
    #[default]
    Tree,
    /// Force-directed domain relationship graph (`Referer`, `Origin`, `Redirect`).
    Graph,
}

/// Actions emitted by [`MapPanel`] for [`crate::InspectorApp`] to handle.
#[derive(Clone, Debug)]
pub(super) enum MapAction {
    Navigate(MapDestination),
    /// Set the host query shared by the Map toolbar and Tree projection.
    SetHostQuery(String),
    /// Fit the relationship graph viewport to the displayed hosts matching the
    /// active host query.
    FitGraphMatches,
    /// Filter the Requests view to a node's subtree or one endpoint and switch to it.
    ShowInRequests(RequestScope),
    /// Append a field term to the Requests filter and switch to it.
    AppendRequestFilter(String),
    /// Show only requests matching a field term, clearing filters that could
    /// hide them, and switch to Requests.
    ShowRequestsOnly(String),
    /// Select a specific retained exchange and switch to the Requests view.
    SelectRequest(RecordId),
    /// Save an exported representation into the configured `Save directory`.
    Export(MapExportFormat),
    /// Change the shared save directory from the export menu.
    SaveMenu(SaveMenuAction),
    /// Copy an exported representation to the clipboard.
    Copy(MapExportFormat),
    /// Clear captured records and the URL map.
    ClearAll,
}

/// Inputs needed to render the Map detail pane for the currently selected node.
pub(super) struct DetailInput<'a> {
    pub(super) map: &'a UrlMap,
    pub(super) records: &'a RecordList<Exchange>,
    pub(super) schemas: &'a EndpointSchemas,
    pub(super) shortcuts_allowed: bool,
    pub(super) lang: Language,
}

/// Edge visibility flags for the relationship graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct EdgeVisibility {
    pub(super) referer: bool,
    pub(super) origin: bool,
    pub(super) redirect: bool,
}

impl Default for EdgeVisibility {
    fn default() -> Self {
        Self {
            referer: true,
            origin: true,
            redirect: true,
        }
    }
}

impl EdgeVisibility {
    pub(super) const fn allows(self, kind: EdgeKind) -> bool {
        match kind {
            EdgeKind::Referer => self.referer,
            EdgeKind::Origin => self.origin,
            EdgeKind::Redirect => self.redirect,
        }
    }
}

/// UI state and cached view projection for the URL Map tab.
pub(super) struct MapPanel {
    pub(super) sub_view: MapSubView,
    pub(super) filter: TreeFilter,
    pub(super) sort: TreeSortField,
    pub(super) direction: SortDirection,
    pub(super) selected: Option<ViewNodeKey>,
    expanded_overrides: HashMap<ViewNodeKey, bool>,
    cached_roots: Vec<ViewNode>,
    cached_rows: Vec<VisibleRow>,
    cached_version: u64,
    cached_filter: TreeFilter,
    cached_sort: TreeSortField,
    cached_direction: SortDirection,
    graph_match_version: u64,
    graph_match_query: String,
    graph_matching_hosts: HashSet<String>,
    unfiltered_roots: Vec<ViewNode>,
    unfiltered_version: u64,
    unfiltered_filter: TreeFilter,
    unfiltered_sort: TreeSortField,
    unfiltered_direction: SortDirection,
    rows_dirty: bool,
    tree_offset: egui::Vec2,
    restore_tree_offset: Option<egui::Vec2>,
    keyboard_scroll_to: Option<usize>,
    reveal_selected: bool,
    page_rows: usize,
    layout: ForceLayout,
    activity: graph_pane::Activity,
    viewport: GraphViewport,
    edge_visibility: EdgeVisibility,
    graph_selection: graph_selection::GraphSelection,
    graph_menu: graph_pane::GraphMenu,
    drag_mode: Option<graph_pane::DragMode>,
    space_pan: graph_pane::SpacePanState,
    fit_selection: graph_pane::FitRequest,
    pub(super) legend_open: bool,
    pub(super) legend_width: f32,
    detail_match_cache: RecordMatchCache,
    endpoint_cache: endpoint_cache::EndpointCache,
    endpoint_table: endpoint_table::EndpointTableState,
    projection_generation: u64,
}

impl Default for MapPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl MapPanel {
    pub(crate) fn host_query(&self) -> &str {
        &self.filter.host_query
    }

    pub(crate) const fn is_graph_view(&self) -> bool {
        matches!(self.sub_view, MapSubView::Graph)
    }

    pub(crate) fn set_host_query(&mut self, query: String) {
        self.filter.host_query = query;
        if self.filter.host_query.trim().is_empty()
            && matches!(self.fit_selection, graph_pane::FitRequest::Matches)
        {
            self.fit_selection = graph_pane::FitRequest::None;
        }
    }

    pub(crate) fn request_fit_matches(&mut self) {
        if self.is_graph_view() && !self.filter.host_query.trim().is_empty() {
            self.fit_selection = graph_pane::FitRequest::Matches;
        }
    }
    pub(super) fn new() -> Self {
        Self {
            sub_view: MapSubView::Tree,
            filter: TreeFilter::default(),
            sort: TreeSortField::Name,
            direction: SortDirection::Asc,
            selected: None,
            expanded_overrides: HashMap::new(),
            cached_roots: Vec::new(),
            cached_rows: Vec::new(),
            cached_version: u64::MAX,
            cached_filter: TreeFilter::default(),
            cached_sort: TreeSortField::Name,
            cached_direction: SortDirection::Asc,
            graph_match_version: u64::MAX,
            graph_match_query: String::new(),
            graph_matching_hosts: HashSet::new(),
            unfiltered_roots: Vec::new(),
            unfiltered_version: u64::MAX,
            unfiltered_filter: TreeFilter::default(),
            unfiltered_sort: TreeSortField::Name,
            unfiltered_direction: SortDirection::Asc,
            rows_dirty: true,
            tree_offset: egui::Vec2::ZERO,
            restore_tree_offset: None,
            keyboard_scroll_to: None,
            reveal_selected: false,
            page_rows: 10,
            activity: graph_pane::Activity::default(),
            layout: ForceLayout::new(DEFAULT_MAX_GRAPH_DOMAINS),
            viewport: GraphViewport::default(),
            edge_visibility: EdgeVisibility::default(),
            graph_selection: graph_selection::GraphSelection::default(),
            graph_menu: graph_pane::GraphMenu::default(),
            drag_mode: None,
            space_pan: graph_pane::SpacePanState::default(),
            fit_selection: graph_pane::FitRequest::None,
            legend_open: true,
            legend_width: Layout::GRAPH_LEGEND_DEFAULT_WIDTH,
            detail_match_cache: RecordMatchCache::default(),
            endpoint_cache: endpoint_cache::EndpointCache::default(),
            endpoint_table: endpoint_table::EndpointTableState::default(),
            projection_generation: 0,
        }
    }

    /// Resets transient selection, caches, and graph state after `Clear`.
    pub(super) fn clear(&mut self) {
        self.selected = None;
        self.expanded_overrides.clear();
        self.cached_roots.clear();
        self.cached_rows.clear();
        self.unfiltered_roots.clear();
        self.cached_version = u64::MAX;
        self.graph_match_version = u64::MAX;
        self.graph_matching_hosts.clear();
        self.unfiltered_version = u64::MAX;
        self.rows_dirty = true;
        self.detail_match_cache.clear();
        self.endpoint_cache.clear();
        self.endpoint_table.clear();
        self.projection_generation = self.projection_generation.wrapping_add(1);
        self.tree_offset = egui::Vec2::ZERO;
        self.restore_tree_offset = None;
        self.keyboard_scroll_to = None;
        self.reveal_selected = false;
        self.graph_selection.clear();
        self.drag_mode = None;
        self.space_pan = graph_pane::SpacePanState::default();
        self.fit_selection = graph_pane::FitRequest::None;
        self.layout = ForceLayout::new(self.layout.max_domains());
        self.activity = graph_pane::Activity::default();
        self.viewport.reset();
    }

    /// Returns the currently configured top-N domain limit for graph exports.
    pub(super) const fn max_graph_domains(&self) -> usize {
        self.layout.max_domains()
    }

    /// Reports whether ID folding is currently active.
    pub(super) const fn fold_ids(&self) -> bool {
        self.filter.fold_ids
    }

    /// Rebuilds the cached projected tree and flattened rows only when inputs changed.
    pub(super) fn ensure_projection(&mut self, map: &UrlMap) {
        let needs_rebuild = self.cached_version != map.version()
            || self.cached_filter != self.filter
            || self.cached_sort != self.sort
            || self.cached_direction != self.direction;

        if needs_rebuild {
            self.cached_roots = build_view_roots(map, &self.filter, self.sort, self.direction);
            self.cached_version = map.version();
            self.cached_filter = self.filter.clone();
            self.cached_sort = self.sort;
            self.cached_direction = self.direction;
            self.projection_generation = self.projection_generation.wrapping_add(1);
            self.rows_dirty = true;
        }

        if self.rows_dirty {
            let overrides = &self.expanded_overrides;
            self.cached_rows = flatten_visible(&self.cached_roots, &|key, depth| {
                overrides.get(key).copied().unwrap_or(depth == 0)
            });
            self.rows_dirty = false;
        }
    }

    fn ensure_unfiltered_projection(&mut self, map: &UrlMap) {
        let filter = TreeFilter {
            fold_ids: self.filter.fold_ids,
            ..TreeFilter::default()
        };
        if self.unfiltered_version != map.version()
            || self.unfiltered_filter != filter
            || self.unfiltered_sort != self.sort
            || self.unfiltered_direction != self.direction
        {
            self.unfiltered_roots = build_view_roots(map, &filter, self.sort, self.direction);
            self.unfiltered_version = map.version();
            self.unfiltered_filter = filter;
            self.unfiltered_sort = self.sort;
            self.unfiltered_direction = self.direction;
            self.projection_generation = self.projection_generation.wrapping_add(1);
        }
    }

    /// The pane header of the tree or graph pane: the Tree
    /// and Graph tabs on the left and the pane's actions on the right (D22).
    pub(super) fn header(
        &mut self,
        ui: &mut egui::Ui,
        map: &UrlMap,
        save: &SaveControls,
        lang: Language,
    ) -> Option<MapAction> {
        chrome::pane_header(ui, "map-header", |ui| {
            let tab = self.sub_view_tabs(ui, lang);
            if self.sub_view == MapSubView::Graph {
                self.sync_graph_header(map);
            }
            let graph_action_width = 520.0
                + if self.graph_selection.hidden_hosts.is_empty() {
                    0.0
                } else {
                    130.0
                };
            let compact_graph_actions =
                self.sub_view == MapSubView::Graph && ui.available_width() < graph_action_width;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                controls::ghost_style(ui);
                if compact_graph_actions {
                    self.graph_hidden_status(ui, lang);
                    let menu = controls::ghost_menu(
                        ui,
                        crate::workbench::text::menu_label(lang.map().graph_actions),
                        Layout::PANE_BUTTON_HEIGHT,
                        |ui| {
                            self.graph_actions(ui, lang);
                            let export = Self::export_menu(ui, map, save, lang);
                            let clear = ui
                                .button(lang.shared().clear)
                                .clicked()
                                .then_some(MapAction::ClearAll);
                            export.or(clear)
                        },
                    );
                    ui.ctx().accesskit_node_builder(menu.response.id, |node| {
                        node.set_label(lang.map().graph_actions);
                    });
                    return menu.inner.flatten();
                }
                let clear = ui
                    .add(controls::ghost(
                        lang.shared().clear,
                        Layout::PANE_BUTTON_HEIGHT,
                    ))
                    .on_hover_text(lang.map().tooltips.clear_hint)
                    .clicked()
                    .then_some(MapAction::ClearAll);
                let action = Self::export_menu(ui, map, save, lang).or(clear);
                if self.sub_view == MapSubView::Graph {
                    self.graph_actions(ui, lang);
                    self.graph_hidden_status(ui, lang);
                }
                action
            })
            .inner
            .or(tab)
        })
    }

    /// The host filter, filter menus, sort, and expansion of the tree, in
    /// one pane row under the header. Wraps when the pane is narrow.
    pub(super) fn tree_filters(&mut self, ui: &mut egui::Ui, lang: Language) {
        egui::Frame::new()
            .inner_margin(Layout::PANE_ROW_MARGIN)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    controls::ghost_style(ui);
                    ui.spacing_mut().item_spacing = egui::vec2(Space::XS, Space::XS);
                    // Wrap whole controls so a narrow remainder cannot turn
                    // a menu label into a column that hides the tree.
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    self.tree_controls(ui, lang);
                });
            });
        ui.painter().hline(
            ui.max_rect().x_range(),
            ui.cursor().top() - StrokeWidth::STRUCTURAL / 2.0,
            egui::Stroke::new(StrokeWidth::STRUCTURAL, Palette::of(ui).borders.subtle),
        );
    }

    /// Renders the left tree pane (used when `sub_view == MapSubView::Tree`).
    pub(super) fn show_tree_pane(
        &mut self,
        ui: &mut egui::Ui,
        map: &UrlMap,
        shortcuts_allowed: bool,
        lang: Language,
    ) {
        self.ensure_projection(map);
        if self.reveal_selected {
            self.keyboard_scroll_to = self
                .selected
                .as_ref()
                .and_then(|key| self.cached_rows.iter().position(|row| &row.key == key));
            self.reveal_selected = false;
        }
        let tree_shortcuts = shortcuts_allowed && !self.endpoint_table.has_focus(ui.ctx());
        tree_pane::show(self, ui, map, tree_shortcuts, lang);
    }

    /// Renders the right detail pane for the selected tree node.
    pub(super) fn show_detail_pane(
        &mut self,
        ui: &mut egui::Ui,
        input: &DetailInput<'_>,
    ) -> Option<MapAction> {
        if self.sub_view == MapSubView::Graph && self.graph_selection.hosts.len() >= 2 {
            return self.show_multi_detail_pane(ui, input);
        }
        self.ensure_projection(input.map);
        let hidden = self
            .selected
            .as_ref()
            .is_some_and(|key| find_view_node(&self.cached_roots, key).is_none());
        if hidden {
            self.ensure_unfiltered_projection(input.map);
        }
        let selected_node = self.selected.as_ref().and_then(|key| {
            find_view_node(&self.cached_roots, key)
                .or_else(|| find_view_node(&self.unfiltered_roots, key))
        });
        let mut endpoints = detail_pane::Endpoints {
            cache: &mut self.endpoint_cache,
            table: &mut self.endpoint_table,
            schemas: input.schemas,
            stamp: endpoint_cache::ProjectionStamp {
                generation: self.projection_generation,
                unfiltered: hidden,
            },
            shortcuts_allowed: input.shortcuts_allowed,
        };
        let (action, show_in_tree_clicked, command) = detail_pane::show(
            ui,
            &detail_pane::DetailSelection {
                node: selected_node,
                show_empty_selection: self.sub_view == MapSubView::Graph,
                show_in_tree: self.sub_view == MapSubView::Graph,
                show_selection: self.sub_view == MapSubView::Graph
                    && !self.graph_selection.hosts.is_empty(),
            },
            input.records,
            &mut self.detail_match_cache,
            &mut endpoints,
            input.lang,
        );
        if let Some(command) = command {
            self.apply_graph_command(input.map, command);
        }
        if show_in_tree_clicked
            && let Some(host) = self
                .selected
                .as_ref()
                .map(|key| key.origin.host().to_owned())
        {
            return Some(MapAction::Navigate(MapDestination::ShowInTree(host)));
        }
        action
    }

    fn show_multi_detail_pane(
        &mut self,
        ui: &mut egui::Ui,
        input: &DetailInput<'_>,
    ) -> Option<MapAction> {
        self.ensure_unfiltered_projection(input.map);
        let command = multi_detail::header(ui, &self.graph_selection.hosts, input.lang);
        if let Some(command) = command {
            self.apply_graph_command(input.map, command);
        }
        if self.graph_selection.hosts.len() < 2 {
            ui.ctx().request_repaint();
            return None;
        }
        let (action, clicked_host) = multi_detail::show(
            ui,
            &multi_detail::MultiInput {
                graph: input.map.graph(),
                hosts: &self.graph_selection.hosts,
                roots: &self.unfiltered_roots,
                schemas: input.schemas,
                stamp: endpoint_cache::ProjectionStamp {
                    generation: self.projection_generation,
                    unfiltered: true,
                },
                shortcuts_allowed: input.shortcuts_allowed,
                lang: input.lang,
            },
            &mut self.endpoint_cache,
            &mut self.endpoint_table,
        );
        if let Some(host) = clicked_host {
            return Some(MapAction::Navigate(MapDestination::Host(host)));
        }
        action
    }

    /// Renders the interactive domain relationship graph.
    pub(super) fn show_graph_pane(
        &mut self,
        ui: &mut egui::Ui,
        map: &UrlMap,
        field_filters: bool,
        lang: Language,
    ) -> Option<MapAction> {
        self.ensure_graph_matches(map);
        self.activity.update(
            ui.ctx().cumulative_frame_nr(),
            map.graph().version(),
            ui.input(|input| input.time),
        );
        let view = graph_pane::GraphView {
            activity: &self.activity,
            graph: map.graph(),
            visibility: self.edge_visibility,
            matching_hosts: (!self.filter.host_query.trim().is_empty())
                .then_some(&self.graph_matching_hosts),
            field_filters,
            lang,
        };
        let outcome = graph_pane::show(
            ui,
            &view,
            &mut self.layout,
            &mut graph_pane::GraphInteraction {
                selection: &mut self.graph_selection,
                mode: &mut self.drag_mode,
                space_pan: &mut self.space_pan,
                viewport: &mut self.viewport,
                fit_selection: &mut self.fit_selection,
                menu_target: &mut self.graph_menu.target,
            },
        );
        self.graph_menu.show_all_open = outcome.show_all_menu_open;
        if outcome.selection_changed {
            self.sync_graph_detail(map);
        }
        let term = |excluded| {
            crate::requests::filter_menu::exact_hosts_term(&self.graph_menu.target, excluded)
        };
        match outcome.menu? {
            graph_pane::MenuChoice::Command(command) => {
                self.graph_selection
                    .replace(self.graph_menu.target.iter().cloned());
                self.apply_graph_command(map, command);
                None
            }
            graph_pane::MenuChoice::ShowAll => {
                self.graph_selection.show_all();
                None
            }
            graph_pane::MenuChoice::HideInRequests => {
                Some(MapAction::AppendRequestFilter(term(true)))
            }
            graph_pane::MenuChoice::ShowInRequests => {
                Some(MapAction::ShowRequestsOnly(term(false)))
            }
        }
    }

    fn sync_graph_detail(&mut self, map: &UrlMap) {
        let host = self.graph_selection.hosts.iter().next().cloned();
        self.selected = None;
        if self.graph_selection.hosts.len() == 1
            && let Some(host) = host
        {
            self.select_host(map, &host);
        }
    }

    fn ensure_graph_matches(&mut self, map: &UrlMap) {
        if self.graph_match_version == map.version()
            && self.graph_match_query == self.filter.host_query
        {
            return;
        }
        self.graph_matching_hosts = matching_graph_hosts(map, &self.filter.host_query);
        self.graph_match_version = map.version();
        self.graph_match_query.clone_from(&self.filter.host_query);
    }

    /// Renders the docked relationship graph legend panel.
    pub(super) fn show_graph_legend(ui: &mut egui::Ui, lang: Language) {
        legend_pane::show(ui, lang);
    }

    #[cfg(test)]
    pub(super) fn graph_node_coords(&self) -> Vec<(String, f32, f32)> {
        self.layout
            .nodes()
            .iter()
            .map(|node| (node.host.clone(), node.x, node.y))
            .collect()
    }

    #[cfg(test)]
    pub(crate) const fn graph_selected_hosts(&self) -> &std::collections::BTreeSet<String> {
        &self.graph_selection.hosts
    }

    #[cfg(test)]
    pub(crate) fn set_graph_selected_hosts(
        &mut self,
        map: &UrlMap,
        hosts: impl IntoIterator<Item = String>,
    ) {
        self.sub_view = MapSubView::Graph;
        self.graph_selection.replace(hosts);
        self.sync_graph_detail(map);
    }

    #[cfg(test)]
    pub(crate) fn hide_graph_hosts(&mut self, hosts: impl IntoIterator<Item = String>) {
        for host in hosts {
            self.graph_selection.hosts.remove(&host);
            self.graph_selection.hidden_hosts.insert(host);
        }
    }

    #[cfg(test)]
    pub(super) const fn graph_hidden_hosts(&self) -> &std::collections::BTreeSet<String> {
        &self.graph_selection.hidden_hosts
    }

    #[cfg(test)]
    pub(crate) const fn viewport(&self) -> (f32, egui::Vec2) {
        (self.viewport.zoom, self.viewport.pan)
    }

    #[cfg(test)]
    pub(crate) const fn set_viewport(&mut self, zoom: f32, pan: egui::Vec2) {
        self.viewport.zoom = zoom;
        self.viewport.pan = pan;
    }

    #[cfg(test)]
    pub(crate) fn graph_node_screen_pos(&self, rect: egui::Rect, host: &str) -> Option<egui::Pos2> {
        self.layout
            .nodes()
            .iter()
            .find(|node| node.host == host)
            .map(|node| self.viewport.to_screen(rect, node.x, node.y))
    }

    #[cfg(test)]
    pub(super) const fn edge_visibility(&self) -> EdgeVisibility {
        self.edge_visibility
    }

    #[cfg(test)]
    pub(super) const fn set_edge_visibility(&mut self, visibility: EdgeVisibility) {
        self.edge_visibility = visibility;
    }

    #[cfg(test)]
    pub(super) fn dragged_node(&self) -> Option<usize> {
        match self.drag_mode.as_ref() {
            Some(graph_pane::DragMode::Move { positions, .. }) => {
                positions.first().and_then(|(host, _, _)| {
                    self.layout
                        .nodes()
                        .iter()
                        .position(|node| node.host == *host)
                })
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn set_dragged_node(&mut self, node: Option<usize>) {
        self.drag_mode = node
            .and_then(|index| self.layout.nodes().get(index))
            .map(|node| graph_pane::DragMode::Move {
                start: (0.0, 0.0),
                positions: vec![(node.host.clone(), 0.0, 0.0)],
            });
    }

    /// Domains and edges the graph shows, and whether the domain limit hid
    /// some, for the status bar.
    pub(super) fn graph_summary(&self, lang: Language) -> (String, bool) {
        graph_pane::summary_text(
            &self.layout,
            self.edge_visibility,
            &self.graph_selection,
            lang,
        )
    }

    /// Jumps from the relationship graph to the first origin matching `host` in Tree view.
    ///
    /// Keeps active tree filters when a matching origin is already visible in the
    /// projected tree. If `host` exists in `map` but is hidden by the active tree
    /// filters, first clears only `host_query` to preserve matching status,
    /// content-type, and party filters; if still hidden, clears the remaining
    /// blocking filters. If `host` is absent from `map`, leaves active filters
    /// unchanged.
    pub(super) fn jump_to_host(&mut self, map: &UrlMap, host: &str) {
        self.sub_view = MapSubView::Tree;
        self.graph_selection.replace([host.to_owned()]);
        self.ensure_projection(map);

        let mut target_key = self.first_root_for_host(host);
        if target_key.is_none() && map.origins().keys().any(|origin| origin.host() == host) {
            if !self.filter.host_query.is_empty() {
                self.filter.host_query.clear();
                self.ensure_projection(map);
                target_key = self.first_root_for_host(host);
            }

            if target_key.is_none() {
                self.filter.status = StatusFilter::All;
                self.filter.content_type = ContentTypeFilter::All;
                self.filter.party = PartyFilter::All;
                self.ensure_projection(map);
                target_key = self.first_root_for_host(host);
            }
        }

        if let Some(key) = target_key {
            let _ = self.expanded_overrides.insert(key.clone(), true);
            self.selected = Some(key.clone());
            self.rows_dirty = true;
            self.ensure_projection(map);
            self.keyboard_scroll_to = self.cached_rows.iter().position(|row| row.key == key);
        }
    }

    fn select_host(&mut self, map: &UrlMap, host: &str) {
        self.ensure_unfiltered_projection(map);
        if let Some(root) = self
            .unfiltered_roots
            .iter()
            .find(|root| root.key.origin.host() == host)
        {
            self.selected = Some(root.key.clone());
        }
    }

    fn first_root_for_host(&self, host: &str) -> Option<ViewNodeKey> {
        self.cached_roots
            .iter()
            .find(|root| root.key.origin.host() == host)
            .map(|root| root.key.clone())
    }

    pub(super) fn set_expanded(&mut self, key: ViewNodeKey, expanded: bool) {
        let _ = self.expanded_overrides.insert(key, expanded);
        self.rows_dirty = true;
    }

    fn set_all_expanded(&mut self, expanded: bool) {
        let mut keys = HashSet::new();
        collect_branch_keys(&self.cached_roots, &mut keys);
        for key in keys {
            let _ = self.expanded_overrides.insert(key, expanded);
        }
        self.rows_dirty = true;
    }
}

fn matching_graph_hosts(map: &UrlMap, query: &str) -> HashSet<String> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return HashSet::new();
    }
    map.origins()
        .keys()
        .filter(|origin| origin.to_string().to_ascii_lowercase().contains(&needle))
        .map(|origin| origin.host().to_owned())
        .collect()
}

fn collect_branch_keys(nodes: &[ViewNode], out: &mut HashSet<ViewNodeKey>) {
    for node in nodes {
        if !node.children.is_empty() {
            let _ = out.insert(node.key.clone());
            collect_branch_keys(&node.children, out);
        }
    }
}

#[cfg(test)]
mod tests;
