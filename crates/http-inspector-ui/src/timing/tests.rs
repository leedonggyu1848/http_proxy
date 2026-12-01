use super::*;
use http::{Method, StatusCode};
use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, FailureStage, ResponseFixture};

#[test]
fn keeps_unobserved_phases_none_in_entries_and_spans() -> Result<(), Box<dyn std::error::Error>> {
    let failed = ExchangeBuilder::http(Method::GET, "http://example.test/fail")?
        .fail(FailureStage::Connect, "refused")?;
    let now = Instant::now();
    let timing = ExchangeTiming::from_exchange(&failed, now);
    for phase in TimingPhase::ALL {
        assert_eq!(timing.span(phase), None);
    }
    let entries = timing.entries(failed.outcome(), Language::English);
    for entry in entries.iter().take(4) {
        assert_eq!(entry.millis, None);
        assert_eq!(entry.value_text(Language::English), "—");
    }
    assert!(entries.get(4).is_some_and(|entry| entry.millis.is_some()));
    assert!(entries.get(5).is_some_and(|entry| entry.millis.is_some()));
    assert!(!timing.is_running());
    Ok(())
}

#[test]
fn tracks_in_flight_and_streaming_responses_as_running() -> Result<(), Box<dyn std::error::Error>> {
    let pending = ExchangeBuilder::http(Method::GET, "http://example.test/pending")?.in_flight()?;
    let future = pending.started() + Duration::from_millis(45);
    let pending_timing = ExchangeTiming::from_exchange(&pending, future);
    assert!(pending_timing.is_running());
    assert_eq!(pending_timing.observed_end(), Duration::from_millis(45));
    let entries = pending_timing.entries(pending.outcome(), Language::English);
    assert_eq!(
        entries
            .get(4)
            .map(|entry| entry.value_text(Language::English)),
        Some("45 ms…".to_owned())
    );
    assert_eq!(entries.get(5).and_then(|entry| entry.millis), None);

    let streaming = ExchangeBuilder::http(Method::GET, "http://example.test/stream")?
        .connect_time(Duration::from_millis(5))
        .respond(ResponseFixture::new(StatusCode::OK).body("chunk", BodyLifecycle::Streaming))?;
    let streaming_future = streaming.started() + Duration::from_millis(80);
    let streaming_timing = ExchangeTiming::from_exchange(&streaming, streaming_future);
    assert!(streaming_timing.is_running());
    assert_eq!(streaming_timing.span(TimingPhase::Receive), None);
    assert_eq!(streaming_timing.observed_end(), Duration::from_millis(80));
    Ok(())
}

#[test]
fn observed_end_takes_furthest_of_complete_settled_and_phase_spans() {
    let timing = ExchangeTiming::from_parts(
        Some(PhaseSpan::new(Duration::ZERO, Duration::from_millis(10))),
        Some(PhaseSpan::new(
            Duration::from_millis(12),
            Duration::from_millis(4),
        )),
        None,
        Some(PhaseSpan::new(
            Duration::from_millis(20),
            Duration::from_millis(15),
        )),
        Some(Duration::from_millis(20)),
        Some(Duration::from_millis(35)),
        false,
        None,
    );
    assert_eq!(timing.observed_end(), Duration::from_millis(35));
    assert_eq!(
        timing.span(TimingPhase::Connect),
        Some(PhaseSpan::new(Duration::ZERO, Duration::from_millis(10)))
    );
    assert_eq!(timing.span(TimingPhase::Wait), None);
}

#[test]
fn omits_connect_phase_for_reused_upstream_connection() -> Result<(), Box<dyn std::error::Error>> {
    let reused = ExchangeBuilder::http(Method::GET, "http://example.test/reused")?
        .connect_time(Duration::from_millis(12))
        .reused_connection(http_inspector_app::exchange::ConnectionId::new(9))
        .respond(ResponseFixture::new(StatusCode::OK).body("ok", BodyLifecycle::Complete))?;
    let timing = ExchangeTiming::from_exchange(&reused, Instant::now());
    assert_eq!(timing.span(TimingPhase::Connect), None);
    let entries = timing.entries(reused.outcome(), Language::English);
    assert_eq!(entries.first().and_then(|entry| entry.millis), None);
    assert_eq!(
        entries
            .first()
            .map(|entry| entry.value_text(Language::English)),
        Some("—".to_owned())
    );
    assert!(entries.get(4).is_some_and(|entry| entry.millis.is_some()));
    assert!(entries.get(5).is_some_and(|entry| entry.millis.is_some()));
    Ok(())
}
