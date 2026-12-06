mod controller;
mod dialogs;
pub(super) mod state;
mod status_bar;

pub(super) use controller::AppAction;

use self::state::{
    DetailState, Dialogs, LayoutState, MainView, MapState, RequestsState, SessionState,
};
use crate::detail::detail_tabs::DetailTab;
use crate::detail::detail_view::DetailView;
use crate::i18n::Language;
use crate::map::{MapAction, MapPanel, MapSubView};
use crate::requests::{filter::ListView, request_table::RequestTable};
use crate::style::fonts;
use crate::style::theme::{self, Palette};
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth};
use crate::terminal::TerminalPanel;

use eframe::egui;
use http_inspector_app::exchange::Exchange;

pub(super) use http_inspector_app::session::MAX_RECORDS;
pub(crate) fn main() -> eframe::Result {
    init_tracing();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(Layout::WINDOW)
            .with_min_inner_size(Layout::MIN_WINDOW),
        ..eframe::NativeOptions::default()
    };
    eframe::run_native(
        http_inspector_app::exchange::APP_NAME,
        options,
        Box::new(|context| {
            fonts::configure_fonts(&context.egui_ctx);
            Ok(Box::new(InspectorApp::new(&context.egui_ctx)))
        }),
    )
}

use tracing_subscriber::EnvFilter;

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let _subscriber_already_set = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .try_init()
        .is_err();
}

pub(super) struct InspectorApp {
    pub(super) session: SessionState,
    pub(super) requests: RequestsState,
    request_table: RequestTable,
    pub(super) detail: DetailState,
    pub(super) map: MapState,
    pub(super) dialogs: Dialogs,
    pub(super) layout: LayoutState,
    pub(super) terminal: TerminalPanel,
    /// Tests drive frames through the app's own context.
    #[cfg(test)]
    context: egui::Context,
}

impl InspectorApp {
    fn new(context: &egui::Context) -> Self {
        let layout = LayoutState::new(context);
        let session = SessionState::new(crate::dialogs::background_task::wake(context));
        let mut app = Self {
            session,
            requests: RequestsState::new(context),
            request_table: RequestTable::new(),
            detail: DetailState::default(),
            map: MapState::new(),
            dialogs: Dialogs::new(),
            layout,
            terminal: TerminalPanel::default(),
            #[cfg(test)]
            context: context.clone(),
        };
        app.start_proxy();
        app
    }
}

impl eframe::App for InspectorApp {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        theme::clear_color(visuals)
    }

    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        self.render_ui(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.detail.widgets.stop_audio();
        self.terminal.close();
    }
}

impl InspectorApp {
    /// Renders one frame of the inspector inside `ui`.
    pub(super) fn render_ui(&mut self, ui: &mut egui::Ui) {
        // The closing frame still belongs to the dialog that received the input.
        let body_dialog_open = self.session.body_saving.dialog_is_open();
        let dialog_open = body_dialog_open
            || self.dialogs.har.is_open()
            || self.dialogs.hls.is_open()
            || self.detail.replay_is_open();
        self.terminal.take_input(ui.ctx());
        self.update(ui.ctx());
        let actions = self.view(ui, body_dialog_open, dialog_open);
        self.detail.widgets.finish_frame();
        self.dispatch(ui.ctx(), actions);
    }

    /// Retained records that pass the list's filters, in arrival order.
    pub(crate) fn filtered_records(&self) -> Vec<&Exchange> {
        self.requests.filtered_records(self.session.records())
    }

    pub(crate) const fn language(&self) -> crate::i18n::Language {
        self.layout.language.language()
    }

    fn view(
        &mut self,
        ui: &mut egui::Ui,
        body_dialog_open: bool,
        dialog_open: bool,
    ) -> Vec<AppAction> {
        let mut actions = Vec::new();
        self.dialog_actions(ui.ctx(), body_dialog_open, &mut actions);
        let shortcuts_allowed = !dialog_open
            && request_shortcuts_allowed(ui.ctx())
            && !self.terminal.has_focus(ui.ctx());
        let viewport_height = ui.available_height();
        let mut pending_map_action: Option<MapAction> = None;
        egui::ScrollArea::vertical()
            .id_salt("window-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Bands and panes meet at their 1px lines, with no gaps.
                ui.spacing_mut().item_spacing.y = 0.0;
                let top = ui.cursor().top();
                self.toolbar(ui, dialog_open, &mut actions);
                self.notices(ui, &mut actions);
                let used = ui.cursor().top() - top;
                let space = viewport_height - used - Layout::STATUS_BAR_HEIGHT;
                let terminal_height = self.terminal.docked_height(space);
                let height = main_height(
                    viewport_height,
                    used,
                    Layout::STATUS_BAR_HEIGHT + terminal_height,
                );
                let shown = match self.layout.main_view {
                    MainView::Requests => {
                        Some(self.request_area(ui, height, shortcuts_allowed, &mut actions))
                    }
                    MainView::Map => {
                        if let Some(action) = self.map_area(ui, height, shortcuts_allowed) {
                            pending_map_action = Some(action);
                        }
                        None
                    }
                };
                if terminal_height > 0.0 {
                    self.terminal_area(ui, terminal_height, space, &mut actions);
                }
                self.status_bar(ui, shown, &mut actions);
            });

        actions.extend(pending_map_action.map(AppAction::Map));
        actions
    }

    /// Requests and details are clipped to disjoint panes.
    fn request_area(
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
        split_panes(
            ui,
            height,
            &mut self.layout.detail_share,
            ("main-area", "main-split", "requests-pane", "details-pane"),
            lang,
            |left_ui, right_ui| {
                requests.header(left_ui, &mut self.request_table, actions);
                let websocket_focused = self.detail.tab == DetailTab::WebSocket
                    && self.detail.widgets.websocket_has_focus(left_ui.ctx());
                let selected = requests
                    .table(
                        left_ui,
                        &mut self.request_table,
                        rows,
                        shortcuts_allowed && !websocket_focused,
                        actions,
                    )
                    .or(self.requests.selected);
                let record = selected.and_then(|id| self.session.service.record(id));
                let detail = DetailView {
                    record,
                    show_selection_hint: !self.session.records().is_empty(),
                    search: self.requests.search.active_query().map(AsRef::as_ref),
                    tab: self.detail.tab,
                    process_filter_active: self.requests.process_filter.is_some(),
                    body_mode: self.detail.body_mode,
                    body_saving: &self.session.body_saving,
                    field_menu_enabled: self.requests.search.field_menu_enabled(),
                    lang,
                };
                detail.show(
                    right_ui,
                    &mut self.detail.widgets,
                    shortcuts_allowed,
                    actions,
                );
            },
        );
        shown
    }

    /// The docked terminal pane between the main area and the status bar.
    fn terminal_area(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        space: f32,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = self.language();
        let current = self.shell_target();
        actions.extend(
            self.terminal
                .show(ui, height, space, current.as_ref(), lang)
                .map(AppAction::Terminal),
        );
    }

    /// Map main area: split tree + detail panes in Tree sub-view, or full-width
    /// relationship graph canvas (with an optional docked right legend pane) in
    /// Graph sub-view. The pane header holds the view tabs and the map actions.
    fn map_area(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        shortcuts_allowed: bool,
    ) -> Option<MapAction> {
        let lang = self.language();
        let save_busy = self.dialogs.save.is_busy();
        if self.map.panel.sub_view == MapSubView::Graph {
            return self.map_graph_area(ui, height, save_busy, lang);
        }

        let mut share = self.layout.detail_share;
        let action = split_panes(
            ui,
            height,
            &mut share,
            (
                "map-main-area",
                "map-split",
                "map-tree-pane",
                "map-detail-pane",
            ),
            lang,
            |left_ui, right_ui| {
                let header = self.map.panel.header(
                    left_ui,
                    self.session.analysis().url_map(),
                    save_busy,
                    lang,
                );
                self.map.panel.tree_filters(left_ui, lang);
                self.map.panel.show_tree_pane(
                    left_ui,
                    self.session.analysis().url_map(),
                    shortcuts_allowed,
                    lang,
                );
                let detail = self.map.panel.show_detail_pane(
                    right_ui,
                    self.session.analysis().url_map(),
                    self.session.records(),
                    self.session.analysis().endpoint_schemas(),
                    lang,
                );
                detail.or(header)
            },
        );
        self.layout.detail_share = share;
        action
    }

    fn map_graph_area(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        save_busy: bool,
        lang: Language,
    ) -> Option<MapAction> {
        let size = egui::vec2(ui.available_width(), height);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let mut main = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("map-graph-area")
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        main.shrink_clip_rect(rect);
        main.spacing_mut().item_spacing.y = 0.0;
        paint_pane_surfaces(&main, [rect, egui::Rect::NOTHING]);
        let action = self.map.panel.header(
            &mut main,
            self.session.analysis().url_map(),
            save_busy,
            lang,
        );
        let body_rect =
            egui::Rect::from_min_max(egui::pos2(rect.left(), main.cursor().top()), rect.max);
        let url_map = self.session.analysis().url_map();
        if self.map.panel.legend_open && can_dock_graph_legend(body_rect.width()) {
            let mut legend_width = self.map.panel.legend_width;
            split_graph_legend(
                &mut main,
                body_rect,
                &mut legend_width,
                lang,
                |canvas_ui, legend_ui| {
                    self.map.panel.show_graph_pane(canvas_ui, url_map, lang);
                    MapPanel::show_graph_legend(legend_ui, lang);
                },
            );
            self.map.panel.legend_width = legend_width;
        } else {
            let mut canvas_ui = main.new_child(
                egui::UiBuilder::new()
                    .id_salt("map-graph-canvas")
                    .max_rect(body_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            canvas_ui.shrink_clip_rect(body_rect);
            self.map
                .panel
                .show_graph_pane(&mut canvas_ui, url_map, lang);
        }
        action
    }
}

/// Fills content panes one surface above the window chrome around them.
fn paint_pane_surfaces(ui: &egui::Ui, panes: [egui::Rect; 2]) {
    let fill = Palette::of(ui).surfaces.pane;
    for pane in panes {
        ui.painter().rect_filled(pane, Radius::PANE, fill);
    }
}

fn read_dragged_right_width(
    main: &egui::Ui,
    rect: egui::Rect,
    split_id: egui::Id,
    bounds: (f32, f32),
) -> Option<f32> {
    let prev = main.ctx().read_response(split_id)?;
    if !(prev.dragged() || prev.drag_stopped()) {
        return None;
    }
    let pointer = prev.interact_pointer_pos()?;
    let (min_right, max_right) = bounds;
    Some((rect.right() - pointer.x).clamp(min_right, max_right))
}

fn render_split_rect<R>(
    main: &mut egui::Ui,
    rect: egui::Rect,
    splitter: Splitter,
    right_width: f32,
    pane_ids: (&str, &str),
    render: impl FnOnce(&mut egui::Ui, &mut egui::Ui) -> R,
) -> R {
    let split_x = (rect.right() - right_width)
        .round()
        .clamp(rect.left(), rect.right());
    // The 1px splitter line occupies [split_x, split_x + 1).
    let left_rect = egui::Rect::from_min_max(rect.min, egui::pos2(split_x, rect.max.y));
    let right_rect = egui::Rect::from_min_max(
        egui::pos2(
            (split_x + StrokeWidth::STRUCTURAL).min(rect.right()),
            rect.min.y,
        ),
        rect.max,
    );

    let mut left_ui = main.new_child(
        egui::UiBuilder::new()
            .id_salt(pane_ids.0)
            .max_rect(left_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    left_ui.shrink_clip_rect(left_rect);

    let mut right_ui = main.new_child(
        egui::UiBuilder::new()
            .id_salt(pane_ids.1)
            .max_rect(right_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    right_ui.shrink_clip_rect(right_rect);
    for pane in [&mut left_ui, &mut right_ui] {
        pane.spacing_mut().item_spacing.y = Space::XS;
    }
    paint_pane_surfaces(main, [left_rect, right_rect]);
    let result = render(&mut left_ui, &mut right_ui);

    let line_x = split_x + StrokeWidth::STRUCTURAL / 2.0;
    let handle_rect = egui::Rect::from_x_y_ranges(
        (line_x - Layout::SPLITTER_HIT / 2.0).max(rect.left())
            ..=(line_x + Layout::SPLITTER_HIT / 2.0).min(rect.right()),
        rect.y_range(),
    );
    let handle = main.interact(handle_rect, splitter.id, egui::Sense::drag());
    splitter.announce(&handle);
    if handle.dragged() || handle.dragged_by(egui::PointerButton::Primary) || handle.drag_stopped()
    {
        main.ctx().request_repaint();
    }
    if handle.hovered() || handle.dragged() {
        main.ctx()
            .set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let stroke = theme::divider_stroke(main, &handle);
    main.painter().vline(line_x, rect.y_range(), stroke);
    result
}

/// The drag handle between two panes: its widget id and its language.
#[derive(Clone, Copy)]
struct Splitter {
    id: egui::Id,
    lang: Language,
}

impl Splitter {
    /// Names `handle` so assistive technology reports a separator instead
    /// of an unnamed node.
    fn announce(self, handle: &egui::Response) {
        handle.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Splitter, true, self.lang.shared().resize_panes)
        });
    }
}

fn split_panes<R>(
    ui: &mut egui::Ui,
    height: f32,
    detail_share: &mut f32,
    ids: (&str, &str, &str, &str),
    lang: Language,
    render: impl FnOnce(&mut egui::Ui, &mut egui::Ui) -> R,
) -> R {
    let size = egui::vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let mut main = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(ids.0)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    main.shrink_clip_rect(rect);

    let width = rect.width();
    let split_id = main.make_persistent_id(ids.1);
    if width > 0.0
        && let Some(dragged) =
            read_dragged_right_width(&main, rect, split_id, detail_width_bounds(width))
    {
        *detail_share = (dragged / width).clamp(0.0, 1.0);
    }

    let detail_width = split_detail_width(width, *detail_share);
    render_split_rect(
        &mut main,
        rect,
        Splitter { id: split_id, lang },
        detail_width,
        (ids.2, ids.3),
        render,
    )
}

fn split_graph_legend<R>(
    parent: &mut egui::Ui,
    rect: egui::Rect,
    legend_width: &mut f32,
    lang: Language,
    render: impl FnOnce(&mut egui::Ui, &mut egui::Ui) -> R,
) -> R {
    let mut body = parent.new_child(
        egui::UiBuilder::new()
            .id_salt("map-graph-body")
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    body.shrink_clip_rect(rect);

    let width = rect.width();
    let split_id = body.make_persistent_id("map-graph-legend-split");
    if width > 0.0
        && let Some(dragged) =
            read_dragged_right_width(&body, rect, split_id, graph_legend_width_bounds(width))
    {
        *legend_width = dragged;
    }

    let clamped = graph_legend_width(width, *legend_width);
    render_split_rect(
        &mut body,
        rect,
        Splitter { id: split_id, lang },
        clamped,
        ("map-graph-canvas", "map-graph-legend"),
        render,
    )
}

/// Minimum and maximum width of the right details pane for `total_width`.
fn detail_width_bounds(total_width: f32) -> (f32, f32) {
    let min_detail = Layout::MIN_DETAIL_WIDTH.min((total_width * 0.5).floor());
    let max_detail = (total_width - Layout::MIN_TABLE_WIDTH).max(min_detail);
    (min_detail, max_detail)
}

/// Width of the right details pane for `total_width` and preferred `share`.
fn split_detail_width(total_width: f32, share: f32) -> f32 {
    let (min_detail, max_detail) = detail_width_bounds(total_width);
    (total_width * share).clamp(min_detail, max_detail)
}

/// Minimum and maximum width of the docked graph legend pane (including the
/// 1px structural splitter) for `total_width`, keeping at least
/// [`Layout::GRAPH_CANVAS_MIN`] for the graph canvas.
fn graph_legend_width_bounds(total_width: f32) -> (f32, f32) {
    let max_for_canvas = (total_width - Layout::GRAPH_CANVAS_MIN - StrokeWidth::STRUCTURAL)
        .floor()
        .max(0.0);
    let max_legend = Layout::GRAPH_LEGEND_MAX_WIDTH.min(max_for_canvas);
    let min_legend = Layout::GRAPH_LEGEND_MIN_WIDTH.min(max_legend);
    (min_legend, max_legend)
}

/// Whether `total_width` has room for both the minimum graph canvas and a
/// readable docked legend pane without collapsing the pane to a 0px strip.
fn can_dock_graph_legend(total_width: f32) -> bool {
    let (_, max_legend) = graph_legend_width_bounds(total_width);
    max_legend >= Layout::GRAPH_LEGEND_MIN_WIDTH
}

/// Width of the docked graph legend pane for `total_width` and `preferred`.
fn graph_legend_width(total_width: f32, preferred: f32) -> f32 {
    let (min_legend, max_legend) = graph_legend_width_bounds(total_width);
    preferred.clamp(min_legend, max_legend)
}

/// Height left for the request list and details once the controls above and
/// the status bar below are placed, but never less than [`Layout::MIN_MAIN_HEIGHT`].
fn main_height(viewport: f32, above: f32, below: f32) -> f32 {
    (viewport - above - below)
        .floor()
        .max(Layout::MIN_MAIN_HEIGHT)
}

pub(super) fn request_shortcuts_allowed(ctx: &egui::Context) -> bool {
    let focused = ctx.memory(egui::Memory::focused);
    !egui::Popup::is_any_open(ctx)
        && focused.is_none_or(|id| egui::TextEdit::load_state(ctx, id).is_none())
}

#[cfg(test)]
mod layout_tests;
