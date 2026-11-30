use std::error::Error;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use http::header::CONTENT_TYPE;
use http::{HeaderValue, Method, StatusCode};

use super::*;
use http_inspector_exchange::{
    BodyLifecycle, BodySide, CaptureSource, CapturedRequest, ExchangeWriter, HeaderPreview,
    MemoryBodySource, Outcome, RecordId, SessionId,
};
use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};

/// Test analyzer that counts records per event and is registered without
/// touching the UI.
#[derive(Debug, Default)]
struct CountingAnalyzer {
    added: Vec<(RecordId, Option<NodeId>)>,
    settled: Vec<RecordId>,
    clears: usize,
    polls: usize,
}

impl Analyzer for CountingAnalyzer {
    fn handle(&mut self, event: &CaptureEvent<'_>) {
        match *event {
            CaptureEvent::RecordAdded { exchange, node } => {
                self.added.push((exchange.id(), node));
            }
            CaptureEvent::RecordSettled { exchange, .. } => self.settled.push(exchange.id()),
            CaptureEvent::SessionCleared => {
                self.added.clear();
                self.settled.clear();
                self.clears += 1;
            }
        }
    }

    fn poll(&mut self) -> bool {
        self.polls += 1;
        false
    }
}

fn finished_exchange(path: &str) -> Result<Exchange, Box<dyn Error>> {
    Ok(
        ExchangeBuilder::http(Method::GET, format!("http://api.example.test{path}"))?
            .respond(ResponseFixture::new(StatusCode::OK).body("ok", BodyLifecycle::Complete))?,
    )
}

fn in_flight_writer() -> ExchangeWriter {
    ExchangeWriter::start(
        RecordId::next(),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::GET,
            "http://api.example.test/slow".to_owned(),
            HeaderPreview::default(),
            Vec::new(),
        ),
    )
}

#[test]
fn registered_analyzer_receives_events_with_url_map_placement() -> Result<(), Box<dyn Error>> {
    let mut pipeline = AnalysisPipeline::disabled();
    pipeline.register(Box::new(CountingAnalyzer::default()));

    let exchange = finished_exchange("/users/42")?;
    pipeline.record_added(&exchange);
    let _changed = pipeline.update();

    let counter = pipeline
        .analyzer::<CountingAnalyzer>()
        .ok_or("analyzer not registered")?;
    let placed = pipeline
        .url_map()
        .matching_node_ids(&crate::url_map::ViewNodeKey {
            origin: crate::url::OriginKey::new("http", "api.example.test", None),
            path: ["users", "42"]
                .into_iter()
                .map(|segment| crate::url::PathSegmentPattern::Literal(segment.to_owned()))
                .collect(),
        });
    assert_eq!(placed.len(), 1);
    assert_eq!(
        counter.added,
        vec![(exchange.id(), placed.first().copied())]
    );
    assert_eq!(counter.settled, vec![exchange.id()]);
    assert_eq!(counter.polls, 1);
    Ok(())
}

#[test]
fn in_flight_record_is_delivered_as_settled_once_it_finishes() {
    let mut pipeline = AnalysisPipeline::disabled();
    pipeline.register(Box::new(CountingAnalyzer::default()));
    let writer = in_flight_writer();
    let id = writer.exchange().id();

    pipeline.record_added(writer.exchange());
    let _changed = pipeline.update();
    let settled = |pipeline: &AnalysisPipeline| {
        pipeline
            .analyzer::<CountingAnalyzer>()
            .map(|counter| counter.settled.clone())
    };
    assert_eq!(settled(&pipeline), Some(Vec::new()));

    assert!(writer.settle(Outcome::Cancelled));
    assert!(pipeline.update());
    assert_eq!(settled(&pipeline), Some(vec![id]));
    assert!(!pipeline.update());
    assert_eq!(settled(&pipeline), Some(vec![id]));
}

#[test]
fn eviction_releases_live_requests_and_delivers_already_settled_requests()
-> Result<(), Box<dyn Error>> {
    let mut pipeline = AnalysisPipeline::start(Arc::new(MemoryBodySource::new()), || {});
    pipeline.register(Box::new(CountingAnalyzer::default()));
    let live = in_flight_writer();
    let settled = in_flight_writer();
    pipeline.record_added(live.exchange());
    pipeline.record_added(settled.exchange());

    assert!(settled.settle(Outcome::Cancelled));
    pipeline.record_evicted(live.exchange());
    pipeline.record_evicted(settled.exchange());

    assert!(pipeline.watched.is_empty());
    assert_eq!(pipeline.endpoint_schemas().skipped_requests(), 1);
    assert!(live.settle(Outcome::Cancelled));
    let _changed = pipeline.update();
    let counter = pipeline
        .analyzer::<CountingAnalyzer>()
        .ok_or("missing analyzer")?;
    assert_eq!(counter.settled, vec![settled.exchange().id()]);
    Ok(())
}

#[test]
fn records_beyond_the_watch_limit_get_no_settled_event() -> Result<(), Box<dyn Error>> {
    let mut pipeline = AnalysisPipeline::disabled();
    pipeline.register(Box::new(CountingAnalyzer::default()));
    let watched: Vec<ExchangeWriter> = (0..MAX_WATCHED_RECORDS)
        .map(|_| in_flight_writer())
        .collect();
    for writer in &watched {
        pipeline.record_added(writer.exchange());
    }
    assert_eq!(pipeline.unwatched_records(), 0);

    let overflow = in_flight_writer();
    pipeline.record_added(overflow.exchange());
    assert_eq!(pipeline.unwatched_records(), 1);

    let finished = finished_exchange("/done")?;
    pipeline.record_added(&finished);
    let settled = |pipeline: &AnalysisPipeline| {
        pipeline
            .analyzer::<CountingAnalyzer>()
            .map(|counter| counter.settled.clone())
    };
    assert_eq!(settled(&pipeline), Some(vec![finished.id()]));

    assert!(overflow.settle(Outcome::Cancelled));
    let _changed = pipeline.update();
    assert_eq!(settled(&pipeline), Some(vec![finished.id()]));
    let counter = pipeline
        .analyzer::<CountingAnalyzer>()
        .ok_or("analyzer not registered")?;
    assert_eq!(counter.added.len(), MAX_WATCHED_RECORDS + 2);

    pipeline.session_cleared();
    assert_eq!(pipeline.unwatched_records(), 0);
    Ok(())
}

#[test]
fn analyzers_run_in_registration_order() -> Result<(), Box<dyn Error>> {
    #[derive(Debug)]
    struct Ordered {
        label: &'static str,
        log: Arc<std::sync::Mutex<Vec<&'static str>>>,
    }
    impl Analyzer for Ordered {
        fn handle(&mut self, _event: &CaptureEvent<'_>) {
            if let Ok(mut log) = self.log.lock() {
                log.push(self.label);
            }
        }
    }

    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut pipeline = AnalysisPipeline::disabled();
    for label in ["first", "second"] {
        pipeline.register(Box::new(Ordered {
            label,
            log: Arc::clone(&log),
        }));
    }
    pipeline.record_added(&finished_exchange("/")?);
    let order = log.lock().map_err(|_| "poisoned")?.clone();
    assert_eq!(order, ["first", "second", "first", "second"]);
    Ok(())
}

#[test]
fn clear_resets_url_map_endpoint_schemas_and_every_analyzer() -> Result<(), Box<dyn Error>> {
    let exchange = ExchangeBuilder::http(Method::POST, "http://api.example.test/users")?
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .request_body(r#"{"name":"SECRET"}"#, BodyLifecycle::Complete)
        .respond(ResponseFixture::new(StatusCode::CREATED))?;
    let bodies = Arc::new(MemoryBodySource::new().with_body(
        exchange.id(),
        BodySide::Request,
        r#"{"name":"SECRET"}"#,
    ));
    let (wake_tx, wake_rx) = mpsc::channel();
    let mut pipeline = AnalysisPipeline::start(bodies, move || {
        let _ = wake_tx.send(());
    });
    pipeline.register(Box::new(CountingAnalyzer::default()));
    let writer = in_flight_writer();

    pipeline.record_added(&exchange);
    pipeline.record_added(writer.exchange());
    let deadline = Instant::now() + Duration::from_secs(5);
    while pipeline.endpoint_schemas().version() == 0 {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("timed out waiting for endpoint schema wake")?;
        wake_rx.recv_timeout(remaining)?;
        let _changed = pipeline.update();
    }
    let counter = pipeline
        .analyzer::<CountingAnalyzer>()
        .ok_or("analyzer not registered")?;
    assert_eq!(counter.added.len(), 2);
    let node = counter
        .added
        .first()
        .and_then(|(_, node)| *node)
        .ok_or("record not placed")?;
    assert_eq!(pipeline.endpoint_schemas().merged(&[node]).len(), 1);
    assert!(pipeline.url_map().node_count() > 0);

    pipeline.session_cleared();

    assert_eq!(pipeline.url_map().node_count(), 0);
    assert_eq!(pipeline.endpoint_schemas().merged(&[node]).len(), 0);
    let counter = pipeline
        .analyzer::<CountingAnalyzer>()
        .ok_or("analyzer not registered")?;
    assert_eq!(counter.clears, 1);
    assert_eq!(counter.added.len(), 0);
    assert_eq!(counter.settled.len(), 0);

    // The in-flight record belonged to the cleared session, so finishing
    // it later delivers nothing.
    assert!(writer.settle(Outcome::Cancelled));
    let _changed = pipeline.update();
    let counter = pipeline
        .analyzer::<CountingAnalyzer>()
        .ok_or("analyzer not registered")?;
    assert_eq!(counter.settled.len(), 0);
    Ok(())
}
