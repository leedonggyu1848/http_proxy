use eframe::egui::{self, Pos2, Rect, Vec2, Vec2b};

const EDGE: f32 = 24.0;
const EDGE_SPEED: f32 = 300.0;
const MAX_SPEED: f32 = 900.0;
const END_TOLERANCE: f32 = 0.5;

fn axis_delta(pointer: f32, start: f32, end: f32, dt: f32) -> f32 {
    let distance = if pointer < start + EDGE {
        start + EDGE - pointer
    } else if pointer > end - EDGE {
        end - EDGE - pointer
    } else {
        0.0
    };
    (distance * EDGE_SPEED / EDGE).clamp(-MAX_SPEED, MAX_SPEED) * dt.clamp(0.0, 0.1)
}

fn scroll_delta(pointer: Pos2, viewport: Rect, dt: f32) -> Vec2 {
    egui::vec2(
        axis_delta(pointer.x, viewport.left(), viewport.right(), dt),
        axis_delta(pointer.y, viewport.top(), viewport.bottom(), dt),
    )
}

pub(super) fn follow_drag(
    ui: &egui::Ui,
    viewport: Rect,
    dragging: bool,
    axes: Vec2b,
    content: Rect,
) {
    if !dragging {
        return;
    }
    let Some(pointer) = ui.input(|input| input.pointer.latest_pos()) else {
        return;
    };
    let mut delta = scroll_delta(pointer, viewport, ui.input(|input| input.stable_dt));
    if !axes.x
        || (delta.x > 0.0 && content.left() >= viewport.left() - END_TOLERANCE)
        || (delta.x < 0.0 && content.right() <= viewport.right() + END_TOLERANCE)
    {
        delta.x = 0.0;
    }
    if !axes.y
        || (delta.y > 0.0 && content.top() >= viewport.top() - END_TOLERANCE)
        || (delta.y < 0.0 && content.bottom() <= viewport.bottom() + END_TOLERANCE)
    {
        delta.y = 0.0;
    }
    if delta != Vec2::ZERO {
        ui.scroll_with_delta_animation(delta, egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_edges_with_bounded_speed_and_frame_time() {
        let viewport = Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0));
        assert_eq!(
            scroll_delta(Pos2::new(50.0, 50.0), viewport, 0.05),
            Vec2::ZERO
        );
        assert!(scroll_delta(Pos2::new(50.0, 12.0), viewport, 0.05).y > 0.0);
        let near = scroll_delta(Pos2::new(50.0, 101.0), viewport, 0.05).y;
        let far = scroll_delta(Pos2::new(50.0, 200.0), viewport, 0.05).y;
        assert!(far < near && near < 0.0);
        assert_eq!(far, -45.0);
        assert_eq!(
            scroll_delta(Pos2::new(50.0, 200.0), viewport, 0.1).y,
            far * 2.0
        );
        assert_eq!(scroll_delta(Pos2::new(50.0, 200.0), viewport, 1.0).y, -90.0);
        assert_eq!(scroll_delta(Pos2::new(5.0, 50.0), viewport, 0.05).y, 0.0);
        assert!(scroll_delta(Pos2::new(5.0, 50.0), viewport, 0.05).x > 0.0);
    }
}
