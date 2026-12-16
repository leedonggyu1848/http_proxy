use crate::style::tokens::{Motion, StrokeWidth};
use eframe::egui::{self, Color32, Stroke};
use std::collections::VecDeque;

/// Many requests can arrive in one frame. Keep one timestamp per batch,
/// independent of layout indices and the number of hosts or edges.
#[derive(Default)]
pub(in crate::map) struct Activity {
    frame: Option<u64>,
    version: u64,
    now: f64,
    batches: VecDeque<(u64, f64)>,
}

impl Activity {
    pub(in crate::map) fn update(&mut self, frame: u64, version: u64, now: f64) {
        self.now = now;
        if self.frame.is_none_or(|last| frame > last.saturating_add(1)) || version < self.version {
            // Opening the graph should not replay traffic captured while away.
            self.batches.clear();
        } else if version > self.version {
            self.batches.push_back((self.version, now));
        }
        self.frame = Some(frame);
        self.version = version;
        while self
            .batches
            .front()
            .is_some_and(|&(_, start)| now - start >= f64::from(Motion::GRAPH_ACTIVITY))
        {
            self.batches.pop_front();
        }
    }

    pub(super) fn stroke(
        &self,
        ctx: &egui::Context,
        version: u64,
        base: Stroke,
        accent: Color32,
    ) -> Stroke {
        let end = self
            .batches
            .partition_point(|&(before, _)| before < version);
        let Some(&(_, start)) = end.checked_sub(1).and_then(|i| self.batches.get(i)) else {
            return base;
        };
        ctx.request_repaint();
        #[allow(
            clippy::cast_possible_truncation,
            reason = "elapsed time is bounded by the animation duration"
        )]
        let t = (self.now - start) as f32 / Motion::GRAPH_ACTIVITY;
        let fade = egui::emath::ease_in_ease_out(t);
        Stroke::new(
            egui::lerp(StrokeWidth::GRAPH_ACTIVITY..=base.width, fade),
            accent.lerp_to_gamma(base.color, fade),
        )
    }
}
