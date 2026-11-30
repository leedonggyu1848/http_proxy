use std::fmt::Write as _;

use super::*;

fn exported(log: &FullLog, path: PathBuf) -> io::Result<String> {
    log.export(path.clone())?
        .recv()
        .map_err(io::Error::other)??;
    std::fs::read_to_string(path)
}

/// Exports like the UI does: a busy queue is retried, not treated as loss.
fn exported_when_idle(log: &FullLog, path: &Path) -> io::Result<String> {
    loop {
        match exported(log, path.to_path_buf()) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::yield_now(),
            result => return result,
        }
    }
}

#[test]
fn full_logs_redact_sensitive_headers_and_escape_bytes()
-> Result<(), http::header::InvalidHeaderValue> {
    let mut headers = HeaderMap::new();
    for name in [
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
    ] {
        headers.insert(
            http::HeaderName::from_static(name),
            http::HeaderValue::from_static("secret"),
        );
    }
    headers.insert("x-bytes", http::HeaderValue::from_bytes(b"\xff")?);
    let full = full_headers(&headers);
    for name in [
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
    ] {
        assert!(full.contains(&format!("{name}: [REDACTED]\n")));
    }
    assert!(!full.contains("secret"));
    assert!(full.contains("x-bytes: \\xff\n"));
    Ok(())
}

fn assert_output(write: impl FnOnce(&FullLog), expected: &str) -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let log = FullLog::new()?;
    write(&log);
    assert_eq!(exported(&log, directory.path().join("log.txt"))?, expected);
    Ok(())
}

fn headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert("cookie", http::HeaderValue::from_static("secret"));
    headers.insert("x-test", http::HeaderValue::from_static("value"));
    headers
}

#[test]
fn request_head_format() -> io::Result<()> {
    assert_output(
        |log| log.request_head(1, &Method::GET, "http://example.test/", &headers(), None),
        "[1] Request GET http://example.test/\ncookie: [REDACTED]\nx-test: value\n",
    )
}

#[test]
fn response_head_format() -> io::Result<()> {
    assert_output(
        |log| log.response_head(2, &headers()),
        "[2] Response headers\ncookie: [REDACTED]\nx-test: value\n",
    )
}

#[test]
fn replay_format() -> io::Result<()> {
    assert_output(
        |log| log.replay_of(2, RecordId::new(1)),
        "[2] Replay of #1\n",
    )
}

#[test]
fn failure_format() -> io::Result<()> {
    assert_output(
        |log| log.failure(3, FailureStage::Request, "bad\ninput"),
        "[3] Failure Request: bad\\ninput\n",
    )
}

#[test]
fn settled_format() -> io::Result<()> {
    assert_output(
        |log| log.settled(4, &Outcome::Cancelled, Duration::from_micros(1250)),
        "[4] Cancelled by the client · Settled after 1.2 ms\n",
    )
}

#[test]
fn response_settled_format() -> io::Result<()> {
    let response = http_inspector_exchange::CapturedResponse::new(
        http::StatusCode::OK,
        http::Version::HTTP_11,
        "OK".to_owned(),
        http_inspector_exchange::HeaderPreview::default(),
        http_inspector_exchange::BodyPreviewWriter::new(0).preview(),
    );
    assert_output(
        |log| log.settled(4, &Outcome::Response(response), Duration::from_millis(2)),
        "[4] Response 200 · Response headers in 2.0 ms\n",
    )
}

#[test]
fn tunnel_ended_format() -> io::Result<()> {
    let tunnel = http_inspector_exchange::TunnelWriter::new();
    tunnel.add_client_to_upstream(12);
    tunnel.add_upstream_to_client(34);
    tunnel.close();
    let snapshot = tunnel.preview().snapshot();
    assert_output(
        |log| log.tunnel_ended(5, &snapshot),
        &format!(
            "[5] Tunnel ended Closed · 12 bytes client→upstream · 34 bytes upstream→client · {:.1} ms\n",
            snapshot.duration().as_secs_f64() * 1000.0
        ),
    )
}

#[test]
fn trailers_format() -> io::Result<()> {
    for (side, label) in [
        (BodySide::Request, "Request"),
        (BodySide::Response, "Response"),
    ] {
        assert_output(
            |log| log.trailers(6, side, &headers()),
            &format!("[6] {label} trailers\ncookie: [REDACTED]\nx-test: value\n"),
        )?;
    }
    Ok(())
}

#[test]
fn body_lifecycle_format() -> io::Result<()> {
    for (state, label) in [
        (BodyLifecycle::Streaming, "streaming"),
        (BodyLifecycle::Complete, "complete"),
        (BodyLifecycle::Interrupted, "interrupted"),
        (BodyLifecycle::Cancelled, "cancelled"),
    ] {
        assert_output(
            |log| log.body_end(7, BodySide::Response, state),
            &format!("[7] Response body: {label}\n"),
        )?;
    }
    Ok(())
}

#[test]
fn omission_uses_the_configured_limit() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    for (limit, expected) in [
        (0, "0 B"),
        (3, "3 B"),
        (1_024, "1 KiB"),
        (1_048_575, "1048575 B"),
        (1_048_576, "1 MiB"),
        (1_048_577, "1048577 B"),
        (SESSION_BODY_LIMIT_BYTES, "512 MiB"),
    ] {
        let log = FullLog::with_body_limit(limit)?;
        assert_eq!(log.body_limit(), limit);
        log.body_omitted(1, BodySide::Request);
        let text = exported(&log, directory.path().join(format!("{limit}.txt")))?;
        assert_eq!(
            text,
            format!(
                "[1] Request body: later bytes omitted because the session body limit of {expected} was reached\n"
            )
        );
    }
    Ok(())
}

#[test]
fn retains_complete_large_bodies() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let log = FullLog::new()?;
    let body: Vec<u8> = (0..=255).cycle().take(20_000).collect();
    assert!(log.body(7, BodySide::Request, &body));
    log.body_end(7, BodySide::Request, BodyLifecycle::Complete);
    let text = exported(&log, directory.path().join("session.txt"))?;
    let mut expected = String::new();
    for chunk in body.chunks(BODY_CHUNK_BYTES) {
        writeln!(expected, "[7] Request body bytes: {}", chunk.escape_ascii())
            .map_err(io::Error::other)?;
    }
    assert_eq!(text, format!("{expected}[7] Request body: complete\n"));
    assert!(log.error().is_none());
    Ok(())
}

#[test]
fn body_limit_writes_a_prefix_and_reports_the_omission() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let log = FullLog::with_body_limit(5)?;
    assert!(log.body(1, BodySide::Request, b"abc"));
    assert!(!log.body_limit_reached());
    assert!(!log.body(1, BodySide::Request, b"defg"));
    assert!(log.body_limit_reached());
    assert!(!log.body(2, BodySide::Response, b"h"));
    assert!(log.body(2, BodySide::Response, b""));
    let text = exported(&log, directory.path().join("limited.txt"))?;
    assert_eq!(
        text,
        "[1] Request body bytes: abc\n[1] Request body bytes: de\n"
    );
    assert!(log.error().is_none());
    Ok(())
}

#[test]
fn exports_have_independent_boundaries_and_do_not_overwrite() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let log = FullLog::new()?;
    log.text("first".to_owned());
    let first_path = directory.path().join("first.txt");
    let first = log.export(first_path.clone())?;
    log.text("second".to_owned());
    let second_path = directory.path().join("second.txt");
    let second = log.export(second_path.clone())?;
    first.recv().map_err(io::Error::other)??;
    second.recv().map_err(io::Error::other)??;
    assert_eq!(std::fs::read_to_string(&first_path)?, "first\n");
    assert_eq!(std::fs::read_to_string(&second_path)?, "first\nsecond\n");
    assert!(
        log.export(first_path.clone())?
            .recv()
            .map_err(io::Error::other)?
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(first_path)?, "first\n");
    assert!(log.error().is_none());
    Ok(())
}

#[test]
fn short_snapshot_is_not_published() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("journal.txt");
    std::fs::write(&source, b"short")?;
    let destination = directory.path().join("export.txt");
    let snapshot = Snapshot {
        file: File::open(&source)?,
        position: 0,
    };
    let result = copy_snapshot(snapshot, 6, &destination);
    assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::UnexpectedEof));
    assert!(!destination.exists());
    Ok(())
}

#[test]
fn full_queue_waits_for_the_writer_instead_of_dropping() -> io::Result<()> {
    const EVENTS: usize = 64;
    let (sender, receiver) = mpsc::sync_channel(1);
    let log = FullLog::from_parts(sender, Arc::new(Mutex::new(None)), SESSION_BODY_LIMIT_BYTES);
    let producer = {
        let log = log.clone();
        thread::spawn(move || {
            for index in 0..EVENTS {
                log.text(format!("event {index}"));
            }
        })
    };
    // The queue holds one event, so the producer can only finish if every
    // send waits for this consumer instead of failing.
    for index in 0..EVENTS {
        let event = receiver
            .recv_timeout(Duration::from_secs(10))
            .map_err(io::Error::other)?;
        assert!(
            matches!(event, Event::Append(bytes) if bytes == format!("event {index}\n").into_bytes())
        );
    }
    producer
        .join()
        .map_err(|_| io::Error::other("producer panicked"))?;
    assert!(log.error().is_none());
    Ok(())
}

#[test]
fn full_queue_keeps_other_runtime_tasks_running() -> io::Result<()> {
    const WRITERS: usize = 16;
    const TICKS: u32 = 20;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let (sender, receiver) = mpsc::sync_channel(1);
    let log = FullLog::from_parts(sender, Arc::new(Mutex::new(None)), SESSION_BODY_LIMIT_BYTES);
    // With no consumer, every writer task waits either for queue space or
    // for the sender lock held by a waiting writer.
    let (written, writers_done) = mpsc::channel();
    for index in 0..WRITERS {
        let log = log.clone();
        let written = written.clone();
        runtime.spawn(async move {
            log.text(format!("event {index}"));
            let _test_ended = written.send(());
        });
    }
    let (ticked, timer_done) = mpsc::channel();
    runtime.spawn(async move {
        for _ in 0..TICKS {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _test_ended = ticked.send(());
    });
    let timer = timer_done.recv_timeout(Duration::from_secs(10));
    // The queue holds one event, so at most one writer has finished.
    let finished_early = writers_done.try_iter().count();
    assert!(
        finished_early <= 1,
        "writers must still be waiting while the queue is full"
    );
    assert!(
        timer.is_ok(),
        "a full journal queue stopped timers on other runtime tasks"
    );
    for _ in 0..WRITERS {
        receiver
            .recv_timeout(Duration::from_secs(10))
            .map_err(io::Error::other)?;
    }
    for _ in finished_early..WRITERS {
        writers_done
            .recv_timeout(Duration::from_secs(10))
            .map_err(io::Error::other)?;
    }
    assert!(log.error().is_none());
    runtime.shutdown_timeout(Duration::from_secs(1));
    Ok(())
}

#[test]
fn multi_chunk_entries_stay_contiguous_under_contention() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let journal = tempfile::tempfile()?;
    let writer = BufWriter::new(journal.try_clone()?);
    let (sender, receiver) = mpsc::sync_channel(1);
    let failure = Arc::new(Mutex::new(None));
    let log = FullLog::from_parts(sender, Arc::clone(&failure), SESSION_BODY_LIMIT_BYTES);
    let writer_thread = thread::spawn(move || run(&journal, writer, &receiver, &failure));
    let producers: Vec<_> = (b'a'..=b'd')
        .map(|letter| {
            let log = log.clone();
            thread::spawn(move || {
                let entry = char::from(letter).to_string().repeat(EVENT_BYTES * 3);
                for _ in 0..4 {
                    log.text(entry.clone());
                }
            })
        })
        .collect();
    for producer in producers {
        producer
            .join()
            .map_err(|_| io::Error::other("producer panicked"))?;
    }
    let text = exported_when_idle(&log, &directory.path().join("contiguous.txt"))?;
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 16);
    for line in lines {
        assert_eq!(line.len(), EVENT_BYTES * 3);
        let first = line.as_bytes().first().copied();
        assert!(line.bytes().all(|byte| Some(byte) == first));
    }
    drop(log);
    writer_thread
        .join()
        .map_err(|_| io::Error::other("writer panicked"))?;
    Ok(())
}

#[test]
fn export_queue_overflow_is_retryable_without_invalidating_log() {
    let (sender, receiver) = mpsc::sync_channel(1);
    let log = FullLog::from_parts(sender, Arc::new(Mutex::new(None)), SESSION_BODY_LIMIT_BYTES);
    log.text("first".to_owned());
    let error = log.export(PathBuf::from("unused.txt"));
    assert!(matches!(error, Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    assert!(log.error().is_none());
    assert!(receiver.try_recv().is_ok());
    assert!(log.export(PathBuf::from("unused.txt")).is_ok());
}

#[test]
fn disconnected_writer_is_reported_and_blocks_export() {
    let (sender, receiver) = mpsc::sync_channel(1);
    drop(receiver);
    let log = FullLog::from_parts(sender, Arc::new(Mutex::new(None)), SESSION_BODY_LIMIT_BYTES);
    log.text("lost".to_owned());
    assert!(
        log.error()
            .is_some_and(|error| error.contains("writer disconnected"))
    );
    assert!(log.export(PathBuf::from("unused.txt")).is_err());
}

#[test]
fn journal_write_failure_is_reported_to_export() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("journal.txt");
    std::fs::write(&path, b"")?;
    let journal = File::open(&path)?;
    let writer = BufWriter::new(File::open(&path)?);
    let (sender, receiver) = mpsc::sync_channel(4);
    let failure = Arc::new(Mutex::new(None));
    let log = FullLog::from_parts(sender, Arc::clone(&failure), SESSION_BODY_LIMIT_BYTES);
    log.text("cannot write to read-only journal".to_owned());
    let destination = directory.path().join("snapshot.txt");
    let saved = log.export(destination.clone())?;
    drop(log);
    run(&journal, writer, &receiver, &failure);
    assert!(saved.recv().map_err(io::Error::other)?.is_err());
    assert!(!destination.exists());
    let error = failure
        .lock()
        .map_err(|_| io::Error::other("poisoned error state"))?;
    assert!(
        error
            .as_ref()
            .is_some_and(|message| message.contains("incomplete"))
    );
    drop(error);
    Ok(())
}

#[test]
fn poisoned_failure_slot_still_records_and_reports_errors() {
    let (sender, _receiver) = mpsc::sync_channel(1);
    let failure = Arc::new(Mutex::new(None));
    crate::recording::poison(&failure);
    let log = FullLog::from_parts(sender, Arc::clone(&failure), SESSION_BODY_LIMIT_BYTES);

    assert_eq!(log.error(), None);
    log.record_failure("disk full");
    assert_eq!(log.error().as_deref(), Some("disk full"));

    let write_failure = Arc::new(Mutex::new(None));
    crate::recording::poison(&write_failure);
    let mut local = None;
    record_write_failure(&write_failure, &mut local, &io::Error::other("io error"));
    assert!(
        lock_recovering(&write_failure)
            .as_deref()
            .is_some_and(|message| message.contains("io error"))
    );
}

#[test]
fn poisoned_sender_marks_journal_failed_and_blocks_export() {
    let (sender, _receiver) = mpsc::sync_channel(1);
    let log = FullLog::from_parts(sender, Arc::new(Mutex::new(None)), SESSION_BODY_LIMIT_BYTES);
    crate::recording::poison(&log.sender);

    assert!(log.export(PathBuf::from("unused.txt")).is_err());
    assert_eq!(log.error().as_deref(), Some(QUEUE_UNAVAILABLE));

    let (sender, _receiver) = mpsc::sync_channel(1);
    let log = FullLog::from_parts(sender, Arc::new(Mutex::new(None)), SESSION_BODY_LIMIT_BYTES);
    crate::recording::poison(&log.sender);
    log.text("lost".to_owned());
    assert_eq!(log.error().as_deref(), Some(QUEUE_UNAVAILABLE));
}
