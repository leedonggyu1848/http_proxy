//! Interactive force-directed domain relationship graph rendered directly with
//! [`egui::Painter`].

mod activity;
mod viewport;

pub(super) use activity::Activity;

pub(super) use viewport::GraphViewport;

use super::{EdgeVisibility, graph_selection::GraphSelection, header_controls::GraphCommand};
use crate::i18n::{self, Language, map::GraphMenuItem};
use crate::style::fonts;
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth, ThemeTokens};
use crate::workbench::controls;
use eframe::egui::{self, Align2, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use http_inspector_app::analysis::url_map::{
    EdgeKind, ForceLayout, GraphEdge, GraphNode, RelationshipGraph, STEPS_PER_FRAME,
};
use std::collections::{BTreeSet, HashSet};

const WHEEL_ZOOM_RATE: f32 = 0.0015;

/// Inputs describing how to render the relationship graph.
pub(super) struct GraphView<'a> {
    pub(super) activity: &'a Activity,
    pub(super) graph: &'a RelationshipGraph,
    pub(super) visibility: EdgeVisibility,
    pub(super) matching_hosts: Option<&'a HashSet<String>>,
    /// Whether the Requests filter accepts field terms (regex mode is off).
    pub(super) field_filters: bool,
    pub(super) lang: Language,
}

/// A choice from the canvas context menu. It applies to the hosts fixed in
/// [`GraphInteraction::menu_target`] when the menu opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MenuChoice {
    Command(GraphCommand),
    ShowAll,
    HideInRequests,
    ShowInRequests,
    DeleteFromSession,
}

/// Context menu state kept between frames.
#[derive(Default)]
pub(super) struct GraphMenu {
    /// Hosts the open menu acts on, fixed when it opened; empty for blank
    /// canvas.
    pub(super) target: BTreeSet<String>,
    /// The blank-canvas menu with **Show all** was open last frame.
    pub(super) show_all_open: bool,
}

/// What one graph frame changed.
pub(super) struct GraphOutcome {
    pub(super) selection_changed: bool,
    pub(super) menu: Option<MenuChoice>,
    /// The blank-canvas menu, which holds **Show all**, is open.
    pub(super) show_all_menu_open: bool,
}

/// The pointer's purpose is fixed when a drag begins.
pub(super) enum DragMode {
    Pan,
    Marquee {
        start: Pos2,
        initial: BTreeSet<String>,
        additive: bool,
    },
    Move {
        start: (f32, f32),
        positions: Vec<(String, f32, f32)>,
    },
}

#[derive(Clone, Copy, Default)]
pub(super) enum SpacePanState {
    #[default]
    Ready,
    Blocked,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum FitRequest {
    #[default]
    None,
    Selection,
    Matches,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NodeEmphasis {
    Active,
    Matched,
    Default,
    Dimmed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct NodeStyle {
    fill: Color32,
    stroke: Stroke,
    text: Color32,
}

pub(super) struct GraphInteraction<'a> {
    pub(super) selection: &'a mut GraphSelection,
    pub(super) mode: &'a mut Option<DragMode>,
    pub(super) space_pan: &'a mut SpacePanState,
    pub(super) viewport: &'a mut GraphViewport,
    pub(super) fit_selection: &'a mut FitRequest,
    /// Hosts the open context menu acts on; empty for blank canvas.
    pub(super) menu_target: &'a mut BTreeSet<String>,
}

#[derive(Clone, Copy)]
struct VisiblePositions<'a> {
    positions: &'a [(Pos2, f32)],
    shown: &'a [bool],
}

struct GraphMasks<'a> {
    activity: &'a Activity,
    emphasis: &'a [NodeEmphasis],
    shown: &'a [bool],
}

/// Renders the relationship graph and reports its selection change and
/// context menu choice.
#[allow(
    clippy::too_many_lines,
    reason = "one graph frame keeps input and painting in order"
)]
pub(super) fn show(
    ui: &mut egui::Ui,
    view: &GraphView<'_>,
    layout: &mut ForceLayout,
    interaction: &mut GraphInteraction<'_>,
) -> GraphOutcome {
    let GraphView {
        activity,
        graph,
        visibility,
        matching_hosts,
        lang,
        ..
    } = *view;
    update_space_pan(ui, interaction.space_pan);
    let selection = &mut *interaction.selection;
    let drag_mode = &mut *interaction.mode;
    let viewport = &mut *interaction.viewport;
    let previous = selection.hosts.clone();
    sync_layout(ui, graph, layout, selection, drag_mode.as_ref());

    if layout.nodes().is_empty() {
        *interaction.fit_selection = FitRequest::None;
        ui.centered_and_justified(|ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(lang.map().no_relationships).weak()).wrap(),
            );
        });
        return GraphOutcome {
            selection_changed: previous != selection.hosts,
            menu: None,
            show_all_menu_open: false,
        };
    }

    let available = ui
        .available_size()
        .max(Vec2::splat(Layout::GRAPH_CANVAS_MIN));
    let (rect, response) = ui.allocate_exact_size(available, Sense::click_and_drag());
    let painter = ui.painter().with_clip_rect(rect);
    match *interaction.fit_selection {
        FitRequest::None => {}
        FitRequest::Selection => {
            fit_hosts(layout, rect, viewport, |node| {
                selection.hosts.contains(&node.host) && !selection.hidden_hosts.contains(&node.host)
            });
            *interaction.fit_selection = FitRequest::None;
        }
        FitRequest::Matches => {
            if let Some(hosts) = matching_hosts {
                fit_hosts(layout, rect, viewport, |node| {
                    hosts.contains(&node.host) && !selection.hidden_hosts.contains(&node.host)
                });
            }
            *interaction.fit_selection = FitRequest::None;
        }
    }
    handle_zoom(ui, rect, &response, viewport);

    let mut positions = node_positions(layout, rect, *viewport);
    let visible = visible_nodes(layout.nodes(), &selection.hidden_hosts);

    let drag_finished = response.drag_stopped();
    handle_drag(
        ui,
        rect,
        &response,
        &positions,
        &visible,
        &mut DragInteraction {
            layout,
            selection,
            mode: drag_mode,
            viewport,
            space_pan: *interaction.space_pan,
        },
    );
    if response.double_clicked()
        && let Some(pos) = response.interact_pointer_pos()
        && hit_test(&positions, &visible, pos).is_none()
    {
        viewport.reset();
    }
    for (position, node) in positions.iter_mut().zip(layout.nodes()) {
        position.0 = viewport.to_screen(rect, node.x, node.y);
    }
    let hovered = response
        .hover_pos()
        .and_then(|pos| hit_test(&positions, &visible, pos));

    let canvas_nodes = VisiblePositions {
        positions: &positions,
        shown: &visible,
    };
    handle_selection_click(
        ui,
        &response,
        layout,
        canvas_nodes,
        selection,
        drag_finished,
    );
    let (menu, show_all_menu_open) = context_menu(
        &response,
        layout,
        canvas_nodes,
        selection,
        interaction.menu_target,
        view,
    );

    let emphasis = node_emphases(layout.nodes(), hovered, &selection.hosts, matching_hosts);
    let masks = GraphMasks {
        activity,
        emphasis: &emphasis,
        shown: &visible,
    };
    paint_edges(&painter, layout.edges(), &positions, visibility, &masks);
    paint_nodes(
        &NodeCanvas {
            painter: &painter,
            rect,
        },
        layout.nodes(),
        &positions,
        &masks,
    );
    paint_marquee(&painter, rect, &response, drag_mode.as_ref());

    show_hover_tooltip(ui, view, layout, &response, hovered, drag_mode.as_ref());

    GraphOutcome {
        selection_changed: previous != selection.hosts,
        menu,
        show_all_menu_open,
    }
}

fn sync_layout(
    ui: &egui::Ui,
    graph: &RelationshipGraph,
    layout: &mut ForceLayout,
    selection: &mut GraphSelection,
    drag_mode: Option<&DragMode>,
) {
    layout.sync(graph);
    selection.retain_visible(layout.nodes().iter().map(|node| node.host.as_str()));
    if drag_mode.is_none() && !layout.is_settled() && layout.step(STEPS_PER_FRAME) {
        ui.ctx().request_repaint();
    }
}

fn update_space_pan(ui: &egui::Ui, state: &mut SpacePanState) {
    if ui.input(|input| input.key_pressed(egui::Key::Space)) {
        *state = if crate::app::request_shortcuts_allowed(ui.ctx()) {
            SpacePanState::Ready
        } else {
            SpacePanState::Blocked
        };
    } else if !ui.input(|input| input.key_down(egui::Key::Space)) {
        *state = SpacePanState::Ready;
    }
}

fn show_hover_tooltip(
    ui: &egui::Ui,
    view: &GraphView<'_>,
    layout: &ForceLayout,
    response: &egui::Response,
    hovered: Option<usize>,
    drag_mode: Option<&DragMode>,
) {
    if let Some(idx) = hovered
        && let Some(node) = layout.nodes().get(idx)
    {
        if drag_mode.is_none() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let tooltip = format_node_tooltip(view.graph, node, view.lang);
        let _ = response.clone().on_hover_text(tooltip);
    }
}

fn handle_selection_click(
    ui: &egui::Ui,
    response: &egui::Response,
    layout: &ForceLayout,
    canvas: VisiblePositions<'_>,
    selection: &mut GraphSelection,
    drag_finished: bool,
) {
    if response.clicked() && !drag_finished {
        let host = response
            .interact_pointer_pos()
            .and_then(|pos| hit_test(canvas.positions, canvas.shown, pos))
            .and_then(|idx| layout.nodes().get(idx))
            .map(|node| node.host.clone());
        match host {
            Some(host) if click_is_additive(ui, response) => {
                selection.toggle(host);
            }
            Some(host) => selection.replace([host]),
            None => selection.hosts.clear(),
        }
    }
    if !selection.hosts.is_empty()
        && crate::app::request_shortcuts_allowed(ui.ctx())
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        selection.hosts.clear();
    }
}

/// Opens the canvas context menu on a secondary click. A selected node keeps
/// the whole selection as the target, another node replaces the selection,
/// and blank canvas only offers **Show all** while domains are hidden.
/// Also reports whether the blank-canvas menu is open.
fn context_menu(
    response: &egui::Response,
    layout: &ForceLayout,
    canvas: VisiblePositions<'_>,
    selection: &mut GraphSelection,
    target: &mut BTreeSet<String>,
    view: &GraphView<'_>,
) -> (Option<MenuChoice>, bool) {
    let opened = response.secondary_clicked();
    if opened {
        let host = response
            .interact_pointer_pos()
            .and_then(|pos| hit_test(canvas.positions, canvas.shown, pos))
            .and_then(|idx| layout.nodes().get(idx))
            .map(|node| node.host.clone());
        *target = selection.context_target(host);
    }
    let has_hidden = !selection.hidden_hosts.is_empty();
    let open = if opened {
        Some(egui::SetOpenCommand::Bool(!target.is_empty() || has_hidden))
    } else if response.clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    let shown = egui::Popup::context_menu(response)
        .open_memory(open)
        .show(|ui| {
            controls::ghost_style(ui);
            if target.is_empty() {
                show_all_item(ui, view.lang)
            } else {
                node_items(ui, target.len(), view)
            }
        });
    let blank_open = shown.is_some() && target.is_empty();
    (shown.and_then(|shown| shown.inner), blank_open)
}

fn show_all_item(ui: &mut egui::Ui, lang: Language) -> Option<MenuChoice> {
    if ui.add(controls::menu_item(lang.map().show_all)).clicked() {
        ui.close();
        return Some(MenuChoice::ShowAll);
    }
    None
}

fn node_items(ui: &mut egui::Ui, count: usize, view: &GraphView<'_>) -> Option<MenuChoice> {
    let lang = view.lang;
    for item in GraphMenuItem::ALL {
        if item == GraphMenuItem::DeleteFromSession {
            ui.separator();
        }
        let (choice, enabled) = match item {
            GraphMenuItem::HideInGraph => (MenuChoice::Command(GraphCommand::Hide), true),
            GraphMenuItem::ShowOnly => (MenuChoice::Command(GraphCommand::Isolate), true),
            GraphMenuItem::HideInRequests => (MenuChoice::HideInRequests, view.field_filters),
            GraphMenuItem::ShowInRequests => (MenuChoice::ShowInRequests, true),
            GraphMenuItem::DeleteFromSession => (MenuChoice::DeleteFromSession, true),
        };
        let label = i18n::map::graph_menu_label(lang, item, count);
        let response = ui.add_enabled(enabled, controls::menu_item(label.as_str()));
        let response = if item == GraphMenuItem::HideInRequests {
            response.on_disabled_hover_text(lang.requests().tooltips.field_filter_needs_text)
        } else {
            response
        };
        if response.clicked() {
            ui.close();
            return Some(choice);
        }
    }
    None
}

fn click_is_additive(ui: &egui::Ui, response: &egui::Response) -> bool {
    ui.input(|input| {
        let modifiers = input
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                } if response.rect.contains(*pos) => Some(*modifiers),
                _ => None,
            })
            .unwrap_or(input.modifiers);
        modifiers.shift || modifiers.command
    })
}

fn paint_marquee(
    painter: &egui::Painter,
    rect: Rect,
    response: &egui::Response,
    drag_mode: Option<&DragMode>,
) {
    if let Some(DragMode::Marquee { start, .. }) = drag_mode
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let marquee = Rect::from_two_pos(*start, pointer).intersect(rect);
        let tokens = ThemeTokens::for_theme(painter.ctx().theme());
        painter.rect_filled(marquee, 0.0, tokens.surfaces.selected);
        painter.rect_stroke(
            marquee,
            0.0,
            Stroke::new(StrokeWidth::GRAPH_ACTIVE, tokens.accent.primary),
            egui::StrokeKind::Inside,
        );
    }
}

fn node_emphases(
    nodes: &[GraphNode],
    hovered: Option<usize>,
    selected_hosts: &BTreeSet<String>,
    matching_hosts: Option<&HashSet<String>>,
) -> Vec<NodeEmphasis> {
    nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let is_active = hovered == Some(index) || selected_hosts.contains(&node.host);
            node_emphasis(is_active, matching_hosts, &node.host)
        })
        .collect()
}

fn node_emphasis(
    is_active: bool,
    matching_hosts: Option<&HashSet<String>>,
    host: &str,
) -> NodeEmphasis {
    if is_active {
        NodeEmphasis::Active
    } else if let Some(hosts) = matching_hosts {
        if hosts.contains(host) {
            NodeEmphasis::Matched
        } else {
            NodeEmphasis::Dimmed
        }
    } else {
        NodeEmphasis::Default
    }
}

fn node_style(tokens: &ThemeTokens, emphasis: NodeEmphasis) -> NodeStyle {
    match emphasis {
        NodeEmphasis::Active => NodeStyle {
            fill: tokens.surfaces.pane,
            stroke: active_stroke(tokens),
            text: tokens.text.primary,
        },
        NodeEmphasis::Matched => NodeStyle {
            fill: tokens.surfaces.pane.blend(tokens.surfaces.cross_highlight),
            stroke: inactive_node_stroke(tokens),
            text: tokens.text.primary,
        },
        NodeEmphasis::Default => NodeStyle {
            fill: tokens.surfaces.pane,
            stroke: inactive_node_stroke(tokens),
            text: tokens.text.secondary,
        },
        NodeEmphasis::Dimmed => NodeStyle {
            fill: tokens.surfaces.pane,
            stroke: dimmed_node_stroke(tokens),
            text: dimmed_node_text(tokens),
        },
    }
}

fn visible_nodes(nodes: &[GraphNode], hidden_hosts: &BTreeSet<String>) -> Vec<bool> {
    nodes
        .iter()
        .map(|node| !hidden_hosts.contains(&node.host))
        .collect()
}

fn fit_hosts(
    layout: &ForceLayout,
    rect: Rect,
    viewport: &mut GraphViewport,
    include: impl Fn(&GraphNode) -> bool,
) {
    let mut points = layout.nodes().iter().filter(|node| include(node));
    let Some(first) = points.next() else { return };
    let mut bounds = Rect::from_min_max(Pos2::new(first.x, first.y), Pos2::new(first.x, first.y));
    for node in points {
        bounds.extend_with(Pos2::new(node.x, node.y));
    }
    let max_requests = layout
        .nodes()
        .iter()
        .map(|node| node.request_count)
        .max()
        .unwrap_or(1)
        .max(1);
    let radius = layout
        .nodes()
        .iter()
        .filter(|node| include(node))
        .map(|node| node_radius(node, max_requests))
        .fold(0.0, f32::max);
    viewport.fit_bounds(rect, bounds, radius + Space::MD);
}

fn handle_zoom(ui: &egui::Ui, rect: Rect, response: &egui::Response, viewport: &mut GraphViewport) {
    if let Some(pointer) = response.hover_pos() {
        let (scroll_y, pinch) = ui.input(|input| (input.smooth_scroll_delta.y, input.zoom_delta()));
        if (pinch - 1.0).abs() > f32::EPSILON {
            viewport.zoom_at(rect, pointer, pinch);
        } else if scroll_y != 0.0 {
            viewport.zoom_at(
                rect,
                pointer,
                (scroll_y.clamp(-1000.0, 1000.0) * WHEEL_ZOOM_RATE).exp(),
            );
        }
        if scroll_y != 0.0 {
            ui.input_mut(|input| input.smooth_scroll_delta.y = 0.0);
        }
    }
}

fn node_positions(layout: &ForceLayout, rect: Rect, viewport: GraphViewport) -> Vec<(Pos2, f32)> {
    let max_requests = layout
        .nodes()
        .iter()
        .map(|node| node.request_count)
        .max()
        .unwrap_or(1)
        .max(1);
    layout
        .nodes()
        .iter()
        .map(|node| {
            (
                viewport.to_screen(rect, node.x, node.y),
                node_radius(node, max_requests),
            )
        })
        .collect()
}

/// Domains shown, edges shown, and whether the domain limit hid some, for
/// the status bar.
pub(super) fn summary_text(
    layout: &ForceLayout,
    visibility: EdgeVisibility,
    selection: &GraphSelection,
    lang: Language,
) -> (String, bool) {
    let visible = visible_nodes(layout.nodes(), &selection.hidden_hosts);
    let shown = visible.iter().filter(|&&shown| shown).count();
    let total = layout.total_domains();
    let status_total = if total > layout.nodes().len() {
        total
    } else {
        shown
    };
    let total_edges = layout.edges().len();
    let visible_edges = layout
        .edges()
        .iter()
        .filter(|edge| edge_is_visible(edge, visibility, &visible))
        .count();
    (
        i18n::toolbar::graph_count(lang, shown, status_total, visible_edges, total_edges),
        total > layout.nodes().len(),
    )
}

/// How an edge kind is drawn when it is not on the active path: Referer
/// solid, Origin dashed 3-3, Redirect dotted (D19).
pub(super) const fn edge_dash(kind: EdgeKind) -> Option<(f32, f32)> {
    match kind {
        EdgeKind::Referer => None,
        EdgeKind::Origin => Some((Layout::GRAPH_DASH, Layout::GRAPH_DASH)),
        EdgeKind::Redirect => Some((StrokeWidth::GRAPH_ACTIVE, Layout::GRAPH_DASH)),
    }
}

/// Stroke of an inactive graph edge and its swatch in [`super::legend_pane`].
pub(super) const fn inactive_edge_stroke(tokens: &ThemeTokens) -> Stroke {
    Stroke {
        width: StrokeWidth::GRAPH_EDGE,
        color: tokens.text.muted,
    }
}

/// Stroke of an inactive node outline and its swatch in [`super::legend_pane`].
pub(super) const fn inactive_node_stroke(tokens: &ThemeTokens) -> Stroke {
    Stroke {
        width: StrokeWidth::STRUCTURAL,
        color: tokens.text.muted,
    }
}

fn dimmed_edge_stroke(tokens: &ThemeTokens) -> Stroke {
    Stroke::new(
        StrokeWidth::GRAPH_EDGE,
        tokens.text.muted.gamma_multiply(0.55),
    )
}

fn dimmed_node_stroke(tokens: &ThemeTokens) -> Stroke {
    Stroke::new(
        StrokeWidth::STRUCTURAL,
        tokens.text.muted.gamma_multiply(0.55),
    )
}

fn dimmed_node_text(tokens: &ThemeTokens) -> Color32 {
    tokens
        .text
        .secondary
        .lerp_to_gamma(tokens.surfaces.pane, 0.20)
}

/// Stroke of an active node outline and edges touching an active node (D19).
pub(super) const fn active_stroke(tokens: &ThemeTokens) -> Stroke {
    Stroke {
        width: StrokeWidth::GRAPH_ACTIVE,
        color: tokens.accent.primary,
    }
}

/// Edge kind visibility toggles in the graph's **Edges ▼** menu.
///
/// Swatches and descriptions live in [`super::legend_pane`] so the menu and
/// the legend panel do not repeat the same samples (S15).
pub(super) fn edges_menu(ui: &mut egui::Ui, visibility: &mut EdgeVisibility, lang: Language) {
    let text = lang.map();
    for (shown, label) in [
        (&mut visibility.referer, text.referer),
        (&mut visibility.origin, text.origin_cors),
        (&mut visibility.redirect, text.redirect),
    ] {
        ui.checkbox(shown, label);
    }
}

struct DragInteraction<'a> {
    layout: &'a mut ForceLayout,
    selection: &'a mut GraphSelection,
    mode: &'a mut Option<DragMode>,
    viewport: &'a mut GraphViewport,
    space_pan: SpacePanState,
}

fn handle_drag(
    ui: &egui::Ui,
    rect: Rect,
    response: &egui::Response,
    positions: &[(Pos2, f32)],
    visible: &[bool],
    drag: &mut DragInteraction<'_>,
) {
    let DragInteraction {
        layout,
        selection,
        mode: drag_mode,
        viewport,
        space_pan,
    } = drag;
    let drag_mode = &mut **drag_mode;
    if response.drag_started()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let start = pos - response.total_drag_delta().unwrap_or_default();
        *drag_mode = if matches!(*space_pan, SpacePanState::Ready)
            && ui.input(|input| input.key_down(egui::Key::Space))
            && crate::app::request_shortcuts_allowed(ui.ctx())
        {
            Some(DragMode::Pan)
        } else if let Some(index) = hit_test(positions, visible, start)
            && let Some(node) = layout.nodes().get(index)
        {
            let host = &node.host;
            if !selection.hosts.contains(host) {
                selection.replace([host.clone()]);
            }
            let positions = layout
                .nodes()
                .iter()
                .enumerate()
                .filter(|(_, node)| selection.hosts.contains(&node.host))
                .map(|(_, node)| (node.host.clone(), node.x, node.y))
                .collect();
            Some(DragMode::Move {
                start: viewport.to_graph(rect, start),
                positions,
            })
        } else {
            Some(DragMode::Marquee {
                start,
                initial: selection.hosts.clone(),
                additive: ui.input(|input| input.modifiers.shift),
            })
        };
    }
    if response.dragged() {
        match drag_mode.as_mut() {
            Some(DragMode::Move { start, positions }) => {
                if let Some(pos) = response.interact_pointer_pos() {
                    move_group(layout, rect, pos, **viewport, *start, positions);
                }
            }
            Some(DragMode::Pan) => viewport.pan_by(rect, response.drag_delta()),
            Some(DragMode::Marquee { .. }) | None => {}
        }
    }
    if matches!(drag_mode.as_ref(), Some(DragMode::Pan)) {
        ui.ctx().set_cursor_icon(if response.dragged() {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        });
    } else if response.hovered()
        && matches!(*space_pan, SpacePanState::Ready)
        && ui.input(|input| input.key_down(egui::Key::Space))
        && crate::app::request_shortcuts_allowed(ui.ctx())
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    finish_drag(
        rect,
        response,
        VisiblePositions {
            positions,
            shown: visible,
        },
        layout,
        selection,
        drag_mode,
    );
}

fn move_group(
    layout: &mut ForceLayout,
    rect: Rect,
    pointer: Pos2,
    viewport: GraphViewport,
    start: (f32, f32),
    positions: &[(String, f32, f32)],
) {
    let current = viewport.to_graph(rect, pointer);
    let desired = (current.0 - start.0, current.1 - start.1);
    let visible: Vec<_> = positions
        .iter()
        .filter_map(|(host, x, y)| {
            layout
                .nodes()
                .iter()
                .position(|node| node.host == *host)
                .map(|index| (index, *x, *y))
        })
        .collect();
    let delta = clamp_group_delta(&visible, desired);
    for (index, x, y) in visible {
        layout.move_node(index, x + delta.0, y + delta.1);
    }
}

fn finish_drag(
    rect: Rect,
    response: &egui::Response,
    canvas: VisiblePositions<'_>,
    layout: &ForceLayout,
    selection: &mut GraphSelection,
    drag_mode: &mut Option<DragMode>,
) {
    if !response.drag_stopped() {
        return;
    }
    if let Some(DragMode::Marquee {
        start,
        initial,
        additive,
    }) = drag_mode.as_ref()
        && let Some(end) = response.interact_pointer_pos()
    {
        let marquee = Rect::from_two_pos(*start, end).intersect(rect);
        selection.marquee(
            layout
                .nodes()
                .iter()
                .zip(canvas.positions)
                .zip(canvas.shown)
                .filter(|(_, shown)| **shown)
                .map(|((node, &(center, radius)), _)| (node.host.clone(), center, radius)),
            marquee,
            *additive,
            initial,
        );
    }
    *drag_mode = None;
}

fn clamp_group_delta(positions: &[(usize, f32, f32)], desired: (f32, f32)) -> (f32, f32) {
    let min_x = positions
        .iter()
        .map(|&(_, x, _)| -0.95 - x)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_x = positions
        .iter()
        .map(|&(_, x, _)| 0.95 - x)
        .fold(f32::INFINITY, f32::min);
    let min_y = positions
        .iter()
        .map(|&(_, _, y)| -0.95 - y)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_y = positions
        .iter()
        .map(|&(_, _, y)| 0.95 - y)
        .fold(f32::INFINITY, f32::min);
    (desired.0.clamp(min_x, max_x), desired.1.clamp(min_y, max_y))
}

/// Edges touching an active node are 1.5px `accent.primary` solid lines;
/// every other edge is a 1.25px `text.muted` line in its kind's dash
/// pattern (D19).
fn paint_edges(
    painter: &egui::Painter,
    edges: &[GraphEdge],
    positions: &[(Pos2, f32)],
    visibility: EdgeVisibility,
    masks: &GraphMasks<'_>,
) {
    let tokens = ThemeTokens::for_theme(painter.ctx().theme());
    let visible: Vec<&GraphEdge> = edges
        .iter()
        .filter(|edge| edge_is_visible(edge, visibility, masks.shown))
        .collect();
    let is_active = |edge: &GraphEdge| {
        masks.emphasis.get(edge.from) == Some(&NodeEmphasis::Active)
            || masks.emphasis.get(edge.to) == Some(&NodeEmphasis::Active)
    };
    // Active edges are drawn last so that they stay on top.
    let mut order: Vec<usize> = (0..visible.len()).collect();
    order.sort_by_key(|&idx| visible.get(idx).is_some_and(|edge| is_active(edge)));
    for idx in order {
        let Some(edge) = visible.get(idx) else {
            continue;
        };
        let (Some(&(from_pos, from_r)), Some(&(to_pos, to_r))) =
            (positions.get(edge.from), positions.get(edge.to))
        else {
            continue;
        };
        let only_dimmed = masks.emphasis.get(edge.from) == Some(&NodeEmphasis::Dimmed)
            && masks.emphasis.get(edge.to) == Some(&NodeEmphasis::Dimmed);
        let (stroke, dash) = if is_active(edge) {
            (active_stroke(&tokens), None)
        } else if only_dimmed {
            (dimmed_edge_stroke(&tokens), edge_dash(edge.kind))
        } else {
            (inactive_edge_stroke(&tokens), edge_dash(edge.kind))
        };
        let stroke = if only_dimmed && !is_active(edge) {
            stroke
        } else {
            masks.activity.stroke(
                painter.ctx(),
                edge.activity_version,
                stroke,
                tokens.accent.primary,
            )
        };
        if edge.from == edge.to {
            let loop_center =
                Pos2::new(from_pos.x, from_pos.y - from_r - Layout::GRAPH_LOOP_OFFSET);
            painter.circle_stroke(loop_center, Layout::GRAPH_LOOP_RADIUS, stroke);
            continue;
        }
        let delta = to_pos - from_pos;
        let distance = delta.length();
        if distance <= from_r + to_r + Layout::GRAPH_EDGE_CLEARANCE {
            continue;
        }
        let dir = delta / distance;
        let perp = Vec2::new(-dir.y, dir.x);

        // Separate parallel edges between the same unordered node pair so every
        // edge kind (Referer, Origin, Redirect) remains visible simultaneously.
        let pair = (edge.from.min(edge.to), edge.from.max(edge.to));
        let siblings = visible
            .iter()
            .filter(|other| (other.from.min(other.to), other.from.max(other.to)) == pair)
            .count();
        let rank = visible
            .iter()
            .take(idx)
            .filter(|other| (other.from.min(other.to), other.from.max(other.to)) == pair)
            .count();
        #[allow(clippy::cast_precision_loss, reason = "small count of parallel edges")]
        let shift = (siblings.saturating_sub(1) as f32).mul_add(-0.5, rank as f32)
            * Layout::GRAPH_EDGE_SEPARATION;
        let offset = perp * shift;

        let start = from_pos + dir * (from_r + Space::XXS) + offset;
        let end = to_pos - dir * (to_r + Layout::GRAPH_ARROW_TIP_PADDING) + offset;

        match dash {
            Some((dash, gap)) => paint_dashed_line(painter, start, end, stroke, dash, gap),
            None => {
                painter.line_segment([start, end], stroke);
            }
        }
        paint_arrowhead(painter, end, dir, stroke.color);
    }
}

fn edge_is_visible(edge: &GraphEdge, visibility: EdgeVisibility, shown: &[bool]) -> bool {
    visibility.allows(edge.kind)
        && shown.get(edge.from).copied().unwrap_or_default()
        && shown.get(edge.to).copied().unwrap_or_default()
}

pub(super) fn paint_dashed_line(
    painter: &egui::Painter,
    start: Pos2,
    end: Pos2,
    stroke: Stroke,
    dash: f32,
    gap: f32,
) {
    let stride = dash + gap;
    let delta = end - start;
    let total = delta.length();
    if total <= f32::EPSILON {
        return;
    }
    let dir = delta / total;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positive segment count along finite screen line"
    )]
    let steps = (total / stride).ceil() as usize;
    for step in 0..steps {
        #[allow(
            clippy::cast_precision_loss,
            reason = "dash index along finite screen line"
        )]
        let t = step as f32 * stride;
        let seg_end = (t + dash).min(total);
        painter.line_segment([start + dir * t, start + dir * seg_end], stroke);
    }
}

pub(super) fn paint_arrowhead(painter: &egui::Painter, tip: Pos2, dir: Vec2, color: Color32) {
    let perp = Vec2::new(-dir.y, dir.x);
    let base = tip - dir * Layout::GRAPH_ARROW_LENGTH;
    let left = base + perp * Layout::GRAPH_ARROW_HALF_WIDTH;
    let right = base - perp * Layout::GRAPH_ARROW_HALF_WIDTH;
    painter.add(egui::Shape::convex_polygon(
        vec![tip, left, right],
        color,
        Stroke::NONE,
    ));
}

struct NodeCanvas<'a> {
    painter: &'a egui::Painter,
    rect: Rect,
}

/// Nodes are circles on the pane: inactive ones outlined in 1px
/// `text.muted` with `text.secondary` labels, active ones in 1.5px
/// `accent.primary` with `text.primary` labels. When a host query is active,
/// matching nodes fill with `surfaces.cross_highlight` and `text.primary`
/// labels while unmatched nodes dim their outline and text. Third-party
/// domains have a dashed outline (D19, D21).
fn paint_nodes(
    canvas: &NodeCanvas<'_>,
    nodes: &[GraphNode],
    positions: &[(Pos2, f32)],
    masks: &GraphMasks<'_>,
) {
    let painter = canvas.painter;
    let tokens = ThemeTokens::for_theme(painter.ctx().theme());
    let pane_fill = tokens.surfaces.pane;
    let (label_font, count_font) = fonts::graph_fonts();
    let mut placed_labels: Vec<Rect> = Vec::with_capacity(nodes.len());
    // Active nodes place labels first, followed by matched/default over dimmed.
    let mut order: Vec<usize> = (0..nodes.len())
        .filter(|&index| masks.shown.get(index).copied().unwrap_or_default())
        .collect();
    order.sort_by_key(|&index| match masks.emphasis.get(index).copied() {
        Some(NodeEmphasis::Active) => 2_u8,
        Some(NodeEmphasis::Matched | NodeEmphasis::Default) | None => 1,
        Some(NodeEmphasis::Dimmed) => 0,
    });
    for index in order.into_iter().rev() {
        let (Some(node), Some(&(center, radius))) = (nodes.get(index), positions.get(index)) else {
            continue;
        };
        let emphasis = masks
            .emphasis
            .get(index)
            .copied()
            .unwrap_or(NodeEmphasis::Default);
        let style = node_style(&tokens, emphasis);
        let is_active = emphasis == NodeEmphasis::Active;
        let is_dimmed = emphasis == NodeEmphasis::Dimmed;
        painter.circle_filled(center, radius, style.fill);
        let stroke = if is_dimmed {
            style.stroke
        } else {
            masks.activity.stroke(
                painter.ctx(),
                node.activity_version,
                style.stroke,
                tokens.accent.primary,
            )
        };
        if node.third_party {
            paint_dashed_circle(painter, center, radius, stroke);
        } else {
            painter.circle_stroke(center, radius, stroke);
        }
        let _ = painter.text(
            center,
            Align2::CENTER_CENTER,
            node.request_count.to_string(),
            count_font.clone(),
            style.text,
        );

        let galley = painter.layout_no_wrap(node.host.clone(), label_font.clone(), style.text);
        let label_size = galley.size();
        let half_w = label_size.x * 0.5;
        let label_x = center.x.clamp(
            canvas.rect.left() + half_w + Space::XS,
            canvas.rect.right() - half_w - Space::XS,
        );
        let preferred_y = center.y + radius + Space::XS;
        let label_y = if preferred_y + label_size.y <= canvas.rect.bottom() - Space::XS {
            preferred_y
        } else {
            (center.y - radius - label_size.y - Space::XS).max(canvas.rect.top() + Space::XS)
        };
        let label_rect = Rect::from_min_size(Pos2::new(label_x - half_w, label_y), label_size);

        // Skip labels that would overlap one already placed, unless active.
        let overlaps = placed_labels
            .iter()
            .any(|existing| existing.expand(Space::XXS).intersects(label_rect));
        if !overlaps || is_active {
            // The pane color under the label keeps edges from crossing it.
            painter.rect_filled(
                label_rect.expand2(Layout::GRAPH_LABEL_PADDING),
                Radius::PANE,
                pane_fill,
            );
            painter.galley(label_rect.min, galley, style.text);
            placed_labels.push(label_rect);
        }
    }
}

pub(super) fn paint_dashed_circle(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    stroke: Stroke,
) {
    const SEGMENTS: usize = 16;
    let step = std::f32::consts::TAU / 16.0;
    for i in 0..SEGMENTS {
        if i % 2 == 1 {
            continue;
        }
        #[allow(clippy::cast_precision_loss, reason = "small fixed dash segment index")]
        let a0 = i as f32 * step;
        let a1 = step.mul_add(0.8, a0);
        let p0 = Pos2::new(
            radius.mul_add(a0.cos(), center.x),
            radius.mul_add(a0.sin(), center.y),
        );
        let p1 = Pos2::new(
            radius.mul_add(a1.cos(), center.x),
            radius.mul_add(a1.sin(), center.y),
        );
        painter.line_segment([p0, p1], stroke);
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "node radius scaling from request count"
)]
fn node_radius(node: &GraphNode, max_requests: u64) -> f32 {
    let numerator = (node.request_count.max(1) as f32).ln_1p();
    let denominator = (max_requests.max(1) as f32).ln_1p().max(1.0);
    let t = (numerator / denominator).clamp(0.0, 1.0);
    t.mul_add(
        Layout::GRAPH_MAX_NODE_RADIUS - Layout::GRAPH_MIN_NODE_RADIUS,
        Layout::GRAPH_MIN_NODE_RADIUS,
    )
}

fn hit_test(positions: &[(Pos2, f32)], shown: &[bool], pointer: Pos2) -> Option<usize> {
    positions
        .iter()
        .enumerate()
        .rev()
        .find(|(index, (center, radius))| {
            shown.get(*index).copied().unwrap_or_default()
                && center.distance(pointer) <= radius + Space::XS
        })
        .map(|(index, _)| index)
}

fn format_node_tooltip(graph: &RelationshipGraph, node: &GraphNode, lang: Language) -> String {
    let bytes = graph
        .domains()
        .get(&node.host)
        .map_or(0, |summary| summary.total_bytes);
    let outgoing = graph
        .domain_edges()
        .keys()
        .filter(|key| key.from_host == node.host)
        .count();
    let incoming = graph
        .domain_edges()
        .keys()
        .filter(|key| key.to_host == node.host)
        .count();
    i18n::map::graph_node_tooltip(
        lang,
        i18n::map::GraphNodeSummary {
            host: &node.host,
            site: &node.site,
            third_party: node.third_party,
            request_count: node.request_count,
            error_count: node.error_count,
            total_bytes: bytes,
            outgoing,
            incoming,
        },
    )
}

#[cfg(test)]
mod tests;
