//! Spacing, corner, type, motion, and stroke-width scales.

/// Spacing scale in points. Layouts use these six steps only.
pub struct Space;

impl Space {
    /// Hairline gaps such as the vertical padding of a compact button.
    pub const XXS: f32 = 2.0;
    /// Gap between the lines of a group and inside compact items.
    pub const XS: f32 = 4.0;
    /// Gap between an indicator (dot, tick) and its text.
    pub const S: f32 = 6.0;
    /// Default gap between neighboring controls and the largest padding
    /// inside data areas.
    pub const SM: f32 = 8.0;
    /// Padding inside dialogs.
    pub const MD: f32 = 12.0;
    /// Separation between groups of controls and nested indentation.
    pub const LG: f32 = 16.0;
}

/// Corner radii in points.
pub struct Radius;

impl Radius {
    /// Panels, toolbars, tables, splits, and the details panel.
    pub const PANE: u8 = 0;
    /// Buttons, inputs, drop-downs, popups, menus, and dialogs.
    pub const CONTROL: u8 = 4;
    /// Shortcut chips, scrollbar thumbs, and compact progress bars.
    pub const MICRO: u8 = 2;
}

/// Text sizes in points. UI text uses the proportional (sans) font and data
/// (URLs, header values, numbers, bodies) uses the monospace font.
pub struct TypeScale;

impl TypeScale {
    /// Panel and toolbar titles.
    pub const PANEL_TITLE: f32 = 12.0;
    /// Letter spacing of panel titles: 0.01 em of [`Self::PANEL_TITLE`].
    pub const PANEL_TITLE_TRACKING: f32 = 0.12;
    /// Controls, buttons, and tabs.
    pub const CONTROL: f32 = 12.0;
    /// Table column headers, drawn in `text.secondary`.
    pub const COLUMN_HEADER: f32 = 11.0;
    /// Body text and labels.
    pub const BODY: f32 = 12.5;
    /// Monospace data cells, numbers, and code.
    pub const DATA: f32 = 12.0;
    /// Line height of multi-line data, such as the raw viewer.
    pub const DATA_LINE_HEIGHT: f32 = 18.0;
    /// Key figures that the user compares or judges.
    pub const KPI: f32 = 16.0;
    /// Status bar and secondary metadata.
    pub const STATUS: f32 = 11.0;
    pub const GRAPH_LABEL: f32 = 11.5;
    pub const CODE: f32 = Self::DATA;
    pub const LARGE_CODE: f32 = 13.0;
    pub const GRAPH_COUNT: f32 = 10.5;
}

/// Durations of state transitions in seconds.
pub struct Motion;

impl Motion {
    /// Time for recent graph traffic to fade back to its resting stroke.
    pub const GRAPH_ACTIVITY: f32 = 0.65;
    /// Hover, selection, and focus transitions.
    pub const STATE: f32 = 0.08;
}

pub struct StrokeWidth;

impl StrokeWidth {
    /// Peak width of a transient request highlight.
    pub const GRAPH_ACTIVITY: f32 = 3.0;
    pub const STRUCTURAL: f32 = 1.0;
    pub const FOCUS_RING: f32 = 1.0;
    /// Line icons.
    pub const ICON: f32 = 1.5;
    /// Inactive edges of the relationship graph and their legend samples.
    pub const GRAPH_EDGE: f32 = 1.25;
    /// Chart lines and the active path of the relationship graph (D19).
    pub const GRAPH_ACTIVE: f32 = 1.5;
}
