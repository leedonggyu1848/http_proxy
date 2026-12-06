use crate::style::tokens::Layout;
use eframe::egui::{Pos2, Rect, Vec2};

pub(super) const MIN_ZOOM: f32 = 0.25;
pub(super) const MAX_ZOOM: f32 = 4.0;

/// Graph coordinates stay normalized while the canvas and legend change size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::map) struct GraphViewport {
    pub(in crate::map) zoom: f32,
    pub(in crate::map) pan: Vec2,
}

impl Default for GraphViewport {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
        }
    }
}

impl GraphViewport {
    fn axes(rect: Rect) -> Vec2 {
        Vec2::new(
            rect.width()
                .mul_add(0.5, -Layout::GRAPH_CANVAS_PADDING)
                .max(Layout::GRAPH_AXIS_MIN),
            rect.height()
                .mul_add(0.5, -Layout::GRAPH_CANVAS_PADDING)
                .max(Layout::GRAPH_AXIS_MIN),
        )
    }

    pub(in crate::map) fn to_screen(self, rect: Rect, nx: f32, ny: f32) -> Pos2 {
        let axes = Self::axes(rect) * self.zoom;
        let center = rect.center();
        Pos2::new(
            (nx + self.pan.x).mul_add(axes.x, center.x),
            (ny + self.pan.y).mul_add(axes.y, center.y),
        )
    }

    pub(in crate::map) fn to_graph(self, rect: Rect, pos: Pos2) -> (f32, f32) {
        let axes = Self::axes(rect) * self.zoom;
        let center = rect.center();
        (
            (pos.x - center.x) / axes.x - self.pan.x,
            (pos.y - center.y) / axes.y - self.pan.y,
        )
    }

    pub(in crate::map) fn zoom_at(&mut self, rect: Rect, pointer: Pos2, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let before = self.to_graph(rect, pointer);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let after = self.to_graph(rect, pointer);
        self.pan += Vec2::new(after.0 - before.0, after.1 - before.1);
    }

    pub(in crate::map) fn pan_by(&mut self, rect: Rect, delta: Vec2) {
        let axes = Self::axes(rect) * self.zoom;
        self.pan += Vec2::new(delta.x / axes.x, delta.y / axes.y);
    }

    pub(in crate::map) fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> Rect {
        Rect::from_min_size(Pos2::new(50.0, 80.0), Vec2::new(900.0, 600.0))
    }

    #[test]
    fn zoom_keeps_pointer_over_same_graph_coordinate() {
        let rect = canvas();
        let pointer = Pos2::new(275.0, 430.0);
        let mut viewport = GraphViewport::default();
        viewport.pan_by(rect, Vec2::new(75.0, -40.0));
        let before = viewport.to_graph(rect, pointer);
        viewport.zoom_at(rect, pointer, 2.0);
        let after = viewport.to_graph(rect, pointer);
        assert!((before.0 - after.0).abs() < 1e-5);
        assert!((before.1 - after.1).abs() < 1e-5);
    }

    #[test]
    fn zoom_is_clamped() {
        let rect = canvas();
        let mut viewport = GraphViewport::default();
        viewport.zoom_at(rect, rect.center(), 100.0);
        assert_eq!(viewport.zoom, MAX_ZOOM);
        viewport.zoom_at(rect, rect.center(), 0.001);
        assert_eq!(viewport.zoom, MIN_ZOOM);
    }

    #[test]
    fn coordinate_conversion_round_trips() {
        let rect = canvas();
        let mut viewport = GraphViewport::default();
        viewport.zoom_at(rect, Pos2::new(200.0, 300.0), 2.5);
        viewport.pan_by(rect, Vec2::new(-85.0, 45.0));
        let screen = viewport.to_screen(rect, 0.35, -0.75);
        let graph = viewport.to_graph(rect, screen);
        assert!((graph.0 - 0.35).abs() < 1e-5);
        assert!((graph.1 + 0.75).abs() < 1e-5);
    }

    #[test]
    fn reset_restores_initial_view() {
        let rect = canvas();
        let mut viewport = GraphViewport::default();
        viewport.zoom_at(rect, rect.center(), 2.0);
        viewport.pan_by(rect, Vec2::new(40.0, 30.0));
        viewport.reset();
        assert_eq!(viewport, GraphViewport::default());
    }
}
