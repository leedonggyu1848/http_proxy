use super::*;
use http::{Method, StatusCode};
use http_inspector_app::exchange::{
    BodyLifecycle, ExchangeBuilder, FailureStage, PhaseSpan, ResponseFixture,
};

fn approx(left: f32, right: f32) -> bool {
    (left - right).abs() < 1e-4
}

#[test]
fn consecutive_observed_phases_fill_bar_without_gaps() {
    let timing = ExchangeTiming::from_parts(
        Some(PhaseSpan::new(Duration::ZERO, Duration::from_millis(10))),
        Some(PhaseSpan::new(
            Duration::from_millis(10),
            Duration::from_millis(5),
        )),
        Some(PhaseSpan::new(
            Duration::from_millis(15),
            Duration::from_millis(25),
        )),
        Some(PhaseSpan::new(
            Duration::from_millis(40),
            Duration::from_millis(10),
        )),
        Some(Duration::from_millis(40)),
        Some(Duration::from_millis(50)),
        false,
        None,
    );
    let layout = WaterfallLayout::compute(
        Duration::from_millis(25),
        &timing,
        Duration::from_millis(100),
    );
    assert!(approx(layout.start, 0.25));
    assert!(approx(layout.end, 0.75));
    assert_eq!(layout.segments.len(), 4);
    assert!(
        layout.gaps.is_empty(),
        "expected no gaps: {:?}",
        layout.gaps
    );
    assert_eq!(
        layout.segments.first().map(|s| s.phase),
        Some(TimingPhase::Connect)
    );
    assert!(approx(
        layout.segments.first().map_or(0.0, |s| s.left),
        0.25
    ));
    assert!(approx(
        layout.segments.first().map_or(0.0, |s| s.right),
        0.35
    ));
    assert_eq!(
        layout.segments.get(2).map(|s| s.phase),
        Some(TimingPhase::Wait)
    );
    assert!(approx(layout.segments.get(2).map_or(0.0, |s| s.left), 0.40));
    assert!(approx(
        layout.segments.get(2).map_or(0.0, |s| s.right),
        0.65
    ));
    assert_eq!(
        layout.segments.get(3).map(|s| s.phase),
        Some(TimingPhase::Receive)
    );
    assert!(approx(layout.segments.get(3).map_or(0.0, |s| s.left), 0.65));
    assert!(approx(
        layout.segments.get(3).map_or(0.0, |s| s.right),
        0.75
    ));
}

#[test]
fn unobserved_phases_produce_blank_gaps_instead_of_zero_bars() {
    // Connect missing, gap before Send, Wait missing, Receive observed.
    let timing = ExchangeTiming::from_parts(
        None,
        Some(PhaseSpan::new(
            Duration::from_millis(10),
            Duration::from_millis(10),
        )),
        None,
        Some(PhaseSpan::new(
            Duration::from_millis(40),
            Duration::from_millis(10),
        )),
        Some(Duration::from_millis(40)),
        Some(Duration::from_millis(50)),
        false,
        None,
    );
    let layout = WaterfallLayout::compute(Duration::ZERO, &timing, Duration::from_millis(100));
    assert_eq!(
        layout.segments.iter().map(|s| s.phase).collect::<Vec<_>>(),
        vec![TimingPhase::Send, TimingPhase::Receive]
    );
    assert_eq!(layout.gaps.len(), 2);
    assert!(approx(layout.gaps.first().map_or(-1.0, |g| g.0), 0.0));
    assert!(approx(layout.gaps.first().map_or(-1.0, |g| g.1), 0.1));
    assert!(approx(layout.gaps.get(1).map_or(-1.0, |g| g.0), 0.2));
    assert!(approx(layout.gaps.get(1).map_or(-1.0, |g| g.1), 0.4));
}

#[test]
fn failed_or_in_flight_request_with_no_observed_phases_renders_as_single_gap() {
    let timing = ExchangeTiming::from_parts(
        None,
        None,
        None,
        None,
        Some(Duration::from_millis(30)),
        Some(Duration::from_millis(30)),
        false,
        None,
    );
    let layout = WaterfallLayout::compute(
        Duration::from_millis(20),
        &timing,
        Duration::from_millis(100),
    );
    assert_eq!(layout.segments, []);
    assert_eq!(layout.gaps.len(), 1);
    assert!(approx(layout.gaps.first().map_or(-1.0, |g| g.0), 0.20));
    assert!(approx(layout.gaps.first().map_or(-1.0, |g| g.1), 0.50));
}

#[test]
fn handles_zero_total_window_and_zero_duration_phases_safely() {
    let timing = ExchangeTiming::from_parts(
        Some(PhaseSpan::new(Duration::ZERO, Duration::ZERO)),
        Some(PhaseSpan::new(Duration::ZERO, Duration::ZERO)),
        Some(PhaseSpan::new(Duration::ZERO, Duration::ZERO)),
        Some(PhaseSpan::new(Duration::ZERO, Duration::ZERO)),
        Some(Duration::ZERO),
        Some(Duration::ZERO),
        false,
        None,
    );
    let zero_window = WaterfallLayout::compute(Duration::ZERO, &timing, Duration::ZERO);
    assert!(approx(zero_window.start, 0.0));
    assert!(approx(zero_window.end, 0.0));
    assert_eq!(zero_window.segments, []);
    assert_eq!(zero_window.gaps, []);

    let positive_window = WaterfallLayout::compute(
        Duration::from_millis(10),
        &timing,
        Duration::from_millis(50),
    );
    assert!(approx(positive_window.start, 0.2));
    assert!(approx(positive_window.end, 0.2));
    assert_eq!(positive_window.segments, []);
    assert_eq!(positive_window.gaps, []);
}

#[test]
fn timeline_window_is_order_independent_and_uses_earliest_start()
-> Result<(), Box<dyn std::error::Error>> {
    let first = ExchangeBuilder::http(Method::GET, "http://example.test/1")?
        .connect_time(Duration::from_millis(5))
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let second = ExchangeBuilder::http(Method::GET, "http://example.test/2")?
        .fail(FailureStage::Connect, "refused")?;
    let third = ExchangeBuilder::http(Method::GET, "http://example.test/3")?
        .respond(ResponseFixture::new(StatusCode::OK).body("part", BodyLifecycle::Streaming))?;
    let now = third.started() + Duration::from_millis(40);

    let forward = TimelineWindow::from_exchanges(&[&first, &second, &third], now)
        .ok_or("missing timeline")?;
    let reversed = TimelineWindow::from_exchanges(&[&third, &second, &first], now)
        .ok_or("missing reversed timeline")?;
    assert_eq!(forward, reversed);
    assert_eq!(forward.start_offset(first.started()), Duration::ZERO);
    assert!(forward.total() >= Duration::from_millis(40));
    assert_eq!(TimelineWindow::from_exchanges(&[], now), None);
    Ok(())
}

#[test]
fn formats_scale_across_millisecond_and_second_ranges() {
    assert_eq!(format_scale(Duration::ZERO), None);
    assert_eq!(
        format_scale(Duration::from_micros(2_500)),
        Some("2.5 ms".to_owned())
    );
    assert_eq!(
        format_scale(Duration::from_millis(145)),
        Some("145 ms".to_owned())
    );
    assert_eq!(
        format_scale(Duration::from_millis(1_250)),
        Some("1.25 s".to_owned())
    );
    assert_eq!(
        format_scale(Duration::from_millis(12_340)),
        Some("12.3 s".to_owned())
    );
}

#[test]
fn segment_pixel_range_clamps_subpixel_bars_inside_track() {
    let track = Rect::from_min_max(Pos2::new(10.0, 0.0), Pos2::new(110.0, 26.0));
    let (x0, x1) = segment_pixel_range(track, 0.5, 0.5001);
    assert!((x0 - 60.0).abs() < 1e-3);
    assert!((x1 - 62.0).abs() < 1e-3);

    let (end_x0, end_x1) = segment_pixel_range(track, 0.999, 1.0);
    assert!((end_x1 - 110.0).abs() < 1e-3);
    assert!((end_x0 - 108.0).abs() < 1e-3);
}

#[test]
fn unobserved_dashed_gap_uses_contrast_verified_secondary_color() {
    fn collect_horizontal_lines(shape: &egui::Shape, out: &mut Vec<egui::Color32>) {
        match shape {
            egui::Shape::LineSegment { points, stroke }
                if (points[0].y - points[1].y).abs() < 1e-3
                    && (points[1].x - points[0].x).abs() > 0.5 =>
            {
                out.push(stroke.color);
            }
            egui::Shape::Vec(items) => {
                for item in items {
                    collect_horizontal_lines(item, out);
                }
            }
            _ => {}
        }
    }

    let timing = ExchangeTiming::from_parts(
        None,
        None,
        None,
        None,
        Some(Duration::from_millis(60)),
        Some(Duration::from_millis(60)),
        false,
        None,
    );
    let layout = WaterfallLayout::compute(
        Duration::from_millis(10),
        &timing,
        Duration::from_millis(100),
    );

    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        let tokens = ThemeTokens::for_theme(theme);
        let ctx = egui::Context::default();
        let viewport = Rect::from_min_size(Pos2::ZERO, egui::vec2(120.0, Layout::TABLE_ROW_HEIGHT));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        paint_cell(ui.painter(), viewport, &layout, false, &tokens);
                    });
            },
        );
        output.textures_delta.clear();

        let mut dash_colors = Vec::new();
        for clipped in &output.shapes {
            collect_horizontal_lines(&clipped.shape, &mut dash_colors);
        }
        assert!(
            !dash_colors.is_empty(),
            "expected dashed gap segments for {theme:?}"
        );
        assert!(
            dash_colors
                .iter()
                .all(|&color| color == tokens.text.secondary),
            "expected all dashed gap segments to use tokens.text.secondary for {theme:?}, got {dash_colors:?}"
        );
    }
}
