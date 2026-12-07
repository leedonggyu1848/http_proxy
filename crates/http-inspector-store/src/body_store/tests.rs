use super::*;
use http_inspector_exchange::{BodyLifecycle, BodySource, Outcome};

fn stored(store: &BodyStore, record: u64) -> Option<StoredBody> {
    store.wait_for_writer().ok()?;
    store.body(RecordId::new(record), BodySide::Response)
}

#[test]
fn records_chunks_and_the_end_of_a_body() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), 1024, 0)?;
    let mut recorder = BodyRecorder::new(store.clone(), 1, BodySide::Response);
    recorder.observe(b"hello ");
    recorder.observe(b"");
    recorder.observe(b"world");
    recorder.end(BodyLifecycle::Complete);
    recorder.end(BodyLifecycle::Cancelled);
    let body = stored(&store, 1);
    assert_eq!(body.map(|body| body.stored_bytes()), Some(11));
    assert!(body.is_some_and(|body| body.is_complete()));
    assert_eq!(store.used_bytes(), 11);
    Ok(())
}

#[test]
fn session_limit_keeps_an_exact_prefix_and_marks_the_gap() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), 8, 0)?;
    let mut first = BodyRecorder::new(store.clone(), 1, BodySide::Response);
    first.observe(b"12345");
    first.observe(b"6789");
    first.observe(b"0");
    first.end(BodyLifecycle::Complete);
    let body = stored(&store, 1);
    assert_eq!(body.map(|body| body.stored_bytes()), Some(5));
    assert_eq!(
        body.and_then(|body| body.gap()),
        Some(StoreGap::SessionLimit)
    );
    assert!(store.limit_reached());
    store.set_limit_bytes(100);
    assert!(!store.limit_reached());
    let mut second = BodyRecorder::new(store.clone(), 2, BodySide::Response);
    second.observe(b"more");
    second.end(BodyLifecycle::Complete);
    assert!(stored(&store, 2).is_some_and(|body| body.is_complete()));
    Ok(())
}

#[test]
fn full_queue_marks_the_body_without_waiting() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), u64::MAX, 0)?;
    store
        .shared
        .queued_bytes
        .store(QUEUE_BYTES, Ordering::Release);
    let mut recorder = BodyRecorder::new(store.clone(), 3, BodySide::Response);
    recorder.observe(b"dropped");
    store.shared.queued_bytes.store(0, Ordering::Release);
    recorder.observe(b"also skipped");
    recorder.end(BodyLifecycle::Complete);
    let body = stored(&store, 3);
    assert_eq!(body.map(|body| body.stored_bytes()), Some(0));
    assert_eq!(body.and_then(|body| body.gap()), Some(StoreGap::QueueFull));
    assert_eq!(
        store.used_bytes(),
        0,
        "a rejected chunk releases its reservation"
    );
    Ok(())
}

#[test]
fn low_disk_space_stops_storing() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), u64::MAX, u64::MAX)?;
    store.wait_for_writer()?;
    assert!(store.low_disk_space());
    let mut recorder = BodyRecorder::new(store.clone(), 4, BodySide::Response);
    recorder.observe(b"bytes");
    assert_eq!(
        stored(&store, 4).and_then(|body| body.gap()),
        Some(StoreGap::LowDiskSpace)
    );
    Ok(())
}

#[test]
fn dropping_the_last_handle_removes_the_session() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::open(root.path())?;
    let copy = store.clone();
    let directory = store.directory().to_path_buf();
    assert!(directory.join("data.bin").exists());
    drop(store);
    assert!(directory.exists(), "a remaining handle keeps the session");
    drop(copy);
    assert!(!directory.exists());
    Ok(())
}

#[test]
fn unknown_bodies_are_not_found() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::open(root.path())?;
    assert_eq!(store.body(RecordId::new(9), BodySide::Request), None);
    assert!(stored(&store, 9).is_none());
    Ok(())
}

#[test]
fn splits_encoding_layers() {
    assert_eq!(
        encoding_layers(&["GZIP, identity".to_owned(), " br ".to_owned()]),
        ["gzip", "br"]
    );
}

#[test]
fn read_complete_decoded_handles_complete_gzip_incomplete_and_oversized() -> io::Result<()> {
    use std::io::Write as _;

    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), 64 * 1024, 0)?;

    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(br#"{"ok":true,"count":3}"#)?;
    let gz = encoder.finish()?;

    let mut rec1 = BodyRecorder::new(store.clone(), 10, BodySide::Response);
    rec1.observe(&gz);
    rec1.end(BodyLifecycle::Complete);

    assert_eq!(
        store.read_complete_decoded(
            RecordId::new(10),
            BodySide::Response,
            &["gzip".to_owned()],
            1024,
        ),
        ReadBodyOutcome::Complete(br#"{"ok":true,"count":3}"#.to_vec())
    );
    // Oversized decoded cap returns TooLarge.
    assert_eq!(
        store.read_complete_decoded(
            RecordId::new(10),
            BodySide::Response,
            &["gzip".to_owned()],
            8,
        ),
        ReadBodyOutcome::TooLarge
    );
    // Unsupported encoding returns DecodeFailed.
    assert_eq!(
        store.read_complete_decoded(
            RecordId::new(10),
            BodySide::Response,
            &["lz4".to_owned()],
            1024,
        ),
        ReadBodyOutcome::DecodeFailed
    );

    // Interrupted body returns Incomplete.
    let mut rec2 = BodyRecorder::new(store.clone(), 11, BodySide::Response);
    rec2.observe(br#"{"partial":"#);
    rec2.end(BodyLifecycle::Interrupted);
    assert_eq!(
        store.read_complete_decoded(RecordId::new(11), BodySide::Response, &[], 1024),
        ReadBodyOutcome::Incomplete
    );
    assert_eq!(
        store.read_complete_decoded(RecordId::new(99), BodySide::Response, &[], 1024),
        ReadBodyOutcome::NotFound
    );
    Ok(())
}

#[test]
fn complete_body_reads_fall_back_to_disk_when_the_preview_is_cut()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_exchange::capture::BODY_PREVIEW_BYTES;
    use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};

    let respond = |body: Vec<u8>| {
        ExchangeBuilder::http(http::Method::GET, "http://example.test/")?
            .respond(ResponseFixture::new(http::StatusCode::OK).body(body, BodyLifecycle::Complete))
    };
    let short = respond(b"hello".to_vec())?;
    assert_eq!(
        PreviewBodies.read(&short, BodySide::Response, 1024),
        ReadBodyOutcome::Complete(b"hello".to_vec())
    );
    assert_eq!(
        PreviewBodies.read(&short, BodySide::Response, 2),
        ReadBodyOutcome::TooLarge
    );
    let mut bytes = vec![b'a'; BODY_PREVIEW_BYTES];
    bytes.extend_from_slice(b"tail");
    let long = respond(bytes.clone())?;
    assert_eq!(
        PreviewBodies.read(&long, BodySide::Response, usize::MAX),
        ReadBodyOutcome::Incomplete
    );

    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), bytes.len() as u64, 0)?;
    let mut recorder = BodyRecorder::new(store.clone(), long.id().value(), BodySide::Response);
    recorder.observe(&bytes);
    recorder.end(BodyLifecycle::Complete);
    assert_eq!(
        store.read(&long, BodySide::Response, bytes.len()),
        ReadBodyOutcome::Complete(bytes)
    );
    Ok(())
}

#[test]
fn message_absence_and_missing_request_preview_keep_distinct_read_results()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_exchange::ExchangeBuilder;

    let exchange =
        ExchangeBuilder::http(http::Method::POST, "http://example.test/")?.in_flight()?;
    assert_eq!(
        PreviewBodies.read(&exchange, BodySide::Request, 1024),
        ReadBodyOutcome::Complete(Vec::new())
    );
    assert_eq!(
        PreviewBodies.read_for_view(&exchange, BodySide::Request, SaveFormat::Decoded, 1024),
        ViewRead::Bytes {
            bytes: Vec::new(),
            coverage: ViewCoverage::Whole,
        }
    );
    assert_eq!(
        PreviewBodies.read(&exchange, BodySide::Response, 1024),
        ReadBodyOutcome::NotFound
    );
    assert_eq!(
        PreviewBodies.read_for_view(&exchange, BodySide::Response, SaveFormat::Decoded, 1024),
        ViewRead::NotFound
    );
    Ok(())
}

#[test]
fn save_body_uses_selected_message_metadata_and_response_status()
-> Result<(), Box<dyn std::error::Error>> {
    use http::header::{CONTENT_ENCODING, CONTENT_RANGE, CONTENT_TYPE};
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};

    let request = ExchangeBuilder::http(Method::GET, "http://example.test/file")?
        .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
        .header(CONTENT_RANGE, HeaderValue::from_static("bytes 0-1/4"));
    let pending = request.clone().in_flight()?;
    let request_save = SaveBody::new(
        &pending,
        BodySide::Request,
        SaveFormat::Decoded,
        PathBuf::new(),
    )
    .ok_or("missing request save")?;
    assert_eq!(
        request_save.media_type.as_ref().map(MediaType::essence),
        Some("text/plain")
    );
    assert_eq!(request_save.content_range(), None);
    assert!(
        SaveBody::new(
            &pending,
            BodySide::Response,
            SaveFormat::Decoded,
            PathBuf::new()
        )
        .is_none()
    );

    let response = request.respond(
        ResponseFixture::new(StatusCode::PARTIAL_CONTENT)
            .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .header(CONTENT_ENCODING, HeaderValue::from_static("gzip"))
            .header(CONTENT_RANGE, HeaderValue::from_static("bytes 2-3/4"))
            .body(b"ok".to_vec(), BodyLifecycle::Complete),
    )?;
    let request_save = SaveBody::new(
        &response,
        BodySide::Request,
        SaveFormat::Decoded,
        PathBuf::new(),
    )
    .ok_or("missing request save")?;
    assert_eq!(request_save.status, Some(206));
    assert_eq!(request_save.content_range(), None);
    let response_save = SaveBody::new(
        &response,
        BodySide::Response,
        SaveFormat::Decoded,
        PathBuf::new(),
    )
    .ok_or("missing response save")?;
    assert_eq!(
        response_save.media_type.as_ref().map(MediaType::essence),
        Some("application/json")
    );
    assert_eq!(response_save.encodings, ["gzip"]);
    assert_eq!(
        response_save.content_range(),
        ContentRange::parse("bytes 2-3/4")
    );
    Ok(())
}

#[test]
fn a_locked_empty_head_response_is_read_from_disk_without_decoding()
-> Result<(), Box<dyn std::error::Error>> {
    use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};

    let record = ExchangeBuilder::http(Method::HEAD, "http://example.test/")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .header(CONTENT_ENCODING, HeaderValue::from_static("gzip")),
    )?;
    let Outcome::Response(response) = record.outcome() else {
        return Err("missing response".into());
    };
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), 1024, 0)?;
    let side = BodySide::Response;
    let mut recorder = BodyRecorder::new(store.clone(), record.id().value(), side);
    recorder.end(BodyLifecycle::Complete);

    assert_eq!(
        store.read(&record, side, 1024),
        ReadBodyOutcome::Complete(Vec::new())
    );
    response.body().with_locked_prefix_for_test(|| {
        assert!(response.body().snapshot().is_none());
        assert_eq!(
            store.read(&record, side, 1024),
            ReadBodyOutcome::Complete(Vec::new())
        );
    });
    Ok(())
}

#[test]
fn poisoned_index_recovers_recorded_bodies_and_accepts_new_updates() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), 1024, 0)?;

    let mut first = BodyRecorder::new(store.clone(), 1, BodySide::Response);
    first.observe(b"hello");
    first.end(BodyLifecycle::Complete);
    store.wait_for_writer()?;

    crate::poison(&store.shared.index);

    let body = store.body(RecordId::new(1), BodySide::Response);
    assert_eq!(body.map(|body| body.stored_bytes()), Some(5));
    assert!(body.is_some_and(|body| body.is_complete()));
    assert_eq!(
        store.read_complete_decoded(RecordId::new(1), BodySide::Response, &[], 1024),
        ReadBodyOutcome::Complete(b"hello".to_vec())
    );

    let mut second = BodyRecorder::new(store.clone(), 2, BodySide::Response);
    second.observe(b"world");
    second.end(BodyLifecycle::Complete);
    let second_body = stored(&store, 2);
    assert_eq!(second_body.map(|body| body.stored_bytes()), Some(5));
    assert!(second_body.is_some_and(|body| body.is_complete()));

    store.shared.mark_gap(
        BodyKey {
            record: 3,
            side: BodySide::Response,
        },
        StoreGap::WriteFailed,
    );
    assert_eq!(
        store
            .body(RecordId::new(3), BodySide::Response)
            .and_then(|body| body.gap()),
        Some(StoreGap::WriteFailed)
    );
    Ok(())
}

#[test]
fn poisoned_error_slot_still_records_and_reports_write_errors() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), 1024, 0)?;
    crate::poison(&store.shared.error);

    assert_eq!(store.error(), None);
    store
        .shared
        .record_write_error(&io::Error::other("disk full"));
    assert!(
        store
            .error()
            .is_some_and(|message| message.contains("disk full"))
    );
    Ok(())
}

#[test]
fn read_for_view_decodes_complete_gzip_and_supports_as_received() -> io::Result<()> {
    use std::io::Write as _;

    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), 64 * 1024, 0)?;

    let plain = br#"{"ok":true,"items":[1,2,3]}"#;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(plain)?;
    let gz = encoder.finish()?;

    let mut rec = BodyRecorder::new(store.clone(), 20, BodySide::Response);
    rec.observe(&gz);
    rec.end(BodyLifecycle::Complete);

    assert_eq!(
        store.read_for_view(
            RecordId::new(20),
            BodySide::Response,
            &["gzip".to_owned()],
            1024,
        ),
        ViewRead::Bytes {
            bytes: plain.to_vec(),
            coverage: ViewCoverage::Whole,
        }
    );
    assert_eq!(
        store.read_for_view_as_received(RecordId::new(20), BodySide::Response, 1024),
        ViewRead::Bytes {
            bytes: gz,
            coverage: ViewCoverage::Whole,
        }
    );
    assert_eq!(
        store.read_for_view(
            RecordId::new(20),
            BodySide::Response,
            &["lz4".to_owned()],
            1024,
        ),
        ViewRead::DecodeFailed
    );
    assert_eq!(
        store.read_for_view(RecordId::new(999), BodySide::Response, &[], 1024),
        ViewRead::NotFound
    );

    // A complete body with corrupt gzip bytes fails decoding.
    let mut corrupt = BodyRecorder::new(store.clone(), 21, BodySide::Response);
    corrupt.observe(b"not-valid-gzip");
    corrupt.end(BodyLifecycle::Complete);
    assert_eq!(
        store.read_for_view(
            RecordId::new(21),
            BodySide::Response,
            &["gzip".to_owned()],
            1024,
        ),
        ViewRead::DecodeFailed
    );
    Ok(())
}

#[test]
fn read_for_view_returns_prefix_and_coverage_for_incomplete_bodies() -> io::Result<()> {
    // Session limit gap keeps the stored prefix.
    let root = tempfile::tempdir()?;
    let limited = BodyStore::with_limits(root.path(), 100, 0)?;
    let first_chunk = vec![b'x'; 60];
    let second_chunk = vec![b'y'; 60];
    let mut gap_rec = BodyRecorder::new(limited.clone(), 1, BodySide::Response);
    gap_rec.observe(&first_chunk);
    gap_rec.observe(&second_chunk);
    gap_rec.end(BodyLifecycle::Complete);
    assert_eq!(
        limited.read_for_view(RecordId::new(1), BodySide::Response, &[], 1024),
        ViewRead::Bytes {
            bytes: first_chunk,
            coverage: ViewCoverage::Gap(StoreGap::SessionLimit),
        }
    );

    let root2 = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root2.path(), 64 * 1024, 0)?;

    // Streaming (end not called yet).
    let mut streaming = BodyRecorder::new(store.clone(), 2, BodySide::Response);
    streaming.observe(b"in-flight");
    assert_eq!(
        store.read_for_view(RecordId::new(2), BodySide::Response, &[], 1024),
        ViewRead::Bytes {
            bytes: b"in-flight".to_vec(),
            coverage: ViewCoverage::Receiving,
        }
    );

    // Interrupted and Cancelled both report Ended.
    let mut interrupted = BodyRecorder::new(store.clone(), 3, BodySide::Response);
    interrupted.observe(b"cut-short");
    interrupted.end(BodyLifecycle::Interrupted);
    assert_eq!(
        store.read_for_view(RecordId::new(3), BodySide::Response, &[], 1024),
        ViewRead::Bytes {
            bytes: b"cut-short".to_vec(),
            coverage: ViewCoverage::Ended,
        }
    );

    let mut cancelled = BodyRecorder::new(store.clone(), 4, BodySide::Response);
    cancelled.observe(b"aborted");
    cancelled.end(BodyLifecycle::Cancelled);
    assert_eq!(
        store.read_for_view(RecordId::new(4), BodySide::Response, &[], 1024),
        ViewRead::Bytes {
            bytes: b"aborted".to_vec(),
            coverage: ViewCoverage::Ended,
        }
    );

    // Zero stored bytes with a gap preserves the gap coverage.
    store.shared.mark_gap(
        BodyKey {
            record: 5,
            side: BodySide::Response,
        },
        StoreGap::QueueFull,
    );
    assert_eq!(
        store.read_for_view(RecordId::new(5), BodySide::Response, &[], 1024),
        ViewRead::Bytes {
            bytes: Vec::new(),
            coverage: ViewCoverage::Gap(StoreGap::QueueFull),
        }
    );
    Ok(())
}

#[test]
fn read_for_view_truncates_at_limit_and_reports_too_large() -> io::Result<()> {
    use std::io::Write as _;

    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), 64 * 1024, 0)?;

    let plain = b"0123456789abcdef";
    let mut raw_rec = BodyRecorder::new(store.clone(), 30, BodySide::Response);
    raw_rec.observe(plain);
    raw_rec.end(BodyLifecycle::Complete);

    // Exact match is Whole.
    assert_eq!(
        store.read_for_view(RecordId::new(30), BodySide::Response, &[], plain.len()),
        ViewRead::Bytes {
            bytes: plain.to_vec(),
            coverage: ViewCoverage::Whole,
        }
    );
    // One byte below returns prefix + TooLarge.
    assert_eq!(
        store.read_for_view(RecordId::new(30), BodySide::Response, &[], 10),
        ViewRead::Bytes {
            bytes: b"0123456789".to_vec(),
            coverage: ViewCoverage::TooLarge,
        }
    );
    assert_eq!(
        store.read_for_view_as_received(RecordId::new(30), BodySide::Response, 6),
        ViewRead::Bytes {
            bytes: b"012345".to_vec(),
            coverage: ViewCoverage::TooLarge,
        }
    );

    // Gzip output exceeding max_decoded_bytes is truncated and marked TooLarge.
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(plain)?;
    let gz = encoder.finish()?;
    let mut gz_rec = BodyRecorder::new(store.clone(), 31, BodySide::Response);
    gz_rec.observe(&gz);
    gz_rec.end(BodyLifecycle::Complete);
    assert_eq!(
        store.read_for_view(
            RecordId::new(31),
            BodySide::Response,
            &["gzip".to_owned()],
            8
        ),
        ViewRead::Bytes {
            bytes: b"01234567".to_vec(),
            coverage: ViewCoverage::TooLarge,
        }
    );
    Ok(())
}

#[test]
fn read_for_view_keeps_decodable_prefix_of_truncated_gzip() -> io::Result<()> {
    use std::io::Write as _;

    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), 64 * 1024, 0)?;

    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(b"first-flushed-block-")?;
    encoder.flush()?;
    let flushed_len = encoder.get_ref().len();
    encoder.write_all(b"second-block-never-completed")?;
    let full_gz = encoder.finish()?;
    // Cut right after the flushed block so the stream is missing its trailer
    // and second block, while the first block is already decodable.
    let truncated_gz = full_gz
        .get(..flushed_len)
        .ok_or_else(|| io::Error::other("truncated gzip prefix missing"))?;

    let mut incomplete = BodyRecorder::new(store.clone(), 40, BodySide::Response);
    incomplete.observe(truncated_gz);
    incomplete.end(BodyLifecycle::Interrupted);
    assert_eq!(
        store.read_for_view(
            RecordId::new(40),
            BodySide::Response,
            &["gzip".to_owned()],
            1024,
        ),
        ViewRead::Bytes {
            bytes: b"first-flushed-block-".to_vec(),
            coverage: ViewCoverage::Ended,
        }
    );

    // The exact same truncated stream marked Complete must fail decoding.
    let mut complete = BodyRecorder::new(store.clone(), 41, BodySide::Response);
    complete.observe(truncated_gz);
    complete.end(BodyLifecycle::Complete);
    assert_eq!(
        store.read_for_view(
            RecordId::new(41),
            BodySide::Response,
            &["gzip".to_owned()],
            1024,
        ),
        ViewRead::DecodeFailed
    );
    Ok(())
}

#[test]
fn preview_view_reports_truncation_after_interruption_or_cancellation()
-> Result<(), Box<dyn std::error::Error>> {
    use http::{Method, StatusCode};
    use http_inspector_exchange::capture::BODY_PREVIEW_BYTES;
    use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};

    for lifecycle in [BodyLifecycle::Interrupted, BodyLifecycle::Cancelled] {
        let exchange = ExchangeBuilder::http(Method::GET, "http://example.test/cut")?.respond(
            ResponseFixture::new(StatusCode::OK)
                .body(vec![b'x'; BODY_PREVIEW_BYTES + 1], lifecycle),
        )?;
        assert_eq!(
            PreviewBodies.read_for_view(
                &exchange,
                BodySide::Response,
                SaveFormat::AsReceived,
                BODY_PREVIEW_BYTES * 2,
            ),
            ViewRead::Bytes {
                bytes: vec![b'x'; BODY_PREVIEW_BYTES],
                coverage: ViewCoverage::PreviewOnly,
            }
        );
    }
    Ok(())
}

#[test]
fn read_exchange_for_view_uses_preview_or_store_for_decoded_and_raw()
-> Result<(), Box<dyn std::error::Error>> {
    use http::header::CONTENT_ENCODING;
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_exchange::capture::BODY_PREVIEW_BYTES;
    use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};
    use std::io::Write as _;

    // Build a gzipped body whose compressed size exceeds BODY_PREVIEW_BYTES
    // so the in-memory preview is truncated.
    let mut plain = Vec::with_capacity(BODY_PREVIEW_BYTES * 2);
    for i in 0..(BODY_PREVIEW_BYTES * 2) {
        plain.push(u8::try_from((i * 31 + 17) % 251)?);
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    encoder.write_all(&plain)?;
    let gz = encoder.finish()?;
    assert!(gz.len() > BODY_PREVIEW_BYTES);

    let exchange = ExchangeBuilder::http(Method::GET, "http://example.test/big")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_ENCODING, HeaderValue::from_static("gzip"))
            .body(gz.clone(), BodyLifecycle::Complete),
    )?;

    // Without a store, PreviewBodies returns the 8 KiB prefix with PreviewOnly.
    let preview_prefix = gz
        .get(..BODY_PREVIEW_BYTES)
        .ok_or("gzip body shorter than preview limit")?
        .to_vec();
    assert_eq!(
        PreviewBodies.read_for_view(
            &exchange,
            BodySide::Response,
            SaveFormat::AsReceived,
            1024 * 1024
        ),
        ViewRead::Bytes {
            bytes: preview_prefix,
            coverage: ViewCoverage::PreviewOnly,
        }
    );

    // With a store, read_exchange_for_view returns the full decoded or raw body.
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), (gz.len() * 2) as u64, 0)?;
    let mut recorder = BodyRecorder::new(store.clone(), exchange.id().value(), BodySide::Response);
    recorder.observe(&gz);
    recorder.end(BodyLifecycle::Complete);

    assert_eq!(
        store.read_exchange_for_view(
            &exchange,
            BodySide::Response,
            SaveFormat::Decoded,
            1024 * 1024
        ),
        ViewRead::Bytes {
            bytes: plain,
            coverage: ViewCoverage::Whole,
        }
    );
    assert_eq!(
        store.read_exchange_for_view(
            &exchange,
            BodySide::Response,
            SaveFormat::AsReceived,
            1024 * 1024,
        ),
        ViewRead::Bytes {
            bytes: gz,
            coverage: ViewCoverage::Whole,
        }
    );
    Ok(())
}
