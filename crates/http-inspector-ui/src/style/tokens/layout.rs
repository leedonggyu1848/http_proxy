//! Fixed sizes of the workbench layout, size limits, and table column widths.

use eframe::egui;

use super::scale::{Space, TypeScale};

/// Bounds a dimension after reserving space for the surrounding UI.
pub(crate) struct SizeLimit {
    margin: f32,
    min: f32,
    max: f32,
}

impl SizeLimit {
    const fn new(margin: f32, min: f32, max: f32) -> Self {
        Self { margin, min, max }
    }

    pub(crate) fn fit(&self, available: f32) -> f32 {
        (available - self.margin).clamp(self.min, self.max)
    }
}

/// Fixed and minimum widths of the request list columns in points.
pub(crate) struct RequestColumns {
    pub(crate) method: f32,
    pub(crate) path_min: f32,
    pub(crate) path_compact: SizeLimit,
    pub(crate) status_wide: f32,
    pub(crate) status_compact: f32,
    pub(crate) kind: f32,
    pub(crate) size: f32,
    pub(crate) duration: f32,
    pub(crate) method_min: f32,
    pub(crate) path_resize_min: f32,
    pub(crate) status_min: f32,
    pub(crate) kind_min: f32,
    pub(crate) size_min: f32,
    pub(crate) duration_min: f32,
}

/// Fixed and minimum widths of the HLS variant table columns in points.
pub(crate) struct HlsVariantColumns {
    pub(crate) quality: f32,
    pub(crate) bitrate: f32,
    pub(crate) status: f32,
    pub(crate) playlist_min: f32,
}

/// Fixed and minimum widths of the HLS segment table columns in points.
pub(crate) struct HlsSegmentColumns {
    pub(crate) index: f32,
    pub(crate) duration: f32,
    pub(crate) status: f32,
    pub(crate) name_min: f32,
}

/// Fixed and minimum widths of the DASH video and audio representation tables in points.
pub(crate) struct DashTrackColumns {
    pub(crate) lead: f32,
    pub(crate) bitrate: f32,
    pub(crate) codec_min: f32,
    pub(crate) id: f32,
}

/// Fixed and minimum widths of the WebSocket frame table columns in points.
pub(crate) struct WebSocketColumns {
    pub(crate) time: f32,
    pub(crate) direction: f32,
    pub(crate) kind: f32,
    pub(crate) size: f32,
    pub(crate) data_min: f32,
}

/// Fixed and minimum widths of the recent-request rows in the Map detail pane.
pub(crate) struct RecentRequestColumns {
    pub(crate) method: f32,
    pub(crate) status: f32,
    pub(crate) path_min: f32,
    pub(crate) time: f32,
}

/// Fixed and minimum widths of the endpoint table in the Map detail pane.
pub(crate) struct EndpointColumns {
    pub(crate) method: f32,
    pub(crate) endpoint_min: f32,
    pub(crate) rate: f32,
    pub(crate) average: f32,
    pub(crate) requests: f32,
    pub(crate) errors: f32,
}

/// Column sizing bounds for the endpoint document parameter table.
pub(crate) struct EndpointParamColumns {
    pub(crate) name_min: f32,
    pub(crate) location: f32,
    pub(crate) type_min: f32,
    pub(crate) type_max: f32,
    pub(crate) presence_min: f32,
    pub(crate) presence_max: f32,
}

/// Column sizing bounds for the endpoint document field and multipart part tables.
pub(crate) struct EndpointFieldColumns {
    pub(crate) field_min: f32,
    pub(crate) type_min: f32,
    pub(crate) type_max: f32,
    pub(crate) presence_min: f32,
    pub(crate) presence_max: f32,
}

/// Fixed sizes of the workbench layout in points.
pub(crate) struct Layout;

impl Layout {
    pub(crate) const TIMELINE_MAX_HEIGHT: f32 = 76.0;
    pub(crate) const TIMELINE_MIN_HEIGHT: f32 = 42.0;
    pub(crate) const TIMELINE_RULER_HEIGHT: f32 = Self::PANE_BUTTON_HEIGHT;
    pub(crate) const TIMELINE_BAR_HEIGHT: f32 = 3.0;
    pub(crate) const TIMELINE_HANDLE_WIDTH: f32 = 2.0;
    pub(crate) const TIMELINE_HANDLE_HIT: f32 = 8.0;
    pub(crate) const TIMELINE_MIN_SELECTION_PX: f32 = 4.0;
    pub(crate) const TIMELINE_MIN_BAR_WIDTH: f32 = 2.0;
    pub(crate) const TIMELINE_LANE_GAP: f32 = 2.0;
    pub(crate) const TIMELINE_TICK_MIN_SPACING: f32 = 90.0;
    pub(crate) const TIMELINE_TICK_LABEL_INSET: f32 = 3.0;
    pub(crate) const TIMELINE_RESET_WIDTH: f32 = 94.0;
    pub(crate) const TIMELINE_MAX_VISIBLE_LANES: u8 = 16;
    /// Height of a table data row.
    pub(crate) const TABLE_ROW_HEIGHT: f32 = 26.0;
    /// Height of a sticky table header.
    pub(crate) const TABLE_HEADER_HEIGHT: f32 = 28.0;
    /// Width of the scrollbar.
    pub(crate) const SCROLLBAR_WIDTH: f32 = 6.0;
    /// Room for the dot or spinner before a status bar entry.
    pub(crate) const STATUS_MARK_WIDTH: f32 = 10.0;
    /// Diameter of a status or category dot.
    pub(crate) const DOT_SIZE: f32 = 6.0;
    /// Width of the left tick that marks a failed status.
    pub(crate) const TICK_WIDTH: f32 = 2.0;
    /// Height of the left tick that marks a failed status.
    pub(crate) const TICK_HEIGHT: f32 = 12.0;
    /// Width of the bar at the left edge of a selected row.
    pub(crate) const SELECTION_BAR_WIDTH: f32 = 2.0;
    /// Height of the toolbar row at the top of the window.
    pub(crate) const TOOLBAR_HEIGHT: f32 = 42.0;
    /// Height of the header at the top of each split pane.
    pub(crate) const PANE_HEADER_HEIGHT: f32 = 28.0;
    /// Height of the status bar at the bottom of the window.
    pub(crate) const STATUS_BAR_HEIGHT: f32 = 24.0;
    /// Width of the pointer target around a 1px splitter line.
    pub(crate) const SPLITTER_HIT: f32 = 5.0;
    /// Height of buttons on the toolbar.
    pub(crate) const TOOLBAR_BUTTON_HEIGHT: f32 = 28.0;
    /// Height of buttons inside a pane, including pane headers.
    pub(crate) const PANE_BUTTON_HEIGHT: f32 = 24.0;
    /// Height of text inputs.
    pub(crate) const INPUT_HEIGHT: f32 = 28.0;
    /// Small line icon, such as the magnifier in the filter input.
    pub(crate) const ICON_SMALL: f32 = 14.0;
    /// Height of the vertical line between toolbar groups.
    pub(crate) const TOOLBAR_SEPARATOR_HEIGHT: f32 = 20.0;
    /// Default share of the window width given to the primary pane (the
    /// request list or the URL tree).
    pub(crate) const PRIMARY_PANE_FRACTION: f32 = 0.62;
    /// Leave room for a body scope, an inline error and an editable query. Narrower windows
    /// move the view switch and the filter to a second toolbar row.
    pub(crate) const TOOLBAR_ONE_ROW_MIN_WIDTH: f32 = 1_200.0;
    /// Padding of a one-line row inside a pane, such as the Map filter row.
    pub(crate) const PANE_ROW_MARGIN: egui::Margin = egui::Margin::symmetric(12, 4);
    /// Padding around the request line at the top of the inspector.
    pub(crate) const REQUEST_LINE_MARGIN: egui::Margin = egui::Margin::symmetric(12, 8);
    /// At most three data lines, while retaining room for the detail tabs.
    pub(crate) const REQUEST_LINE_MAX_HEIGHT: f32 = TypeScale::DATA_LINE_HEIGHT * 3.0;
    /// The request line may use no more than one third of the detail pane height.
    pub(crate) const REQUEST_LINE_HEIGHT_FRACTION: f32 = 1.0 / 3.0;
    /// Width of the time column of the Timing tab, enough for `99999.9 ms…`.
    pub(crate) const TIMING_VALUE_WIDTH: f32 = 96.0;
    /// Width the audio player keeps right of its seek bar for the time and
    /// format: `0:00 / 0:00` in the data font (about 80) and
    /// `MP3 · 44100 Hz · 2 ch` in the status font (about 140), plus the
    /// gaps between them.
    pub(crate) const AUDIO_SEEK_RESERVED_WIDTH: f32 = 260.0;
    /// Narrowest audio seek bar, still long enough to drag to a position in
    /// a narrow inspector.
    pub(crate) const AUDIO_SEEK_MIN_WIDTH: f32 = 120.0;
    /// Padding of a one-line notice under the toolbar.
    pub(crate) const NOTICE_MARGIN: egui::Margin = egui::Margin::symmetric(12, 2);
    /// Width of the request filter input on the toolbar.
    pub(crate) const TOOLBAR_FILTER_WIDTH: SizeLimit = SizeLimit::new(0.0, 120.0, 460.0);
    pub(crate) const DOWNLOAD_WINDOW: [f32; 2] = [960.0, 600.0];
    pub(crate) const WINDOW: [f32; 2] = [1_280.0, 820.0];
    pub(crate) const MIN_WINDOW: [f32; 2] = [640.0, 420.0];
    pub(crate) const MIN_MAIN_HEIGHT: f32 = 280.0;
    /// Height of the docked terminal pane, header included, until the user
    /// drags its top edge.
    pub(crate) const TERMINAL_DEFAULT_HEIGHT: f32 = 260.0;
    /// Smallest docked terminal pane: its header and about five lines.
    pub(crate) const TERMINAL_MIN_HEIGHT: f32 = 120.0;
    pub(crate) const MIN_TABLE_WIDTH: f32 = 320.0;
    pub(crate) const MIN_DETAIL_WIDTH: f32 = 280.0;
    /// Request areas narrower than this show the list or detail at full width.
    pub(crate) const STACKED_LAYOUT_MAX_WIDTH: f32 = 960.0;
    /// Share of the split given to the inspector pane by default.
    pub(crate) const DEFAULT_DETAIL_SHARE: f32 = 1.0 - Self::PRIMARY_PANE_FRACTION;
    /// Height of a tree or key-value row whose value fits on one line.
    pub(crate) const TREE_ROW_HEIGHT: f32 = 24.0;
    /// Indentation of each tree level.
    pub(crate) const TREE_INDENT: f32 = Space::LG;
    /// Expand and collapse chevrons.
    pub(crate) const CHEVRON_SIZE: f32 = 12.0;
    /// Width of a right-aligned count column in a URL map tree row.
    pub(crate) const MAP_COUNT_WIDTH: f32 = 64.0;
    /// Prefer the path to optional party and method labels on narrow tree rows.
    pub(crate) const MAP_LABEL_MIN_WIDTH: f32 = 132.0;
    /// Numeric sort values need space for their time or byte suffix.
    pub(crate) const MAP_METRIC_WIDTH: f32 = 84.0;
    pub(crate) const GRAPH_CANVAS_MIN: f32 = 120.0;
    pub(crate) const GRAPH_CANVAS_PADDING: f32 = 56.0;
    pub(crate) const GRAPH_AXIS_MIN: f32 = 20.0;
    pub(crate) const GRAPH_MIN_NODE_RADIUS: f32 = 12.0;
    pub(crate) const GRAPH_MAX_NODE_RADIUS: f32 = 28.0;
    pub(crate) const GRAPH_ARROW_LENGTH: f32 = 9.0;
    pub(crate) const GRAPH_ARROW_HALF_WIDTH: f32 = 4.5;
    pub(crate) const GRAPH_LOOP_OFFSET: f32 = Space::MD;
    pub(crate) const GRAPH_LOOP_RADIUS: f32 = 10.0;
    pub(crate) const GRAPH_EDGE_CLEARANCE: f32 = 6.0;
    pub(crate) const GRAPH_EDGE_SEPARATION: f32 = 9.0;
    pub(crate) const GRAPH_ARROW_TIP_PADDING: f32 = 3.0;
    /// Dash and gap of a secondary graph path (D19).
    pub(crate) const GRAPH_DASH: f32 = 3.0;
    /// Default width of the docked graph legend panel.
    pub(crate) const GRAPH_LEGEND_DEFAULT_WIDTH: f32 = 260.0;
    /// Minimum preferred width of the docked graph legend panel when space allows.
    pub(crate) const GRAPH_LEGEND_MIN_WIDTH: f32 = 180.0;
    /// Maximum width of the docked graph legend panel.
    pub(crate) const GRAPH_LEGEND_MAX_WIDTH: f32 = 360.0;
    /// Width of the left visual swatch / action key column in the graph legend.
    pub(crate) const GRAPH_LEGEND_SWATCH_WIDTH: f32 = 44.0;
    /// Height of one visual swatch inside the graph legend panel.
    pub(crate) const GRAPH_LEGEND_SWATCH_HEIGHT: f32 = 20.0;
    /// Radius of the standard and large node swatches in the graph legend.
    pub(crate) const GRAPH_LEGEND_NODE_RADIUS: f32 = 7.5;
    /// Radius of the smaller node in the node-size swatch.
    pub(crate) const GRAPH_LEGEND_SMALL_RADIUS: f32 = 3.5;
    /// Radius of the 1st-party and 3rd-party node outline swatches.
    pub(crate) const GRAPH_LEGEND_PARTY_RADIUS: f32 = 6.0;
    /// Radius of the compact node/loop circles in the active and self-loop swatches.
    pub(crate) const GRAPH_LEGEND_COMPACT_RADIUS: f32 = 4.5;
    pub(crate) const GRAPH_LABEL_PADDING: egui::Vec2 = egui::vec2(3.0, 1.0);
    pub(crate) const BODY_MIN_WRAP_TEXT: f32 = 80.0;
    pub(crate) const BODY_LINE_VIEW_HEIGHT: f32 = 480.0;
    pub(crate) const PORT_INPUT_WIDTH: f32 = 56.0;
    pub(crate) const DETAIL_TREE_HEIGHT: f32 = 350.0;
    pub(crate) const IMAGE_DISPLAY_HEIGHT: f32 = 480.0;
    pub(crate) const IMAGE_CHECKER_TILE: f32 = Space::MD;
    pub(crate) const BULK_PROGRESS_WIDTH: f32 = 120.0;
    pub(crate) const REQUEST_COLUMNS: RequestColumns = RequestColumns {
        method: 72.0,
        path_min: 140.0,
        path_compact: SizeLimit::new(0.0, 84.0, 220.0),
        status_wide: 136.0,
        status_compact: 104.0,
        kind: 48.0,
        size: 68.0,
        duration: 68.0,
        method_min: 40.0,
        path_resize_min: 60.0,
        status_min: 64.0,
        kind_min: 32.0,
        size_min: 40.0,
        duration_min: 52.0,
    };
    pub(crate) const HLS_DIALOG_WIDTH: SizeLimit = SizeLimit::new(32.0, 360.0, 680.0);
    pub(crate) const HLS_DIALOG_HEIGHT: SizeLimit = SizeLimit::new(48.0, 260.0, 640.0);
    pub(crate) const HLS_VARIANTS_HEIGHT: f32 = 132.0;
    pub(crate) const HLS_SEGMENTS_HEIGHT: f32 = 220.0;
    pub(crate) const HLS_PROGRESS_WIDTH: f32 = 180.0;
    pub(crate) const HLS_VARIANT_COLUMNS: HlsVariantColumns = HlsVariantColumns {
        quality: 112.0,
        bitrate: 100.0,
        status: 124.0,
        playlist_min: 140.0,
    };
    pub(crate) const HLS_SEGMENT_COLUMNS: HlsSegmentColumns = HlsSegmentColumns {
        index: 48.0,
        duration: 80.0,
        status: 112.0,
        name_min: 160.0,
    };
    pub(crate) const DASH_TRACKS_HEIGHT: f32 = 104.0;
    pub(crate) const DASH_SEGMENTS_HEIGHT: f32 = 160.0;
    pub(crate) const DASH_TRACK_COLUMNS: DashTrackColumns = DashTrackColumns {
        lead: 100.0,
        bitrate: 92.0,
        codec_min: 72.0,
        id: 96.0,
    };
    pub(crate) const WEBSOCKET_COLUMNS: WebSocketColumns = WebSocketColumns {
        time: 78.0,
        direction: 68.0,
        kind: 60.0,
        size: 68.0,
        data_min: 120.0,
    };
    pub(crate) const REPLAY_WIDTH: SizeLimit = SizeLimit::new(24.0, 280.0, f32::INFINITY);
    pub(crate) const REPLAY_HEIGHT: SizeLimit = SizeLimit::new(48.0, 220.0, f32::INFINITY);
    pub(crate) const REPLAY_URL_WIDTH: SizeLimit = SizeLimit::new(0.0, 120.0, f32::INFINITY);
    pub(crate) const REPLAY_FILE_WIDTH: SizeLimit = SizeLimit::new(180.0, 140.0, 320.0);
    pub(crate) const REPLAY_PAIR_LABEL_WIDTH: SizeLimit = SizeLimit::new(0.0, 72.0, 200.0);
    pub(crate) const REPLAY_PAIR_CONTROL_WIDTH: f32 = 64.0;
    pub(crate) const REPLAY_PAIR_MIN_WIDTH: f32 = 140.0;
    pub(crate) const REPLAY_PAIR_MIN_VALUE: f32 = 72.0;
    pub(crate) const HAR_WIDTH: SizeLimit = SizeLimit::new(32.0, 240.0, 460.0);
    pub(crate) const HAR_HEIGHT: SizeLimit = SizeLimit::new(48.0, 200.0, f32::INFINITY);
    pub(crate) const HAR_PATH_WIDTH: SizeLimit = SizeLimit::new(0.0, 180.0, 420.0);
    pub(crate) const SAVE_DIRECTORY_WIDTH: SizeLimit = SizeLimit::new(48.0, 160.0, 320.0);
    pub(crate) const BODY_EXPORT_WIDTH: SizeLimit = SizeLimit::new(48.0, 240.0, 460.0);
    pub(crate) const BODY_EXPORT_HEIGHT: SizeLimit = SizeLimit::new(140.0, 120.0, f32::INFINITY);
    pub(crate) const CA_DETAILS_WIDTH: SizeLimit = SizeLimit::new(32.0, 240.0, 560.0);
    pub(crate) const TOOLBAR_POPOVER_HEIGHT: SizeLimit = SizeLimit::new(80.0, 160.0, f32::INFINITY);
    pub(crate) const BODY_CONFIRM_WIDTH: SizeLimit = SizeLimit::new(48.0, 240.0, 420.0);
    pub(crate) const BODY_SETTINGS_WIDTH: SizeLimit = SizeLimit::new(48.0, 220.0, 380.0);
    pub(crate) const TREE_SEARCH_WIDTH: SizeLimit = SizeLimit::new(0.0, 120.0, 180.0);
    pub(crate) const DETAIL_KEY_WIDTH: SizeLimit = SizeLimit::new(0.0, 72.0, 180.0);
    /// Narrowest map detail pane that lays the node summary out in two
    /// key-value columns instead of one.
    pub(crate) const SUMMARY_TWO_COLUMN_MIN_WIDTH: f32 = 440.0;
    /// Width of the key column inside a node summary table cell.
    pub(crate) const SUMMARY_KEY_WIDTH: SizeLimit = SizeLimit::new(0.0, 72.0, 96.0);
    /// Fixed and minimum column widths of a recent-request row in the Map detail pane.
    pub(crate) const RECENT_REQUEST_COLUMNS: RecentRequestColumns = RecentRequestColumns {
        method: 52.0,
        status: 64.0,
        path_min: 60.0,
        time: 84.0,
    };
    /// Maximum visible rows of the Map detail endpoint table before it scrolls internally.
    pub(crate) const ENDPOINT_TABLE_MAX_ROWS: usize = 8;
    /// Fixed and minimum column widths of the Map detail endpoint table.
    pub(crate) const ENDPOINT_COLUMNS: EndpointColumns = EndpointColumns {
        method: 52.0,
        endpoint_min: 64.0,
        rate: 54.0,
        average: 60.0,
        requests: 60.0,
        errors: 44.0,
    };
    /// Horizontal padding for endpoint document headings, notices, and controls.
    pub(crate) const DOC_HORIZONTAL_MARGIN: egui::Margin = egui::Margin::symmetric(12, 0);
    /// Minimum heading width reserved before the endpoint document's action
    /// button switches to its compact label.
    pub(crate) const ENDPOINT_DOC_TITLE_MIN_WIDTH: f32 = 100.0;
    /// Column sizing bounds of the endpoint document parameter table.
    pub(crate) const ENDPOINT_PARAM_COLUMNS: EndpointParamColumns = EndpointParamColumns {
        name_min: 60.0,
        location: 48.0,
        type_min: 52.0,
        type_max: 112.0,
        presence_min: 60.0,
        presence_max: 148.0,
    };
    /// Column sizing bounds of the endpoint document field and part tables.
    pub(crate) const ENDPOINT_FIELD_COLUMNS: EndpointFieldColumns = EndpointFieldColumns {
        field_min: 80.0,
        type_min: 56.0,
        type_max: 116.0,
        presence_min: 64.0,
        presence_max: 156.0,
    };
    /// Narrowest value column of a key-value row before it wraps under a
    /// very long key.
    pub(crate) const DETAIL_VALUE_MIN_WIDTH: f32 = 48.0;
    pub(crate) const REPLAY_DIALOG: egui::Vec2 = egui::vec2(1080.0, 600.0);
}
