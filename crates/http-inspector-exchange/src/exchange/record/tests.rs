use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Wake, Waker};

use http::{Method, StatusCode, Version};

use super::*;
use crate::exchange::{BodyPreviewWriter, FailureStage, HeaderPreview, MediaType, TunnelWriter};

fn start() -> ExchangeWriter {
    ExchangeWriter::start(
        RecordId::new(1),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::GET,
            "http://example.invalid/".to_owned(),
            HeaderPreview::default(),
            Vec::new(),
        ),
    )
}

fn start_connect() -> ExchangeWriter {
    ExchangeWriter::start(
        RecordId::new(1),
        SessionId::next(),
        CaptureSource::Connect,
        CapturedRequest::new(
            Method::CONNECT,
            "example.invalid:443".to_owned(),
            HeaderPreview::default(),
            Vec::new(),
        ),
    )
}

#[test]
fn request_version_defaults_to_http_11_and_can_be_set() {
    let request = CapturedRequest::new(
        Method::GET,
        "https://example.invalid/".to_owned(),
        HeaderPreview::default(),
        Vec::new(),
    );
    assert_eq!(request.version(), Version::HTTP_11);
    assert_eq!(
        request.with_version(Version::HTTP_2).version(),
        Version::HTTP_2
    );
}

#[test]
fn response_media_type_uses_first_retained_value_without_parameters() {
    let response = |headers| {
        CapturedResponse::new(
            StatusCode::OK,
            Version::HTTP_11,
            "OK".into(),
            headers,
            BodyPreviewWriter::new(16).preview(),
        )
    };
    assert_eq!(response(HeaderPreview::default()).media_type(), None);
    let headers = HeaderPreview::new(
        vec![
            crate::exchange::CapturedHeader::new(
                "Content-Type".into(),
                " application/problem+json ; charset=utf-8".into(),
            ),
            crate::exchange::CapturedHeader::new("content-type".into(), "text/plain".into()),
        ],
        false,
    );
    assert_eq!(
        response(headers).media_type().map(MediaType::essence),
        Some("application/problem+json")
    );
}

#[test]
fn request_media_type_is_parsed_from_captured_headers() {
    let request = |value: &str| {
        let headers = HeaderPreview::new(
            vec![crate::exchange::CapturedHeader::new(
                "content-type".into(),
                value.into(),
            )],
            false,
        );
        CapturedRequest::new(
            Method::POST,
            "http://example.invalid/".into(),
            headers,
            Vec::new(),
        )
    };
    assert_eq!(
        request("Application/X-WWW-Form-Urlencoded; charset=utf-8")
            .media_type()
            .map(MediaType::essence),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(request("not a media type").media_type(), None);
}

#[test]
fn borrows_request_and_response_message_metadata() {
    let request_headers = HeaderPreview::new(
        vec![crate::exchange::CapturedHeader::new(
            "content-type".into(),
            "application/json".into(),
        )],
        false,
    );
    let writer = ExchangeWriter::start(
        RecordId::new(1),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::POST,
            "http://example.invalid/".into(),
            request_headers,
            Vec::new(),
        ),
    );
    let exchange = writer.exchange().clone();
    let request = exchange.message(crate::exchange::BodySide::Request);
    assert!(request.is_some_and(|message| message.body().is_none()));
    assert!(
        request
            .is_some_and(|message| std::ptr::eq(message.headers(), exchange.request().headers()))
    );
    assert_eq!(
        request.and_then(|message| message.media_type().map(MediaType::essence)),
        Some("application/json")
    );
    assert!(
        exchange
            .message(crate::exchange::BodySide::Response)
            .is_none()
    );

    let request_body = BodyPreviewWriter::new(8);
    writer.attach_request_body(request_body.preview());
    let request = exchange.message(crate::exchange::BodySide::Request);
    assert!(request.is_some_and(|message| {
        message
            .body()
            .zip(exchange.request().body())
            .is_some_and(|(view, original)| std::ptr::eq(view, original))
    }));

    let response_headers = HeaderPreview::new(
        vec![crate::exchange::CapturedHeader::new(
            "content-type".into(),
            "text/plain".into(),
        )],
        false,
    );
    let response_body = BodyPreviewWriter::new(8);
    writer.settle(Outcome::Response(CapturedResponse::new(
        StatusCode::OK,
        Version::HTTP_11,
        "OK".into(),
        response_headers,
        response_body.preview(),
    )));
    let response = exchange.message(crate::exchange::BodySide::Response);
    assert!(matches!(exchange.outcome(), Outcome::Response(_)));
    if let Outcome::Response(captured_response) = exchange.outcome() {
        assert!(response.is_some_and(|message| {
            message
                .body()
                .is_some_and(|body| std::ptr::eq(body, captured_response.body()))
        }));
        assert!(
            response.is_some_and(|message| std::ptr::eq(
                message.headers(),
                captured_response.headers()
            ))
        );
    }
    assert_eq!(
        response.and_then(|message| message.media_type().map(MediaType::essence)),
        Some("text/plain")
    );
}

#[test]
fn omits_response_message_for_non_response_outcomes() {
    for outcome in [
        Outcome::Failed {
            stage: FailureStage::Connect,
            message: String::new(),
        },
        Outcome::Cancelled,
        Outcome::Incomplete,
        Outcome::InspectionEstablished,
        Outcome::Tunnel(TunnelWriter::new().preview()),
    ] {
        let writer = if matches!(
            &outcome,
            Outcome::Tunnel(_) | Outcome::InspectionEstablished
        ) {
            start_connect()
        } else {
            start()
        };
        let exchange = writer.exchange().clone();
        writer.settle(outcome);
        assert!(
            exchange
                .message(crate::exchange::BodySide::Response)
                .is_none()
        );
        assert!(
            exchange
                .message(crate::exchange::BodySide::Request)
                .is_some()
        );
    }
}

#[test]
fn classifies_outcomes_and_live_transfer_bytes() {
    let pending = start();
    let pending = pending.exchange();
    assert!(pending.is_live());
    assert_eq!(pending.received_bytes(), None);
    assert!(!pending.outcome().is_failure());
    for outcome in [
        Outcome::Cancelled,
        Outcome::Incomplete,
        Outcome::Failed {
            stage: FailureStage::Connect,
            message: String::new(),
        },
        Outcome::InspectionEstablished,
    ] {
        let writer = start();
        let record = writer.exchange();
        let failure = !matches!(outcome, Outcome::InspectionEstablished);
        writer.settle(outcome);
        assert_eq!(record.outcome().is_failure(), failure);
        assert!(!record.is_live());
        assert_eq!(record.received_bytes(), None);
    }
    let body = BodyPreviewWriter::new(8);
    body.observe(b"abc");
    let writer = start();
    let record = writer.exchange();
    writer.settle(response(&body.preview()));
    assert!(record.is_live());
    assert!(!record.outcome().is_failure());
    assert_eq!(record.received_bytes(), Some(3));
    body.complete();
    assert!(!record.is_live());
    for state in 0..4 {
        let tunnel = TunnelWriter::new();
        tunnel.add_upstream_to_client(7);
        let writer = start();
        let record = writer.exchange();
        writer.settle(Outcome::Tunnel(tunnel.preview()));
        match state {
            1 => tunnel.close(),
            2 => tunnel.fail(FailureStage::Tunnel, String::new()),
            3 => tunnel.abandon(),
            _ => (),
        }
        assert_eq!(record.is_live(), state == 0);
        assert_eq!(record.outcome().is_failure(), state >= 2);
        assert_eq!(record.received_bytes(), Some(7));
    }
}

#[test]
fn starts_in_flight_with_unobserved_timing() {
    let writer = start();
    let exchange = writer.exchange();
    assert!(exchange.outcome().is_in_flight());
    assert_eq!(exchange.timing(), Timing::default());
    assert!(exchange.request().body().is_none());
}

#[test]
fn keeps_the_first_settlement() {
    let writer = start();
    let exchange = writer.exchange();
    assert!(writer.settle(Outcome::Cancelled));
    assert!(!writer.settle(Outcome::Incomplete));
    assert!(matches!(exchange.outcome(), Outcome::Cancelled));
    assert!(exchange.timing().settled().is_some());
    assert_eq!(exchange.elapsed(), exchange.elapsed());
}

#[test]
fn clones_share_progress() {
    let writer = start();
    let view = writer.exchange().clone();
    writer.record_connect(Duration::from_millis(3));
    writer.attach_request_body(BodyPreviewWriter::new(8).preview());
    assert!(writer.settle(Outcome::InspectionEstablished));
    assert_eq!(view.timing().connect(), Some(Duration::from_millis(3)));
    assert!(view.request().body().is_some());
    assert!(matches!(view.outcome(), Outcome::InspectionEstablished));
}

#[test]
fn upgraded_response_tracks_connection_lifecycle_and_bytes() {
    for state in 0..4 {
        let tunnel = TunnelWriter::new();
        tunnel.add_upstream_to_client(7);
        let body = BodyPreviewWriter::new(8);
        let writer = start();
        let record = writer.exchange();
        writer.settle(Outcome::Response(
            CapturedResponse::new(
                StatusCode::SWITCHING_PROTOCOLS,
                Version::HTTP_11,
                "Switching Protocols".to_owned(),
                HeaderPreview::default(),
                body.preview(),
            )
            .with_upgrade(tunnel.preview()),
        ));
        body.complete();
        match state {
            1 => tunnel.close(),
            2 => tunnel.fail(FailureStage::Tunnel, String::new()),
            3 => tunnel.abandon(),
            _ => {}
        }
        assert_eq!(record.received_bytes(), Some(7));
        assert_eq!(record.is_live(), state == 0);
        assert_eq!(record.outcome().is_failure(), state >= 2);
    }
}

fn response(body: &BodyPreview) -> Outcome {
    Outcome::Response(CapturedResponse::new(
        StatusCode::OK,
        Version::HTTP_11,
        "OK".to_owned(),
        HeaderPreview::default(),
        body.clone(),
    ))
}

#[test]
fn splits_a_response_into_consecutive_phases() {
    let writer = start();
    let exchange = writer.exchange();
    let request_body = BodyPreviewWriter::new(8);
    let response_body = BodyPreviewWriter::new(8);
    writer.record_connect(Duration::from_millis(1));
    writer.attach_request_body(request_body.preview());
    assert_eq!(exchange.timing().send(), None);
    assert_eq!(exchange.timing().send_span(), None);
    request_body.complete();
    assert!(writer.settle(response(&response_body.preview())));

    let streaming = exchange.timing();
    assert_eq!(
        streaming.connect_span(),
        Some(PhaseSpan::new(Duration::ZERO, Duration::from_millis(1)))
    );
    assert!(streaming.send().is_some());
    assert!(streaming.wait().is_some());
    assert_eq!(streaming.receive(), None);
    assert_eq!(streaming.receive_span(), None);
    assert_eq!(streaming.complete(), None);

    response_body.interrupt();
    let ended = exchange.timing();
    let send = ended.send_span();
    let wait = ended.wait_span();
    let receive = ended.receive_span();
    assert_eq!(send.map(|span| span.duration()), ended.send());
    assert_eq!(wait.map(|span| span.duration()), ended.wait());
    assert_eq!(receive.map(|span| span.duration()), ended.receive());
    assert_eq!(send.map(|span| span.end()), wait.map(|span| span.start()));
    assert_eq!(wait.map(|span| span.end()), ended.settled());
    assert_eq!(receive.map(|span| span.start()), ended.settled());
    assert_eq!(receive.map(|span| span.end()), ended.complete());
    let receive = ended.receive().unwrap_or_default();
    let settled = ended.settled().unwrap_or_default();
    assert_eq!(ended.complete(), Some(settled + receive));
}

#[test]
fn leaves_wait_unobserved_when_the_response_beats_the_request_body() {
    let writer = start();
    let exchange = writer.exchange();
    let request_body = BodyPreviewWriter::new(8);
    writer.attach_request_body(request_body.preview());
    assert!(writer.settle(response(&BodyPreviewWriter::new(8).preview())));
    request_body.cancel();
    let timing = exchange.timing();
    assert!(timing.send().is_some());
    assert!(timing.send_span().is_some());
    assert_eq!(timing.wait(), None);
    assert_eq!(timing.wait_span(), None);
}

#[test]
fn completes_other_outcomes_when_they_settle() {
    let writer = start();
    let exchange = writer.exchange();
    assert!(writer.settle(Outcome::Failed {
        stage: FailureStage::Connect,
        message: "refused".to_owned(),
    }));
    let timing = exchange.timing();
    assert_eq!(timing.complete(), timing.settled());
    assert_eq!(
        (
            timing.connect_span(),
            timing.send_span(),
            timing.wait_span(),
            timing.receive_span()
        ),
        (None, None, None, None)
    );
}

struct WokenFlag(AtomicBool);

impl Wake for WokenFlag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn wakes_a_waiter_when_settled() {
    let writer = start();
    let exchange = writer.exchange();
    let woken = Arc::new(WokenFlag(AtomicBool::new(false)));
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    let mut waiting = pin!(exchange.settled());
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    assert!(!woken.0.load(Ordering::SeqCst));
    assert!(writer.settle(Outcome::Incomplete));
    assert!(woken.0.load(Ordering::SeqCst));
    assert!(matches!(
        waiting.as_mut().poll(&mut cx),
        Poll::Ready(Outcome::Incomplete)
    ));
}

#[test]
fn returns_at_once_when_already_settled() {
    let writer = start();
    let exchange = writer.exchange();
    assert!(writer.settle(Outcome::Cancelled));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(
        pin!(exchange.settled()).poll(&mut cx),
        Poll::Ready(Outcome::Cancelled)
    ));
}

#[test]
fn records_upstream_connection_and_hides_connect_timing_when_reused() {
    let fresh_writer = start();
    let conn_id = ConnectionId::new(11);
    fresh_writer.record_connect(Duration::from_millis(4));
    fresh_writer.record_upstream_connection(UpstreamConnection::fresh(conn_id));
    assert_eq!(
        fresh_writer.exchange().upstream_connection(),
        Some(UpstreamConnection::fresh(conn_id))
    );
    assert_eq!(
        fresh_writer.exchange().timing().connect(),
        Some(Duration::from_millis(4))
    );

    let reused_writer = start();
    reused_writer.record_upstream_connection(UpstreamConnection::reused(conn_id));
    assert_eq!(
        reused_writer.exchange().upstream_connection(),
        Some(UpstreamConnection::reused(conn_id))
    );
    assert_eq!(reused_writer.exchange().timing().connect(), None);
    assert_eq!(reused_writer.exchange().timing().connect_span(), None);

    // Retrying a stale reused connection updates the connection to fresh.
    let retry_id = ConnectionId::new(12);
    reused_writer.record_connect(Duration::from_millis(6));
    reused_writer.record_upstream_connection(UpstreamConnection::fresh(retry_id));
    assert_eq!(
        reused_writer.exchange().upstream_connection(),
        Some(UpstreamConnection::fresh(retry_id))
    );
    assert_eq!(
        reused_writer.exchange().timing().connect(),
        Some(Duration::from_millis(6))
    );
}

#[test]
fn keeps_sequential_non_overlapping_timing_after_stale_connection_retry() {
    let writer = start();
    let exchange = writer.exchange();
    let stale_id = ConnectionId::new(20);
    let fresh_id = ConnectionId::new(21);

    // Attempt 1 on a reused connection: body preview completes early.
    writer.record_upstream_connection(UpstreamConnection::reused(stale_id));
    let request_body = BodyPreviewWriter::new(16);
    writer.attach_request_body(request_body.preview());
    request_body.complete();

    // Simulate stale connection failure and fresh dial before retrying send.
    let dial_started = Instant::now();
    let connect_duration = dial_started.elapsed();
    writer.record_connect_at(dial_started, connect_duration);
    writer.record_upstream_connection(UpstreamConnection::fresh(fresh_id));

    // Attempt 2 restarts the send phase and hides Attempt 1's stale ended_at
    // until the retried body finishes sending.
    let send_complete = writer.restart_send();
    assert_eq!(exchange.timing().send(), None);
    assert_eq!(exchange.timing().wait(), None);
    send_complete.finish();
    let response_body = BodyPreviewWriter::new(16);
    assert!(writer.settle(response(&response_body.preview())));

    let timing = exchange.timing();
    let connect = timing.connect_span();
    let send = timing.send_span();
    let wait = timing.wait_span();
    assert!(connect.is_some());
    assert!(send.is_some());
    assert!(wait.is_some());
    if let (Some(connect), Some(send), Some(wait)) = (connect, send, wait) {
        assert!(
            connect.end() <= send.start(),
            "connect {connect:?} must precede send {send:?}"
        );
        assert_eq!(send.end(), wait.start());
        assert_eq!(Some(wait.end()), timing.settled());
    }
}
