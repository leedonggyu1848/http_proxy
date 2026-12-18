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
    removed: Vec<(RecordId, Option<NodeId>)>,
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
            CaptureEvent::RecordRemoved { id, node } => self.removed.push((id, node)),
            CaptureEvent::SessionCleared => {
                self.added.clear();
                self.settled.clear();
                self.removed.clear();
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
fn mixed_live_and_settled_records_keep_delivery_order() {
    let mut pipeline = AnalysisPipeline::disabled();
    pipeline.register(Box::new(CountingAnalyzer::default()));
    let writers = std::array::from_fn::<_, 4, _>(|_| in_flight_writer());
    for writer in &writers {
        pipeline.record_added(writer.exchange());
    }
    let [first, second, third, fourth] = writers;
    let expected = [&second, &fourth, &first, &third].map(|writer| writer.exchange().id());

    assert!(fourth.settle(Outcome::Cancelled));
    assert!(second.settle(Outcome::Cancelled));
    assert!(pipeline.update());
    assert!(third.settle(Outcome::Cancelled));
    assert!(first.settle(Outcome::Cancelled));
    assert!(pipeline.update());
    assert!(!pipeline.update());
    assert_eq!(
        pipeline
            .analyzer::<CountingAnalyzer>()
            .map(|counter| counter.settled.as_slice()),
        Some(expected.as_slice())
    );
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

#[test]
fn record_removed_updates_custom_analyzers_idempotently_and_cancels_watched()
-> Result<(), Box<dyn Error>> {
    let mut pipeline = AnalysisPipeline::disabled();
    pipeline.register(Box::new(CountingAnalyzer::default()));

    let done = finished_exchange("/done")?;
    let done_id = done.id();
    let pending = in_flight_writer();
    let pending_id = pending.exchange().id();
    let unplaced = ExchangeBuilder::http(Method::GET, "http://./unplaced")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let unplaced_id = unplaced.id();

    pipeline.record_added(&done);
    pipeline.record_added(pending.exchange());
    pipeline.record_added(&unplaced);

    // Pending settles in background, then is deleted BEFORE `update()` runs.
    assert!(pending.settle(Outcome::Cancelled));
    assert_eq!(
        pipeline.records_removed(&[done_id, done_id, pending_id, unplaced_id]),
        3
    );
    // Repeat removal is idempotent and emits no duplicate events.
    assert_eq!(pipeline.records_removed(&[done_id, pending_id]), 0);
    assert!(!pipeline.update());

    let counter = pipeline
        .analyzer::<CountingAnalyzer>()
        .ok_or("analyzer not registered")?;
    assert_eq!(counter.removed.len(), 3);
    let &(first_removed_id, done_node) = counter.removed.first().ok_or("missing first removal")?;
    assert_eq!(first_removed_id, done_id);
    let done_node = done_node.ok_or("expected placed node for /done")?;
    assert_eq!(counter.removed.get(1).map(|(id, _)| *id), Some(pending_id));
    assert_eq!(counter.removed.get(2).map(|(id, _)| *id), Some(unplaced_id));
    // `pending` never receives a late `RecordSettled` after removal.
    assert!(!counter.settled.contains(&pending_id));
    assert_eq!(pipeline.url_map().node_count(), 0);
    // The node ID delivered in `RecordRemoved` is already pruned and must stay
    // invalid even after a later exchange reuses its arena slot.
    assert!(pipeline.url_map().node(done_node).is_none());
    let replacement = finished_exchange("/reused")?;
    pipeline.record_added(&replacement);
    assert!(pipeline.url_map().node(done_node).is_none());
    Ok(())
}

struct GatedBodySource {
    blocked_id: RecordId,
    entered: mpsc::SyncSender<()>,
    release: std::sync::Mutex<mpsc::Receiver<()>>,
    inner: MemoryBodySource,
}

impl BodySource for GatedBodySource {
    fn read(
        &self,
        exchange: &Exchange,
        side: BodySide,
        max_decoded_bytes: usize,
    ) -> http_inspector_exchange::ReadBodyOutcome {
        if exchange.id() == self.blocked_id && side == BodySide::Request {
            let _ = self.entered.send(());
            let _ = self
                .release
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .recv_timeout(Duration::from_secs(5));
        }
        self.inner.read(exchange, side, max_decoded_bytes)
    }
}

fn json_post(url: &str, status: StatusCode, body: &str) -> Result<Exchange, Box<dyn Error>> {
    Ok(ExchangeBuilder::http(Method::POST, url)?
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .request_body(body.to_owned(), BodyLifecycle::Complete)
        .respond(ResponseFixture::new(status))?)
}

fn path_node(
    pipeline: &AnalysisPipeline,
    host: &str,
    segment: &str,
) -> Result<NodeId, Box<dyn Error>> {
    pipeline
        .url_map()
        .matching_node_ids(&crate::url_map::ViewNodeKey {
            origin: crate::url::OriginKey::new("http", host, None),
            path: vec![crate::url::PathSegmentPattern::Literal(segment.to_owned())],
        })
        .first()
        .copied()
        .ok_or_else(|| format!("missing /{segment} node for {host}").into())
}

fn wait_for_pipeline(
    pipeline: &mut AnalysisPipeline,
    wake_rx: &mpsc::Receiver<()>,
    description: &str,
    mut ready: impl FnMut(&AnalysisPipeline) -> bool,
) -> Result<(), Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready(pipeline) {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| format!("timed out waiting for {description}"))?;
        let _ = wake_rx.recv_timeout(remaining);
        let _ = pipeline.update();
    }
    Ok(())
}

#[test]
fn record_removed_drops_late_background_endpoint_analysis_and_keeps_evicted_history()
-> Result<(), Box<dyn Error>> {
    let evicted = json_post("http://keep.test/items", StatusCode::OK, r#"{"kept":1}"#)?;
    let slow_deleted = json_post(
        "http://drop.test/items",
        StatusCode::OK,
        r#"{"dropped":true}"#,
    )?;
    let after = json_post("http://after.test/items", StatusCode::OK, r#"{"ok":"yes"}"#)?;

    let inner = MemoryBodySource::new()
        .with_body(evicted.id(), BodySide::Request, r#"{"kept":1}"#)
        .with_body(slow_deleted.id(), BodySide::Request, r#"{"dropped":true}"#)
        .with_body(after.id(), BodySide::Request, r#"{"ok":"yes"}"#);
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let bodies = Arc::new(GatedBodySource {
        blocked_id: slow_deleted.id(),
        entered: entered_tx,
        release: std::sync::Mutex::new(release_rx),
        inner,
    });
    let (wake_tx, wake_rx) = mpsc::channel();
    let mut pipeline = AnalysisPipeline::start(bodies, move || {
        let _ = wake_tx.send(());
    });

    pipeline.record_added(&evicted);
    pipeline.record_evicted(&evicted);
    pipeline.record_added(&slow_deleted);
    let drop_node = path_node(&pipeline, "drop.test", "items")?;
    pipeline.record_added(&after);

    entered_rx.recv_timeout(Duration::from_secs(5))?;
    assert_eq!(pipeline.records_removed(&[slow_deleted.id()]), 1);
    assert_eq!(pipeline.records_removed(&[evicted.id()]), 0);
    let _ = release_tx.send(());

    let after_node = path_node(&pipeline, "after.test", "items")?;
    let kept_node = path_node(&pipeline, "keep.test", "items")?;
    wait_for_pipeline(
        &mut pipeline,
        &wake_rx,
        "after.test and keep.test schemas",
        |p| {
            !p.endpoint_schemas().merged(&[after_node]).is_empty()
                && !p.endpoint_schemas().merged(&[kept_node]).is_empty()
        },
    )?;

    assert_eq!(pipeline.endpoint_schemas().merged(&[drop_node]).len(), 0);
    assert_eq!(
        pipeline
            .endpoint_schemas()
            .request_count(&[kept_node], &Method::POST),
        1
    );
    assert_eq!(
        pipeline
            .endpoint_schemas()
            .request_count(&[after_node], &Method::POST),
        1
    );
    Ok(())
}

#[test]
fn record_removed_rebuilds_drained_endpoint_schema_preserving_survivors()
-> Result<(), Box<dyn Error>> {
    let first = json_post(
        "http://api.example.test/users",
        StatusCode::OK,
        r#"{"keep_field":1}"#,
    )?;
    let second = json_post(
        "http://api.example.test/users",
        StatusCode::CREATED,
        r#"{"drop_field":"bye"}"#,
    )?;
    let bodies = Arc::new(
        MemoryBodySource::new()
            .with_body(first.id(), BodySide::Request, r#"{"keep_field":1}"#)
            .with_body(second.id(), BodySide::Request, r#"{"drop_field":"bye"}"#),
    );
    let (wake_tx, wake_rx) = mpsc::channel();
    let mut pipeline = AnalysisPipeline::start(bodies, move || {
        let _ = wake_tx.send(());
    });
    pipeline.record_added(&first);
    pipeline.record_added(&second);

    let node = path_node(&pipeline, "api.example.test", "users")?;
    wait_for_pipeline(&mut pipeline, &wake_rx, "two POST /users schemas", |p| {
        p.endpoint_schemas().request_count(&[node], &Method::POST) >= 2
    })?;

    assert_eq!(pipeline.records_removed(&[second.id()]), 1);
    assert_eq!(
        pipeline
            .endpoint_schemas()
            .request_count(&[node], &Method::POST),
        1
    );
    let merged = pipeline.endpoint_schemas().merged(&[node]);
    let (_, schema) = merged.first().ok_or("missing surviving schema")?;
    let req_body = schema
        .request_bodies()
        .get("application/json")
        .ok_or("missing request body schema")?;
    assert!(req_body.fields().fields().contains_key("keep_field"));
    assert!(!req_body.fields().fields().contains_key("drop_field"));

    // Removing the last record on the endpoint removes the endpoint completely.
    assert_eq!(pipeline.records_removed(&[first.id()]), 1);
    assert_eq!(pipeline.endpoint_schemas().merged(&[node]).len(), 0);
    Ok(())
}

#[test]
fn heavy_eviction_keeps_history_and_bounds_retained_tracking() -> Result<(), Box<dyn Error>> {
    let mut list = crate::filter::RecordList::new(2);
    let mut pipeline = AnalysisPipeline::disabled();
    let mut ids = Vec::new();
    for index in 0..20_u32 {
        let host = if index % 2 == 0 {
            "shared.test"
        } else {
            "other.test"
        };
        let exchange = json_post(
            &format!("http://{host}/items"),
            StatusCode::OK,
            &format!(r#"{{"n":{index}}}"#),
        )?;
        ids.push(exchange.id());
        pipeline.record_added(&exchange);
        if let Some(evicted) = list.push(exchange) {
            pipeline.record_evicted(&evicted);
        }
    }

    assert_eq!(pipeline.placements.len(), 2);
    // Deleting all 20 IDs removes only the 2 currently retained records.
    assert_eq!(pipeline.records_removed(&ids), 2);
    assert!(pipeline.placements.is_empty());

    let shared_node = path_node(&pipeline, "shared.test", "items")?;
    let other_node = path_node(&pipeline, "other.test", "items")?;
    assert_eq!(
        pipeline
            .url_map()
            .node(shared_node)
            .map(|n| n.direct.request_count),
        Some(9)
    );
    assert_eq!(
        pipeline
            .url_map()
            .node(other_node)
            .map(|n| n.direct.request_count),
        Some(9)
    );
    Ok(())
}
