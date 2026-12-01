//! Spacing, corner, type, motion, and stroke-width scales.

/// Spacing scale in points. Layouts use these six steps only.
pub(crate) struct Space;

impl Space {
    /// Hairline gaps such as the vertical padding of a compact button.
    pub(crate) const XXS: f32 = 2.0;
    /// Gap between the lines of a group and inside compact items.
    pub(crate) const XS: f32 = 4.0;
    /// Gap between an indicator (dot, tick) and its text.
    pub(crate) const S: f32 = 6.0;
    /// Default gap between neighboring controls and the largest padding
    /// inside data areas.
    pub(crate) const SM: f32 = 8.0;
    /// Padding inside dialogs.
    pub(crate) const MD: f32 = 12.0;
    /// Separation between groups of controls and nested indentation.
    pub(crate) const LG: f32 = 16.0;
}

/// Corner radii in points.
pub(crate) struct Radius;

impl Radius {
    /// Panels, toolbars, tables, splits, and the details panel.
    pub(crate) const PANE: u8 = 0;
    /// Buttons, inputs, drop-downs, popups, menus, and dialogs.
    pub(crate) const CONTROL: u8 = 4;
    /// Shortcut chips, scrollbar thumbs, and compact progress bars.
    pub(crate) const MICRO: u8 = 2;
}

/// Text sizes in points. UI text uses the proportional (sans) font and data
/// (URLs, header values, numbers, bodies) uses the monospace font.
pub(crate) struct TypeScale;

impl TypeScale {
    /// Panel and toolbar titles.
    pub(crate) const PANEL_TITLE: f32 = 12.0;
    /// Letter spacing of panel titles: 0.01 em of [`Self::PANEL_TITLE`].
    pub(crate) const PANEL_TITLE_TRACKING: f32 = 0.12;
    /// Controls, buttons, and tabs.
    pub(crate) const CONTROL: f32 = 12.0;
    /// Table column headers, drawn in `text.secondary`.
    pub(crate) const COLUMN_HEADER: f32 = 11.0;
    /// Body text and labels.
    pub(crate) const BODY: f32 = 12.5;
    /// Monospace data cells, numbers, and code.
    pub(crate) const DATA: f32 = 12.0;
    /// Line height of multi-line data, such as the raw viewer.
    pub(crate) const DATA_LINE_HEIGHT: f32 = 18.0;
    /// Key figures that the user compares or judges.
    #[expect(
        dead_code,
        reason = "Key figures are used only by the auxiliary strip of a later redesign step"
    )]
    pub(crate) const KPI: f32 = 16.0;
    /// Status bar and secondary metadata.
    pub(crate) const STATUS: f32 = 11.0;
    pub(crate) const GRAPH_LABEL: f32 = 11.5;
    #[cfg(test)]
    pub(crate) const CODE: f32 = Self::DATA;
    #[cfg(test)]
    pub(crate) const LARGE_CODE: f32 = 13.0;
    pub(crate) const GRAPH_COUNT: f32 = 10.5;
}

/// Durations of state transitions in seconds.
pub(crate) struct Motion;

impl Motion {
    /// Hover, selection, and focus transitions.
    pub(crate) const STATE: f32 = 0.08;
}

pub(crate) struct StrokeWidth;

impl StrokeWidth {
    pub(crate) const STRUCTURAL: f32 = 1.0;
    pub(crate) const FOCUS_RING: f32 = 1.0;
    /// Line icons.
    pub(crate) const ICON: f32 = 1.5;
    /// Inactive edges of the relationship graph and their legend samples.
    pub(crate) const GRAPH_EDGE: f32 = 1.25;
    /// Chart lines and the active path of the relationship graph (D19).
    pub(crate) const GRAPH_ACTIVE: f32 = 1.5;
}
