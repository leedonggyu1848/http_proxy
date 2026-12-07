use std::time::{Duration, Instant};

use http::{Method, StatusCode};
use http_inspector_app::exchange::{Exchange, ExchangeBuilder, RecordId, ResponseFixture};

use super::{
    OverviewTimeline, SelectionHit, TimeRange, TimelineSpan, format_duration, hit_test_selection,
};
use crate::tone::Tone;

const fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

const fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

const fn span(id: u64, start: Duration, duration: Duration) -> TimelineSpan {
    TimelineSpan {
        id: RecordId::new(id),
        start_offset: start,
        duration,
        tone: None,
        running: false,
    }
}

fn at(origin: Instant, offset: Duration) -> Instant {
    origin
        .checked_add(offset)
        .unwrap_or_else(|| unreachable!("small test offset cannot overflow Instant"))
}

fn assert_approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 1e-4,
        "expected {expected}, got {actual}"
    );
}

#[allow(
    clippy::expect_used,
    reason = "fixture construction only fails on invalid hardcoded test inputs"
)]
fn response_exchange(path: &str, status: StatusCode, connect: Duration) -> Exchange {
    ExchangeBuilder::http(Method::GET, format!("http://fixture.test{path}"))
        .expect("valid test URL")
        .connect_time(connect)
        .respond(ResponseFixture::new(status))
        .expect("valid response fixture")
}

#[allow(
    clippy::expect_used,
    reason = "fixture construction only fails on invalid hardcoded test inputs"
)]
fn in_flight_exchange(path: &str) -> Exchange {
    ExchangeBuilder::http(Method::GET, format!("http://fixture.test{path}"))
        .expect("valid test URL")
        .in_flight()
        .expect("valid in-flight fixture")
}

#[test]
fn time_range_normalizes_inverted_endpoints() {
    let origin = Instant::now();
    let range = TimeRange::new(at(origin, secs(4)), at(origin, secs(2)));

    assert_eq!(range.start(), at(origin, secs(2)));
    assert_eq!(range.end(), at(origin, secs(4)));
    assert_eq!(range.duration(), secs(2));
}

#[test]
fn time_range_overlap_checks_inclusive_boundaries() {
    let origin = Instant::now();
    let range = TimeRange::new(at(origin, secs(2)), at(origin, secs(4)));

    // Overlapping spans from the issue scenario (2–4s selection).
    assert!(range.overlaps(at(origin, secs(1)), at(origin, secs(3))));
    assert!(range.overlaps(at(origin, secs(3)), at(origin, secs(5))));
    assert!(!range.overlaps(at(origin, secs(5)), at(origin, secs(6))));
    assert!(!range.overlaps(at(origin, secs(0)), at(origin, secs(1))));

    // Boundary points and touching edges are included.
    assert!(range.overlaps(at(origin, secs(2)), at(origin, secs(2))));
    assert!(range.overlaps(at(origin, secs(4)), at(origin, secs(4))));
    assert!(range.overlaps(at(origin, secs(0)), at(origin, secs(2))));
    assert!(range.overlaps(at(origin, secs(4)), at(origin, secs(6))));

    // Inverted query endpoints are normalized.
    assert!(range.overlaps(at(origin, secs(3)), at(origin, secs(1))));

    // Overflowing span duration does not panic.
    assert!(range.overlaps_span(at(origin, secs(1)), Duration::MAX));
    assert!(!range.overlaps_span(at(origin, secs(5)), Duration::MAX));
}

#[test]
fn time_range_resize_swaps_when_crossing_opposite_edge() {
    let origin = Instant::now();
    let range = TimeRange::new(at(origin, secs(2)), at(origin, secs(4)));

    assert_eq!(
        range.resized_left(at(origin, secs(3))),
        TimeRange::new(at(origin, secs(3)), at(origin, secs(4)))
    );
    assert_eq!(
        range.resized_left(at(origin, secs(6))),
        TimeRange::new(at(origin, secs(4)), at(origin, secs(6)))
    );
    assert_eq!(
        range.resized_right(at(origin, secs(5))),
        TimeRange::new(at(origin, secs(2)), at(origin, secs(5)))
    );
    assert_eq!(
        range.resized_right(at(origin, secs(1))),
        TimeRange::new(at(origin, secs(1)), at(origin, secs(2)))
    );
}

#[test]
fn time_range_clamp_and_intersect_handle_partial_and_disjoint_windows() {
    let origin = Instant::now();
    let window_start = at(origin, secs(3));
    let window_end = at(origin, secs(10));

    let partial_left = TimeRange::new(at(origin, secs(1)), at(origin, secs(5)));
    assert_eq!(
        partial_left.intersect(window_start, window_end),
        Some(TimeRange::new(at(origin, secs(3)), at(origin, secs(5))))
    );
    assert_eq!(
        partial_left.clamp_to_window(window_start, window_end),
        TimeRange::new(at(origin, secs(3)), at(origin, secs(5)))
    );

    let before_window = TimeRange::new(at(origin, secs(0)), at(origin, secs(2)));
    assert_eq!(before_window.intersect(window_start, window_end), None);
    assert_eq!(
        before_window.clamp_to_window(window_start, window_end),
        TimeRange::new(window_start, window_start)
    );

    let after_window = TimeRange::new(at(origin, secs(12)), at(origin, secs(15)));
    assert_eq!(after_window.intersect(window_start, window_end), None);
}

#[test]
fn time_range_shifted_preserves_duration_and_clamps_to_window() {
    let origin = Instant::now();
    let window_start = origin;
    let window_end = at(origin, secs(10));
    let range = TimeRange::new(at(origin, secs(2)), at(origin, secs(4)));

    let right = range.shifted(3.0, window_start, window_end);
    assert_eq!(
        right,
        TimeRange::new(at(origin, secs(5)), at(origin, secs(7)))
    );
    assert_eq!(right.duration(), secs(2));

    let clamped_left = range.shifted(-5.0, window_start, window_end);
    assert_eq!(
        clamped_left,
        TimeRange::new(at(origin, secs(0)), at(origin, secs(2)))
    );
    assert_eq!(clamped_left.duration(), secs(2));

    let clamped_right = range.shifted(20.0, window_start, window_end);
    assert_eq!(
        clamped_right,
        TimeRange::new(at(origin, secs(8)), at(origin, secs(10)))
    );
    assert_eq!(clamped_right.duration(), secs(2));

    let non_finite = range.shifted(f64::NAN, window_start, window_end);
    assert_eq!(non_finite, range);

    let oversized = TimeRange::new(at(origin, secs(0)), at(origin, secs(15)));
    assert_eq!(
        oversized.shifted(1.0, window_start, window_end),
        TimeRange::new(window_start, window_end)
    );
}

#[test]
fn hit_test_selection_distinguishes_handles_body_and_outside() {
    assert_eq!(
        hit_test_selection(10.0, 100.0, 200.0, 4.0),
        SelectionHit::Outside
    );
    assert_eq!(
        hit_test_selection(97.0, 100.0, 200.0, 4.0),
        SelectionHit::LeftHandle
    );
    assert_eq!(
        hit_test_selection(104.0, 100.0, 200.0, 4.0),
        SelectionHit::LeftHandle
    );
    assert_eq!(
        hit_test_selection(150.0, 100.0, 200.0, 4.0),
        SelectionHit::Body
    );
    assert_eq!(
        hit_test_selection(197.0, 100.0, 200.0, 4.0),
        SelectionHit::RightHandle
    );
    assert_eq!(
        hit_test_selection(204.0, 100.0, 200.0, 4.0),
        SelectionHit::RightHandle
    );
    assert_eq!(
        hit_test_selection(210.0, 100.0, 200.0, 4.0),
        SelectionHit::Outside
    );

    // Inverted bounds are normalized.
    assert_eq!(
        hit_test_selection(150.0, 200.0, 100.0, 4.0),
        SelectionHit::Body
    );

    // Narrow selection picks the closer handle when handle zones overlap.
    assert_eq!(
        hit_test_selection(101.0, 100.0, 104.0, 4.0),
        SelectionHit::LeftHandle
    );
    assert_eq!(
        hit_test_selection(102.0, 100.0, 104.0, 4.0),
        SelectionHit::LeftHandle
    );
    assert_eq!(
        hit_test_selection(103.0, 100.0, 104.0, 4.0),
        SelectionHit::RightHandle
    );

    // Non-finite inputs are always outside.
    assert_eq!(
        hit_test_selection(f32::NAN, 100.0, 200.0, 4.0),
        SelectionHit::Outside
    );
    assert_eq!(
        hit_test_selection(150.0, f32::INFINITY, 200.0, 4.0),
        SelectionHit::Outside
    );
}

#[test]
fn from_spans_returns_none_when_empty_and_handles_zero_duration_request() {
    let origin = Instant::now();
    assert_eq!(OverviewTimeline::from_spans(origin, &[]), None);

    let Some(single) =
        OverviewTimeline::from_spans(origin, &[span(1, Duration::ZERO, Duration::ZERO)])
    else {
        unreachable!("non-empty spans must produce a timeline");
    };
    assert_eq!(single.origin(), origin);
    assert_eq!(single.total(), Duration::ZERO);
    assert_eq!(single.lane_count(), 1);
    assert_eq!(single.bars().len(), 1);
    let Some(bar) = single.bars().first() else {
        unreachable!("single bar must exist");
    };
    assert_approx(bar.start_frac, 0.0);
    assert_approx(bar.end_frac, 0.0);
    assert_eq!(bar.lane, 0);
    assert_eq!(single.fraction_to_instant(0.5), origin);
    assert_approx(single.instant_to_fraction(origin), 0.0);
    assert_eq!(
        single.selection_fractions(TimeRange::new(origin, origin)),
        Some((0.0, 0.0))
    );
}

#[test]
fn greedy_lane_packing_stacks_concurrent_requests_and_reuses_finished_lanes() {
    let origin = Instant::now();
    // Unsorted input with overlapping requests, touching sequential requests,
    // and an idle gap between 2.5s and 4s.
    let spans = [
        span(4, secs(4), secs(1)),        // [4s, 5s] -> lane 0 after gap
        span(2, ms(500), ms(1_500)),      // [0.5s, 2.0s] -> overlaps #1, lane 1
        span(3, secs(1), ms(1_500)),      // [1.0s, 2.5s] -> #1 finished at 1s, reuses lane 0
        span(1, Duration::ZERO, secs(1)), // [0.0s, 1.0s] -> lane 0
        TimelineSpan {
            id: RecordId::new(5),
            start_offset: ms(600),
            duration: ms(800), // [0.6s, 1.4s] -> overlaps #1 and #2, lane 2
            tone: Some(Tone::Danger),
            running: true,
        },
    ];

    let Some(timeline) = OverviewTimeline::from_spans(origin, &spans) else {
        unreachable!("non-empty spans must produce a timeline");
    };
    assert_eq!(timeline.total(), secs(5));
    assert_eq!(timeline.lane_count(), 3);

    let packed: Vec<(u64, usize)> = timeline
        .bars()
        .iter()
        .map(|bar| (bar.id.value(), bar.lane))
        .collect();
    assert_eq!(packed, vec![(1, 0), (2, 1), (5, 2), (3, 0), (4, 0)]);

    let Some(fifth) = timeline
        .bars()
        .iter()
        .find(|bar| bar.id == RecordId::new(5))
    else {
        unreachable!("bar #5 must exist");
    };
    assert_eq!(fifth.tone, Some(Tone::Danger));
    assert!(fifth.running);
    assert_approx(fifth.start_frac, 0.12);
    assert_approx(fifth.end_frac, 0.28);
}

#[test]
fn bar_overlaps_range_matches_issue_boundary_scenario_and_survives_eviction() {
    let origin = Instant::now();
    let initial_spans = [
        span(1, secs(0), secs(1)), // [0s, 1s]
        span(2, secs(1), secs(2)), // [1s, 3s]
        span(3, secs(3), secs(2)), // [3s, 5s]
        span(4, secs(5), secs(1)), // [5s, 6s]
    ];
    let Some(timeline) = OverviewTimeline::from_spans(origin, &initial_spans) else {
        unreachable!("non-empty spans must produce a timeline");
    };

    let selected = TimeRange::new(at(origin, secs(2)), at(origin, secs(4)));
    let matching_ids: Vec<u64> = timeline
        .bars()
        .iter()
        .filter(|bar| timeline.bar_overlaps_range(bar, selected))
        .map(|bar| bar.id.value())
        .collect();
    assert_eq!(matching_ids, vec![2, 3]);

    // Simulate eviction of bar #1 (0–1s) and bar #2 (1–3s) so origin moves to +3s,
    // plus a new bar #5 arriving at 6–10s. The absolute selection [2s, 4s] keeps
    // pointing to the real 3–4s overlap rather than shifting forward.
    let evicted_origin = at(origin, secs(3));
    let later_spans = [
        span(3, secs(0), secs(2)), // absolute [3s, 5s]
        span(4, secs(2), secs(1)), // absolute [5s, 6s]
        span(5, secs(3), secs(4)), // absolute [6s, 10s]
    ];
    let Some(after_eviction) = OverviewTimeline::from_spans(evicted_origin, &later_spans) else {
        unreachable!("non-empty spans must produce a timeline");
    };
    let visible = after_eviction.selection_fractions(selected);
    let Some((start_frac, end_frac)) = visible else {
        unreachable!("partial overlap must remain visible");
    };
    assert_approx(start_frac, 0.0);
    assert_approx(end_frac, 1.0 / 7.0);

    let after_matching: Vec<u64> = after_eviction
        .bars()
        .iter()
        .filter(|bar| after_eviction.bar_overlaps_range(bar, selected))
        .map(|bar| bar.id.value())
        .collect();
    assert_eq!(after_matching, vec![3]);

    // If all records before 5s are evicted, the [2s, 4s] selection is completely
    // outside the current window.
    let far_origin = at(origin, secs(5));
    let Some(far_timeline) = OverviewTimeline::from_spans(far_origin, &[span(4, secs(0), secs(1))])
    else {
        unreachable!("non-empty spans must produce a timeline");
    };
    assert_eq!(far_timeline.selection_fractions(selected), None);
}

#[test]
fn coordinate_mapping_and_shift_range_round_trip() {
    let origin = Instant::now();
    let Some(timeline) = OverviewTimeline::from_spans(origin, &[span(1, Duration::ZERO, secs(10))])
    else {
        unreachable!("non-empty spans must produce a timeline");
    };

    // Binary-exact fractions (0.25, 0.75) round-trip to the nanosecond.
    let range = timeline.range_from_fractions(0.75, 0.25);
    assert_eq!(
        range,
        TimeRange::new(at(origin, ms(2_500)), at(origin, ms(7_500)))
    );

    let Some((lo, hi)) = timeline.selection_fractions(range) else {
        unreachable!("in-window selection must produce fractions");
    };
    assert_approx(lo, 0.25);
    assert_approx(hi, 0.75);

    // Out-of-bounds and non-finite fractions clamp safely.
    assert_eq!(timeline.fraction_to_instant(-1.0), origin);
    assert_eq!(timeline.fraction_to_instant(2.0), at(origin, secs(10)));
    assert_eq!(timeline.fraction_to_instant(f32::NAN), origin);

    let shifted = timeline.shift_range(range, 0.5);
    assert_eq!(
        shifted,
        TimeRange::new(at(origin, secs(5)), at(origin, secs(10)))
    );
    assert_eq!(shifted.duration(), secs(5));
}

#[test]
fn from_exchanges_maps_tones_running_state_and_overlap() {
    assert_eq!(OverviewTimeline::from_exchanges([], Instant::now()), None);

    let ok = response_exchange("/ok", StatusCode::OK, ms(25));
    let warn = response_exchange("/missing", StatusCode::NOT_FOUND, ms(15));
    let err = response_exchange("/boom", StatusCode::INTERNAL_SERVER_ERROR, ms(10));
    let live = in_flight_exchange("/stream");

    let now = at(live.started(), ms(200));
    let exchanges = [&ok, &warn, &err, &live];
    let Some(timeline) = OverviewTimeline::from_exchanges(exchanges, now) else {
        unreachable!("non-empty exchanges must produce a timeline");
    };

    assert_eq!(timeline.bars().len(), 4);
    let tone_of = |id| {
        timeline
            .bars()
            .iter()
            .find(|bar| bar.id == id)
            .map(|bar| (bar.tone, bar.running))
    };
    assert_eq!(tone_of(ok.id()), Some((None, false)));
    assert_eq!(tone_of(warn.id()), Some((Some(Tone::Warning), false)));
    assert_eq!(tone_of(err.id()), Some((Some(Tone::Danger), false)));
    assert_eq!(tone_of(live.id()), Some((None, true)));

    let late_window = TimeRange::new(at(live.started(), ms(150)), at(live.started(), ms(250)));
    assert!(late_window.overlaps_exchange(&live, now));
    assert!(!late_window.overlaps_exchange(&ok, now));
}

#[test]
fn ticks_pick_nice_steps_across_scales() {
    let origin = Instant::now();

    let Some(ten_secs) = OverviewTimeline::from_spans(origin, &[span(1, Duration::ZERO, secs(10))])
    else {
        unreachable!("non-empty spans must produce a timeline");
    };
    assert_eq!(ten_secs.ticks(0).len(), 0);
    assert_eq!(ten_secs.ticks(1).len(), 1);

    let labels_6: Vec<String> = ten_secs
        .ticks(6)
        .into_iter()
        .map(|tick| tick.label)
        .collect();
    assert_eq!(labels_6, vec!["0 s", "2 s", "4 s", "6 s", "8 s", "10 s"]);

    let Some(one_point_five) =
        OverviewTimeline::from_spans(origin, &[span(1, Duration::ZERO, ms(1_500))])
    else {
        unreachable!("non-empty spans must produce a timeline");
    };
    let labels_1_5s: Vec<String> = one_point_five
        .ticks(6)
        .into_iter()
        .map(|tick| tick.label)
        .collect();
    assert_eq!(labels_1_5s, vec!["0 ms", "500 ms", "1 s", "1.5 s"]);

    let Some(seventy_five) =
        OverviewTimeline::from_spans(origin, &[span(1, Duration::ZERO, secs(75))])
    else {
        unreachable!("non-empty spans must produce a timeline");
    };
    let labels_75s: Vec<String> = seventy_five
        .ticks(6)
        .into_iter()
        .map(|tick| tick.label)
        .collect();
    assert_eq!(
        labels_75s,
        vec!["0 s", "15 s", "30 s", "45 s", "1 m", "1m 15s"]
    );

    let Some(hundred_hours) =
        OverviewTimeline::from_spans(origin, &[span(1, Duration::ZERO, secs(100 * 3_600))])
    else {
        unreachable!("non-empty spans must produce a timeline");
    };
    let labels_100h: Vec<String> = hundred_hours
        .ticks(6)
        .into_iter()
        .map(|tick| tick.label)
        .collect();
    assert_eq!(
        labels_100h,
        vec!["0 h", "20 h", "40 h", "60 h", "80 h", "100 h"]
    );
}

#[test]
fn ticks_stay_ordered_distinct_and_within_max_ticks() {
    let origin = Instant::now();
    let durations = [
        Duration::ZERO,
        Duration::from_nanos(500),
        Duration::from_micros(50),
        Duration::from_micros(500),
        ms(3),
        ms(500),
        ms(1_500),
        secs(7),
        secs(75),
        secs(600),
        secs(7_200),
    ];
    for duration in durations {
        let Some(timeline) =
            OverviewTimeline::from_spans(origin, &[span(1, Duration::ZERO, duration)])
        else {
            unreachable!("non-empty spans must produce a timeline");
        };
        for max_ticks in 2..=8 {
            let ticks = timeline.ticks(max_ticks);
            assert!(
                !ticks.is_empty() && ticks.len() <= max_ticks,
                "duration={duration:?}, max_ticks={max_ticks}, got {}",
                ticks.len()
            );
            let Some(first) = ticks.first() else {
                unreachable!("ticks is non-empty");
            };
            assert_approx(first.frac, 0.0);
            for pair in ticks.windows(2) {
                let (Some(a), Some(b)) = (pair.first(), pair.get(1)) else {
                    unreachable!("window size is 2");
                };
                assert!(a.frac < b.frac, "ticks must strictly increase: {ticks:?}");
                assert!(b.frac <= 1.0);
                assert_ne!(a.label, b.label, "adjacent tick labels must differ");
            }
        }
    }
}

#[test]
fn format_duration_and_format_range_cover_all_units() {
    assert_eq!(format_duration(Duration::ZERO), "0 ms");
    assert_eq!(format_duration(Duration::from_micros(42)), "42 µs");
    assert_eq!(format_duration(Duration::from_micros(500)), "0.5 ms");
    assert_eq!(format_duration(ms(4)), "4.0 ms");
    assert_eq!(format_duration(ms(250)), "250 ms");
    assert_eq!(format_duration(ms(1_250)), "1.25 s");
    assert_eq!(format_duration(ms(12_400)), "12.4 s");
    assert_eq!(format_duration(secs(60)), "1 m");
    assert_eq!(format_duration(secs(95)), "1m 35s");
    assert_eq!(format_duration(secs(3_600)), "1 h");
    assert_eq!(format_duration(secs(3_900)), "1h 5m");

    let origin = Instant::now();
    let Some(timeline) = OverviewTimeline::from_spans(origin, &[span(1, Duration::ZERO, secs(6))])
    else {
        unreachable!("non-empty spans must produce a timeline");
    };
    let range = TimeRange::new(at(origin, secs(2)), at(origin, secs(4)));
    assert_eq!(timeline.format_range(range), "2.00 s – 4.00 s");
}
