//! Overview timeline model: absolute time ranges, interval lane packing,
//! ruler ticks, and selection hit-testing.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::time::{Duration, Instant};

use http_inspector_app::exchange::{Exchange, RecordId};

use crate::outcome_view;
use crate::timing::ExchangeTiming;
use crate::tone::Tone;

const NICE_STEPS: &[Duration] = &[
    Duration::from_micros(1),
    Duration::from_micros(2),
    Duration::from_micros(5),
    Duration::from_micros(10),
    Duration::from_micros(20),
    Duration::from_micros(50),
    Duration::from_micros(100),
    Duration::from_micros(200),
    Duration::from_micros(500),
    Duration::from_millis(1),
    Duration::from_millis(2),
    Duration::from_millis(5),
    Duration::from_millis(10),
    Duration::from_millis(20),
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_mins(1),
    Duration::from_mins(2),
    Duration::from_mins(5),
    Duration::from_mins(10),
    Duration::from_mins(15),
    Duration::from_mins(30),
    Duration::from_hours(1),
];

/// Inclusive monotonic time range used to filter captured exchanges.
///
/// Endpoints are stored as absolute [`Instant`] values so a user selection does
/// not drift when newer requests extend the timeline or older requests are
/// evicted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimeRange {
    start: Instant,
    end: Instant,
}

impl TimeRange {
    /// Normalizes the two endpoints so `start() <= end()`.
    #[must_use]
    pub fn new(a: Instant, b: Instant) -> Self {
        if a <= b {
            Self { start: a, end: b }
        } else {
            Self { start: b, end: a }
        }
    }

    #[must_use]
    pub const fn start(&self) -> Instant {
        self.start
    }

    #[must_use]
    pub const fn end(&self) -> Instant {
        self.end
    }

    #[must_use]
    pub fn duration(&self) -> Duration {
        self.end.saturating_duration_since(self.start)
    }

    /// Reports whether the closed interval `[start, end]` overlaps `self`.
    #[must_use]
    pub fn overlaps(&self, start: Instant, end: Instant) -> bool {
        let (lo, hi) = ordered_instants(start, end);
        lo <= self.end && hi >= self.start
    }

    /// Reports whether `[start, start + duration]` overlaps `self` without
    /// overflowing [`Instant`].
    #[must_use]
    pub fn overlaps_span(&self, start: Instant, duration: Duration) -> bool {
        start
            .checked_add(duration)
            .map_or(start <= self.end, |end| self.overlaps(start, end))
    }

    /// Reports whether the exchange's observed interval at `now` overlaps `self`.
    #[must_use]
    pub fn overlaps_exchange(&self, record: &Exchange, now: Instant) -> bool {
        let observed = ExchangeTiming::from_exchange(record, now).observed_end();
        self.overlaps_span(record.started(), observed)
    }

    /// Moves the start edge to `target`, swapping endpoints if `target` crosses
    /// `end()`.
    #[must_use]
    pub fn resized_left(self, target: Instant) -> Self {
        Self::new(target, self.end)
    }

    /// Moves the end edge to `target`, swapping endpoints if `target` crosses
    /// `start()`.
    #[must_use]
    pub fn resized_right(self, target: Instant) -> Self {
        Self::new(self.start, target)
    }

    /// Clamps both endpoints to `[window_start, window_end]`.
    #[must_use]
    pub fn clamp_to_window(self, window_start: Instant, window_end: Instant) -> Self {
        let (lo, hi) = ordered_instants(window_start, window_end);
        Self {
            start: self.start.clamp(lo, hi),
            end: self.end.clamp(lo, hi),
        }
    }

    /// Returns the sub-range inside `[window_start, window_end]`, or `None`
    /// when `self` lies completely outside that window.
    #[must_use]
    pub fn intersect(self, window_start: Instant, window_end: Instant) -> Option<Self> {
        let (lo, hi) = ordered_instants(window_start, window_end);
        if self.end < lo || self.start > hi {
            return None;
        }
        Some(Self {
            start: self.start.max(lo),
            end: self.end.min(hi),
        })
    }

    /// Translates the range by `delta_secs` while keeping its duration constant
    /// within `[window_start, window_end]`.
    ///
    /// When the range is at least as wide as the window, returns the full
    /// window. Non-finite `delta_secs` leaves the range clamped to the window.
    #[must_use]
    pub fn shifted(self, delta_secs: f64, window_start: Instant, window_end: Instant) -> Self {
        let (lo, hi) = ordered_instants(window_start, window_end);
        let window_total = hi.saturating_duration_since(lo);
        let span = self.duration();
        if span >= window_total {
            return Self { start: lo, end: hi };
        }
        if !delta_secs.is_finite() {
            return self.clamp_to_window(lo, hi);
        }

        let max_start = lo
            .checked_add(window_total.saturating_sub(span))
            .unwrap_or(hi);
        let shifted_start = if delta_secs >= 0.0 {
            let delta = Duration::try_from_secs_f64(delta_secs).unwrap_or(window_total);
            self.start.checked_add(delta).unwrap_or(max_start)
        } else {
            let delta = Duration::try_from_secs_f64(-delta_secs).unwrap_or(window_total);
            self.start.checked_sub(delta).unwrap_or(lo)
        };
        let new_start = shifted_start.clamp(lo, max_start);
        let new_end = new_start.checked_add(span).unwrap_or(hi).min(hi);
        Self {
            start: new_start,
            end: new_end,
        }
    }
}

/// Region of an active selection under a horizontal pointer coordinate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionHit {
    /// Near the left boundary handle.
    LeftHandle,
    /// Near the right boundary handle.
    RightHandle,
    /// Strictly between the two handles.
    Body,
    /// Outside the selection and both handles.
    Outside,
}

/// Classifies `pointer_x` against a selection drawn between `sel_left_x` and
/// `sel_right_x`.
///
/// When a narrow selection makes the two handle zones overlap, returns the
/// closer handle (`LeftHandle` on an exact tie). Non-finite coordinates return
/// [`SelectionHit::Outside`].
#[must_use]
pub fn hit_test_selection(
    pointer_x: f32,
    sel_left_x: f32,
    sel_right_x: f32,
    handle_half_width: f32,
) -> SelectionHit {
    if !pointer_x.is_finite()
        || !sel_left_x.is_finite()
        || !sel_right_x.is_finite()
        || !handle_half_width.is_finite()
    {
        return SelectionHit::Outside;
    }
    let (left, right) = if sel_left_x <= sel_right_x {
        (sel_left_x, sel_right_x)
    } else {
        (sel_right_x, sel_left_x)
    };
    let half = handle_half_width.max(0.0);
    let dist_left = (pointer_x - left).abs();
    let dist_right = (pointer_x - right).abs();
    let hit_left = dist_left <= half;
    let hit_right = dist_right <= half;

    match (hit_left, hit_right) {
        (true, true) => {
            if dist_left <= dist_right {
                SelectionHit::LeftHandle
            } else {
                SelectionHit::RightHandle
            }
        }
        (true, false) => SelectionHit::LeftHandle,
        (false, true) => SelectionHit::RightHandle,
        (false, false) => {
            if pointer_x > left && pointer_x < right {
                SelectionHit::Body
            } else {
                SelectionHit::Outside
            }
        }
    }
}

/// Pure timing input for one captured exchange on the overview timeline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimelineSpan {
    pub id: RecordId,
    /// Offset from the timeline origin.
    pub start_offset: Duration,
    /// Observed duration from `start_offset`.
    pub duration: Duration,
    /// Semantic tone for exceptional outcomes (`None` for normal outcomes).
    pub tone: Option<Tone>,
    /// Whether the exchange is still in flight or streaming its response body.
    pub running: bool,
}

impl TimelineSpan {
    #[must_use]
    pub const fn end_offset(&self) -> Duration {
        self.start_offset.saturating_add(self.duration)
    }
}

/// One packed horizontal bar in an [`OverviewTimeline`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverviewBar {
    pub id: RecordId,
    pub start_offset: Duration,
    pub end_offset: Duration,
    /// Normalized start position in `0.0..=1.0`.
    pub start_frac: f32,
    /// Normalized end position in `0.0..=1.0`.
    pub end_frac: f32,
    /// Zero-based vertical lane assigned by greedy interval packing.
    pub lane: usize,
    /// Semantic tone for exceptional outcomes (`None` for normal outcomes).
    pub tone: Option<Tone>,
    /// Whether the exchange is still in flight or streaming its response body.
    pub running: bool,
}

/// One tick mark on the overview timeline ruler.
#[derive(Clone, Debug, PartialEq)]
pub struct TimeTick {
    pub offset: Duration,
    /// Normalized horizontal position in `0.0..=1.0`.
    pub frac: f32,
    pub label: String,
}

/// Overview timeline built across all captured exchanges.
#[derive(Clone, Debug, PartialEq)]
pub struct OverviewTimeline {
    origin: Instant,
    total: Duration,
    lane_count: usize,
    bars: Vec<OverviewBar>,
}

impl OverviewTimeline {
    /// Builds an overview timeline from captured exchanges at `now`.
    ///
    /// Returns `None` when `records` is empty.
    #[must_use]
    pub fn from_exchanges<'a>(
        records: impl IntoIterator<Item = &'a Exchange>,
        now: Instant,
    ) -> Option<Self> {
        let records: Vec<_> = records.into_iter().collect();
        let origin = records.iter().map(|record| record.started()).min()?;
        let spans = records
            .into_iter()
            .map(|record| {
                let timing = ExchangeTiming::from_exchange(record, now);
                TimelineSpan {
                    id: record.id(),
                    start_offset: record.started().saturating_duration_since(origin),
                    duration: timing.observed_end(),
                    tone: outcome_view::outcome_tone(record.outcome()),
                    running: timing.is_running(),
                }
            })
            .collect();
        Self::from_owned_spans(origin, spans)
    }

    /// Builds an overview timeline from deterministic offsets relative to
    /// `origin`.
    ///
    /// Returns `None` when `spans` is empty.
    #[must_use]
    pub fn from_spans(origin: Instant, spans: &[TimelineSpan]) -> Option<Self> {
        Self::from_owned_spans(origin, spans.to_vec())
    }

    fn from_owned_spans(origin: Instant, mut sorted: Vec<TimelineSpan>) -> Option<Self> {
        if sorted.is_empty() {
            return None;
        }
        let total = sorted
            .iter()
            .map(TimelineSpan::end_offset)
            .max()
            .unwrap_or_default();
        sorted.sort_by_key(|span| (span.start_offset, span.id.value()));

        let mut busy: BinaryHeap<Reverse<(Duration, usize)>> = BinaryHeap::new();
        let mut free: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
        let mut lane_count = 0;
        let mut bars = Vec::with_capacity(sorted.len());

        for span in sorted {
            let end_offset = span.end_offset();
            while busy
                .peek()
                .is_some_and(|Reverse((end, _))| *end <= span.start_offset)
            {
                if let Some(Reverse((_, lane))) = busy.pop() {
                    free.push(Reverse(lane));
                }
            }
            let lane = if let Some(Reverse(lane)) = free.pop() {
                lane
            } else {
                let lane = lane_count;
                lane_count += 1;
                lane
            };
            busy.push(Reverse((end_offset, lane)));

            bars.push(OverviewBar {
                id: span.id,
                start_offset: span.start_offset,
                end_offset,
                start_frac: ratio_f32(span.start_offset, total),
                end_frac: ratio_f32(end_offset, total),
                lane,
                tone: span.tone,
                running: span.running,
            });
        }

        Some(Self {
            origin,
            total,
            lane_count,
            bars,
        })
    }

    #[must_use]
    pub const fn origin(&self) -> Instant {
        self.origin
    }

    #[must_use]
    pub const fn total(&self) -> Duration {
        self.total
    }

    /// End of the overview window (`origin() + total()`).
    #[must_use]
    pub fn window_end(&self) -> Instant {
        self.origin.checked_add(self.total).unwrap_or(self.origin)
    }

    #[must_use]
    pub const fn lane_count(&self) -> usize {
        self.lane_count
    }

    #[must_use]
    pub const fn bars(&self) -> &[OverviewBar] {
        self.bars.as_slice()
    }

    /// Maps a normalized canvas position (`0.0..=1.0`) to an absolute
    /// [`Instant`] inside this timeline window.
    ///
    /// Non-finite values map to [`Self::origin`].
    #[must_use]
    pub fn fraction_to_instant(&self, frac: f32) -> Instant {
        if self.total.is_zero() || !frac.is_finite() {
            return self.origin;
        }
        let clamped = f64::from(frac).clamp(0.0, 1.0);
        let offset =
            Duration::try_from_secs_f64(self.total.as_secs_f64() * clamped).unwrap_or(self.total);
        self.origin
            .checked_add(offset)
            .unwrap_or_else(|| self.window_end())
    }

    /// Maps an absolute [`Instant`] to a clamped normalized position
    /// (`0.0..=1.0`) in this timeline window.
    #[must_use]
    pub fn instant_to_fraction(&self, instant: Instant) -> f32 {
        if self.total.is_zero() {
            return if instant <= self.origin { 0.0 } else { 1.0 };
        }
        ratio_f32(instant.saturating_duration_since(self.origin), self.total)
    }

    /// Creates a normalized [`TimeRange`] from two canvas fractions.
    #[must_use]
    pub fn range_from_fractions(&self, a: f32, b: f32) -> TimeRange {
        TimeRange::new(self.fraction_to_instant(a), self.fraction_to_instant(b))
    }

    /// Returns the visible normalized `(start, end)` span of `range` within
    /// this timeline window, or `None` when `range` lies completely outside.
    #[must_use]
    pub fn selection_fractions(&self, range: TimeRange) -> Option<(f32, f32)> {
        let visible = range.intersect(self.origin, self.window_end())?;
        Some((
            self.instant_to_fraction(visible.start()),
            self.instant_to_fraction(visible.end()),
        ))
    }

    /// Shifts `range` horizontally by `delta_frac` of the total timeline width
    /// while preserving its duration within this timeline window.
    #[must_use]
    pub fn shift_range(&self, range: TimeRange, delta_frac: f32) -> TimeRange {
        let delta_secs = if delta_frac.is_finite() {
            f64::from(delta_frac) * self.total.as_secs_f64()
        } else {
            f64::NAN
        };
        range.shifted(delta_secs, self.origin, self.window_end())
    }

    /// Reports whether `bar` overlaps `range` on this timeline.
    #[must_use]
    pub fn bar_overlaps_range(&self, bar: &OverviewBar, range: TimeRange) -> bool {
        let Some(start) = self.origin.checked_add(bar.start_offset) else {
            return false;
        };
        let duration = bar.end_offset.saturating_sub(bar.start_offset);
        range.overlaps_span(start, duration)
    }

    /// Generates evenly spaced elapsed-time ruler ticks, returning at most
    /// `max_ticks` entries.
    #[must_use]
    pub fn ticks(&self, max_ticks: usize) -> Vec<TimeTick> {
        if max_ticks == 0 {
            return Vec::new();
        }
        if max_ticks == 1 || self.total.as_micros() == 0 {
            return vec![TimeTick {
                offset: Duration::ZERO,
                frac: 0.0,
                label: "0 ms".to_owned(),
            }];
        }

        let step = choose_tick_step(self.total, max_ticks - 1);
        let mut ticks = Vec::with_capacity(max_ticks);
        let mut elapsed = Duration::ZERO;
        while elapsed <= self.total && ticks.len() < max_ticks {
            ticks.push(TimeTick {
                offset: elapsed,
                frac: ratio_f32(elapsed, self.total),
                label: format_tick(elapsed, step),
            });
            let next = elapsed.saturating_add(step);
            if next == elapsed {
                break;
            }
            elapsed = next;
        }
        ticks
    }

    /// Formats `range` relative to [`Self::origin`] for compact labels and
    /// tooltips.
    #[must_use]
    pub fn format_range(&self, range: TimeRange) -> String {
        let start = range.start().saturating_duration_since(self.origin);
        let end = range.end().saturating_duration_since(self.origin);
        format!("{} – {}", format_duration(start), format_duration(end))
    }
}

/// Formats an elapsed duration compactly for timeline summaries and tooltips.
#[must_use]
pub fn format_duration(duration: Duration) -> String {
    if duration.is_zero() {
        return "0 ms".to_owned();
    }
    let millis = outcome_view::elapsed_millis(duration);
    if millis < 0.1 {
        let micros = duration.as_micros().max(1);
        return format!("{micros} µs");
    }
    if millis < 10.0 {
        return format!("{millis:.1} ms");
    }
    if millis < 1_000.0 {
        return format!("{millis:.0} ms");
    }
    let secs = duration.as_secs_f64();
    if secs < 10.0 {
        return format!("{secs:.2} s");
    }
    if secs < 60.0 {
        return format!("{secs:.1} s");
    }
    format_minutes_or_hours(duration.as_secs())
}

fn ordered_instants(a: Instant, b: Instant) -> (Instant, Instant) {
    if a <= b { (a, b) } else { (b, a) }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "fraction is clamped to [0.0, 1.0] for screen-space layout"
)]
fn ratio_f32(part: Duration, total: Duration) -> f32 {
    if total.is_zero() {
        return 0.0;
    }
    (part.as_secs_f64() / total.as_secs_f64()).clamp(0.0, 1.0) as f32
}

fn choose_tick_step(total: Duration, max_intervals: usize) -> Duration {
    let total_micros = total.as_micros();
    let max_intervals = u128::try_from(max_intervals).unwrap_or(u128::MAX).max(1);

    for &step in NICE_STEPS {
        if total_micros / step.as_micros() <= max_intervals {
            return step;
        }
    }

    let mut scale_hours: u64 = 1;
    loop {
        for mult in [1_u64, 2, 5] {
            let Some(hours) = scale_hours.checked_mul(mult) else {
                return total;
            };
            let Some(secs) = hours.checked_mul(3_600) else {
                return total;
            };
            let step = Duration::from_secs(secs);
            if total_micros / step.as_micros() <= max_intervals {
                return step;
            }
        }
        let Some(next_scale) = scale_hours.checked_mul(10) else {
            return total;
        };
        scale_hours = next_scale;
    }
}

fn format_tick(elapsed: Duration, step: Duration) -> String {
    let micros = elapsed.as_micros();
    if micros == 0 {
        return zero_tick_label(step).to_owned();
    }
    if micros < 100 {
        return format!("{micros} µs");
    }
    if micros < 1_000 {
        return if micros.is_multiple_of(100) {
            format!("0.{} ms", micros / 100)
        } else {
            format!("{micros} µs")
        };
    }
    if micros < 1_000_000 {
        let millis = micros / 1_000;
        let rem_micros = micros % 1_000;
        return if rem_micros == 0 {
            format!("{millis} ms")
        } else {
            format_decimal_thousandths(millis, rem_micros, "ms")
        };
    }
    if micros < 60_000_000 {
        let secs = micros / 1_000_000;
        let rem_millis = (micros % 1_000_000) / 1_000;
        return if rem_millis == 0 {
            format!("{secs} s")
        } else {
            format_decimal_thousandths(secs, rem_millis, "s")
        };
    }
    format_minutes_or_hours(elapsed.as_secs())
}

const fn zero_tick_label(step: Duration) -> &'static str {
    if step.as_micros() < 100 {
        "0 µs"
    } else if step.as_micros() < 1_000_000 {
        "0 ms"
    } else if step.as_secs() < 60 {
        "0 s"
    } else if step.as_secs() < 3_600 {
        "0 m"
    } else {
        "0 h"
    }
}

fn format_decimal_thousandths(whole: u128, thousandths: u128, unit: &str) -> String {
    if thousandths.is_multiple_of(100) {
        format!("{whole}.{} {unit}", thousandths / 100)
    } else if thousandths.is_multiple_of(10) {
        format!("{whole}.{:02} {unit}", thousandths / 10)
    } else {
        format!("{whole}.{thousandths:03} {unit}")
    }
}

fn format_minutes_or_hours(total_secs: u64) -> String {
    if total_secs < 3_600 {
        let mins = total_secs / 60;
        let rem_secs = total_secs % 60;
        if rem_secs == 0 {
            format!("{mins} m")
        } else {
            format!("{mins}m {rem_secs}s")
        }
    } else {
        let hours = total_secs / 3_600;
        let rem_mins = (total_secs % 3_600) / 60;
        if rem_mins == 0 {
            format!("{hours} h")
        } else {
            format!("{hours}h {rem_mins}m")
        }
    }
}

#[cfg(test)]
mod tests;
