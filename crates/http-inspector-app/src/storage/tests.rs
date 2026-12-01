use super::*;
use http::StatusCode;
use http::header::{CONTENT_ENCODING, HeaderValue};
use http_inspector_exchange::capture::BODY_PREVIEW_BYTES;
use http_inspector_exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};
use http_inspector_store::body_store::BodyRecorder;

/// Standard gzip stream for `b"hello from gzip body"`.
const GZIP_HELLO: &[u8] = &[
    31, 139, 8, 0, 0, 0, 0, 0, 2, 3, 203, 72, 205, 201, 201, 87, 72, 43, 202, 207, 85, 72, 175,
    202, 44, 80, 72, 202, 79, 169, 4, 0, 44, 72, 114, 193, 20, 0, 0, 0,
];

fn response() -> Result<Exchange, Box<dyn std::error::Error>> {
    Ok(
        ExchangeBuilder::http(http::Method::GET, "http://fixture.test/body")?.respond(
            ResponseFixture::new(StatusCode::OK).body("complete", BodyLifecycle::Complete),
        )?,
    )
}

fn response_with(
    body: Vec<u8>,
    lifecycle: BodyLifecycle,
    encoding: Option<&str>,
) -> Result<Exchange, Box<dyn std::error::Error>> {
    let mut fixture = ResponseFixture::new(StatusCode::OK).body(body, lifecycle);
    if let Some(value) = encoding {
        fixture = fixture.header(CONTENT_ENCODING, HeaderValue::from_str(value)?);
    }
    Ok(ExchangeBuilder::http(http::Method::GET, "http://fixture.test/body")?.respond(fixture)?)
}

fn record_in_store(
    storage: &Storage,
    record: &Exchange,
    side: BodySide,
    bytes: &[u8],
    end: Option<BodyLifecycle>,
) -> Result<(), Box<dyn std::error::Error>> {
    let store = storage.store().ok_or("storage unavailable")?.clone();
    let mut recorder = BodyRecorder::new(store, record.id().value(), side);
    recorder.observe(bytes);
    if let Some(lifecycle) = end {
        recorder.end(lifecycle);
    }
    Ok(())
}

#[test]
fn unavailable_storage_reads_complete_preview() -> Result<(), Box<dyn std::error::Error>> {
    let record = response()?;
    assert_eq!(
        Storage::unavailable().read(&record, BodySide::Response, 128),
        ReadBodyOutcome::Complete(b"complete".to_vec()),
    );
    Ok(())
}

#[test]
fn limits_and_store_status_follow_the_session() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let storage = Storage::at(root.path(), 1, 0);
    assert!(storage.is_available());
    assert_eq!(storage.status().map(|status| status.limit_bytes), Some(MIB));
    storage.set_limit_mib(2);
    assert_eq!(
        storage.status().map(|status| status.limit_bytes),
        Some(2 * MIB)
    );
    assert_eq!(storage.body(RecordId::new(999), BodySide::Response), None);
    Ok(())
}

#[test]
fn unavailable_storage_rejects_save_and_merge() -> Result<(), Box<dyn std::error::Error>> {
    let record = response()?;
    let request = SaveBody::new(
        &record,
        BodySide::Response,
        SaveFormat::Decoded,
        PathBuf::new(),
    )
    .ok_or("response has no body")?;
    assert!(Storage::unavailable().save_body(request).is_err());
    assert!(
        Storage::unavailable()
            .plan_ranges(&record, std::iter::once(&record))
            .is_err()
    );
    Ok(())
}

#[test]
fn bulk_run_reports_completion_without_exposing_the_worker()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let storage = Storage::at(root.path(), 1, 0);
    let folder = root.path().join("bulk");
    let run = storage.save_all(
        &[],
        BulkSides::Responses,
        BulkBodyFormat::Decoded,
        BulkLayout::Flat,
        folder.clone(),
    )?;
    assert_eq!(run.progress().total, 0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let summary = loop {
        if let Some(result) = run.try_finish() {
            break result?;
        }
        if std::time::Instant::now() >= deadline {
            return Err("bulk save did not finish".into());
        }
        std::thread::yield_now();
    };
    assert_eq!(summary.directory(), folder);
    assert_eq!(summary.saved(), 0);
    assert!(folder.join("manifest.json").is_file());
    Ok(())
}

#[test]
fn view_types_and_storage_work_from_background_thread() -> Result<(), Box<dyn std::error::Error>> {
    const fn assert_send_sync_clone<T: Send + Sync + Clone>() {}
    assert_send_sync_clone::<Storage>();
    assert_send_sync_clone::<ViewRead>();
    assert_send_sync_clone::<ViewCoverage>();

    let root = tempfile::tempdir()?;
    let storage = Storage::at(root.path(), 1, 0);
    let body = vec![b'x'; BODY_PREVIEW_BYTES + 256];
    let record = response_with(body.clone(), BodyLifecycle::Complete, None)?;
    record_in_store(
        &storage,
        &record,
        BodySide::Response,
        &body,
        Some(BodyLifecycle::Complete),
    )?;

    let worker_storage = storage.clone();
    let worker_record = record.clone();
    let handle = std::thread::spawn(move || {
        (
            worker_storage.read_for_view(&worker_record, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
            worker_storage.read_for_view_as_received(
                &worker_record,
                BodySide::Response,
                VIEW_BODY_LIMIT_BYTES,
            ),
        )
    });
    let (decoded, raw) = handle
        .join()
        .map_err(|_| "background view read thread panicked")?;

    let expected = ViewRead::Bytes {
        bytes: body,
        coverage: ViewCoverage::Whole,
    };
    assert_eq!(decoded, expected);
    assert_eq!(raw, expected);
    assert!(storage.is_available());
    assert_eq!(
        storage.read_for_view(&record, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        expected
    );
    Ok(())
}

#[test]
fn read_for_view_decodes_gzip_while_as_received_keeps_wire_bytes()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let storage = Storage::at(root.path(), 1, 0);
    let record = response_with(GZIP_HELLO.to_vec(), BodyLifecycle::Complete, Some("gzip"))?;

    assert_eq!(
        storage.read_for_view(&record, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        ViewRead::Bytes {
            bytes: b"hello from gzip body".to_vec(),
            coverage: ViewCoverage::Whole,
        }
    );
    assert_eq!(
        storage.read_for_view_as_received(&record, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        ViewRead::Bytes {
            bytes: GZIP_HELLO.to_vec(),
            coverage: ViewCoverage::Whole,
        }
    );
    Ok(())
}

#[test]
fn read_for_view_reports_receiving_ended_gap_and_too_large()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let storage = Storage::at(root.path(), 1, 0);

    let streaming = response_with(b"partial".to_vec(), BodyLifecycle::Streaming, None)?;
    record_in_store(&storage, &streaming, BodySide::Response, b"partial", None)?;
    assert_eq!(
        storage.read_for_view(&streaming, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        ViewRead::Bytes {
            bytes: b"partial".to_vec(),
            coverage: ViewCoverage::Receiving,
        }
    );

    let ended = response_with(b"stopped".to_vec(), BodyLifecycle::Interrupted, None)?;
    record_in_store(
        &storage,
        &ended,
        BodySide::Response,
        b"stopped",
        Some(BodyLifecycle::Interrupted),
    )?;
    assert_eq!(
        storage.read_for_view(&ended, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        ViewRead::Bytes {
            bytes: b"stopped".to_vec(),
            coverage: ViewCoverage::Ended,
        }
    );

    let big = vec![b'z'; BODY_PREVIEW_BYTES + 128];
    let oversized = response_with(big.clone(), BodyLifecycle::Complete, None)?;
    record_in_store(
        &storage,
        &oversized,
        BodySide::Response,
        &big,
        Some(BodyLifecycle::Complete),
    )?;
    assert_eq!(
        storage.read_for_view(&oversized, BodySide::Response, 64),
        ViewRead::Bytes {
            bytes: vec![b'z'; 64],
            coverage: ViewCoverage::TooLarge,
        }
    );

    let gap_root = tempfile::tempdir()?;
    let zero_limit = Storage::at(gap_root.path(), 0, 0);
    let capped = response_with(big.clone(), BodyLifecycle::Complete, None)?;
    record_in_store(
        &zero_limit,
        &capped,
        BodySide::Response,
        &big,
        Some(BodyLifecycle::Complete),
    )?;
    assert_eq!(
        zero_limit.read_for_view(&capped, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        ViewRead::Bytes {
            bytes: Vec::new(),
            coverage: ViewCoverage::Gap(StoreGap::SessionLimit),
        }
    );
    Ok(())
}

#[test]
fn unavailable_storage_falls_back_to_preview_for_view_reads()
-> Result<(), Box<dyn std::error::Error>> {
    let storage = Storage::unavailable();

    let small = response()?;
    assert_eq!(
        storage.read_for_view(&small, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        ViewRead::Bytes {
            bytes: b"complete".to_vec(),
            coverage: ViewCoverage::Whole,
        }
    );

    let big = vec![b'a'; BODY_PREVIEW_BYTES + 512];
    let truncated = response_with(big, BodyLifecycle::Complete, None)?;
    assert_eq!(
        storage.read_for_view(&truncated, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        ViewRead::Bytes {
            bytes: vec![b'a'; BODY_PREVIEW_BYTES],
            coverage: ViewCoverage::PreviewOnly,
        }
    );
    assert_eq!(
        storage.read_for_view_as_received(&truncated, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        ViewRead::Bytes {
            bytes: vec![b'a'; BODY_PREVIEW_BYTES],
            coverage: ViewCoverage::PreviewOnly,
        }
    );

    let streaming = response_with(b"chunk".to_vec(), BodyLifecycle::Streaming, None)?;
    assert_eq!(
        storage.read_for_view(&streaming, BodySide::Response, VIEW_BODY_LIMIT_BYTES),
        ViewRead::Bytes {
            bytes: b"chunk".to_vec(),
            coverage: ViewCoverage::Receiving,
        }
    );
    Ok(())
}
