use std::sync::Arc;

use http::{HeaderValue, Method, StatusCode, Version};
use http_inspector_exchange::{
    BodyLifecycle, BodyPreviewWriter, CaptureSource, CapturedRequest, CapturedResponse,
    ExchangeBuilder, ExchangeWriter, HeaderPreview, Outcome, ResponseFixture, SessionId,
};

use super::*;
use crate::{dash, hls};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn captured(path: &str, body: &[u8]) -> TestResult<Exchange> {
    Ok(
        ExchangeBuilder::inspected_https(Method::GET, format!("https://example.test/{path}"))?
            .header(
                http::header::USER_AGENT,
                HeaderValue::from_static("Chrome/111"),
            )
            .respond(
                ResponseFixture::new(StatusCode::OK).body(body.to_vec(), BodyLifecycle::Complete),
            )?,
    )
}

pub(super) fn target(directory: &tempfile::TempDir) -> Target {
    Target {
        directory: directory.path().to_owned(),
        storage: Storage::unavailable(),
        wake: Arc::new(|| ()),
        proxy_addr: None,
    }
}

fn auth(cookie: &str) -> ManualAuth {
    ManualAuth {
        displayed_origin: "https://example.test".to_owned(),
        cookie: cookie.to_owned(),
        authorization: String::new(),
    }
}

pub(super) fn hls_plan() -> TestResult<MediaDownloadPlan> {
    let manifest = captured(
        "clip.m3u8?signature=hidden",
        b"#EXTM3U\n#EXTINF:30,\na.ts\n#EXT-X-ENDLIST\n",
    )?;
    let media = captured("a.ts", &[0x47; 188 * 3])?;
    let session = hls::inspect_captured(
        &manifest,
        &[manifest.clone(), media],
        &Storage::unavailable(),
    )?;
    let mut plan = session
        .variants
        .first()
        .and_then(hls::HlsVariantEntry::media)
        .ok_or("missing plan")?
        .clone();
    plan.convert_to_mp4 = false;
    plan.suggested_file_name = "clip.ts".to_owned();
    Ok(plan)
}

fn dash_plan() -> TestResult<DashDownloadPlan> {
    let mpd = captured(
        "dash.mpd?sig=hidden",
        br#"<MPD type="static" mediaPresentationDuration="PT2S">
        <Period><AdaptationSet contentType="video" mimeType="video/mp4">
        <Representation id="v1" bandwidth="500000" width="320" height="180">
        <SegmentTemplate initialization="init.m4s" media="$Number$.m4s" duration="1"/>
        </Representation></AdaptationSet></Period></MPD>"#,
    )?;
    let storage = Storage::unavailable();
    let session = dash::inspect_captured(&mpd, &storage)?;
    Ok(dash::build_plan(
        &session,
        session.default_selection,
        &[mpd],
        &storage,
    )?)
}

#[test]
fn arrival_pending_body_eviction_and_replay_are_handled_once() -> TestResult {
    let mut session = Session::detached(1);
    let mut pending = Vec::new();
    let writer = ExchangeWriter::start(
        RecordId::next(),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::GET,
            "http://cdn.test/late.ts".into(),
            HeaderPreview::default(),
            vec![],
        ),
    );
    let arrived = session.push_record(writer.exchange().clone()).arrived;
    assert!(worker::settled(&mut pending, &session, arrived, false).is_empty());
    let body = BodyPreviewWriter::new(100);
    assert!(writer.settle(Outcome::Response(CapturedResponse::new(
        StatusCode::OK,
        Version::HTTP_11,
        "OK".into(),
        HeaderPreview::default(),
        body.preview(),
    ))));
    body.observe(b"prefix");
    let replay = ExchangeBuilder::http(Method::GET, "http://cdn.test/late.ts")?
        .replay_of(writer.exchange().id())
        .respond(
            ResponseFixture::new(StatusCode::OK).body(b"body".to_vec(), BodyLifecycle::Complete),
        )?;
    let arrived = session.push_record(replay).arrived;
    assert!(worker::settled(&mut pending, &session, arrived, false).is_empty());
    body.complete();
    let ready = worker::settled(&mut pending, &session, 0, false);
    assert_eq!(ready.len(), 1);
    assert_eq!(
        ready.first().map(Exchange::id),
        Some(writer.exchange().id())
    );
    assert!(worker::settled(&mut pending, &session, 0, false).is_empty());
    Ok(())
}

#[test]
fn disabled_and_reset_capture_do_not_dispatch_older_requests() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let mut session = Session::detached(8);
    let storage = Storage::unavailable();
    session.push_record(captured(
        "clip.m3u8",
        b"#EXTM3U\n#EXTINF:30,\na.ts\n#EXT-X-ENDLIST",
    )?);
    manager.capture(&session, 1, &storage, Arc::new(|| ()));
    assert!(manager.workers.is_empty());
    manager.configure(MediaSettings {
        directory: directory.path().to_owned(),
        mode: DownloadMode::Full,
        min_segments: 1,
        ..MediaSettings::default()
    });
    manager.capture(&session, 0, &storage, Arc::new(|| ()));
    assert!(manager.workers.is_empty());
    session.push_record(captured("a.ts", b"body")?);
    manager.capture(&session, 1, &storage, Arc::new(|| ()));
    manager.poll();
    manager.reset();
    manager.shutdown();
    assert!(manager.jobs().is_empty());
    Ok(())
}

#[test]
fn mixed_queue_respects_slots_pause_cancel_and_retry() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    let mut manager = MediaManager::new(MediaSettings {
        concurrency: 1,
        mode: DownloadMode::Full,
        directory: target.directory.clone(),
        ..MediaSettings::default()
    });
    manager.automatic(
        Ready {
            plan: Plan::Hls(Box::new(hls_plan()?)),
            origins: Vec::new(),
            partial: false,
            quality: Some(720),
        },
        &target,
        None,
    );
    manager.poll();
    let first = manager.jobs().first().ok_or("missing first")?.id;
    assert!(!manager.has_slot());
    let second = manager.start_dash(
        dash_plan()?,
        target.directory.clone(),
        None,
        &target.storage,
        target.wake.clone(),
        auth(""),
    )?;
    let third = manager.start_dash(
        dash_plan()?,
        target.directory,
        None,
        &target.storage,
        target.wake,
        auth("a=b"),
    )?;
    assert_eq!(manager.job(second).map(Job::status), Some(Status::Queued));
    assert_eq!(manager.job(third).map(Job::status), Some(Status::Auth));
    manager.pause(second, true);
    assert_eq!(manager.job(second).map(Job::status), Some(Status::Paused));
    manager.pause(first, true);
    assert_eq!(manager.job(first).map(Job::status), Some(Status::Paused));
    assert!(!manager.has_slot());
    manager.pause(first, false);
    assert_eq!(manager.job(first).map(Job::status), Some(Status::Running));
    manager.pause(second, false);
    assert_eq!(manager.job(second).map(Job::status), Some(Status::Queued));
    manager.pause(second, true);
    manager.cancel(first);
    assert!(!manager.has_slot());
    manager.cancel(second);
    assert!(matches!(
        manager.job(second).and_then(Job::dash_outcome),
        Some(DashDownloadOutcome::Cancelled)
    ));
    manager.retry(second);
    let queued = manager.job(second).ok_or("missing retry")?;
    assert!(queued.dash_outcome().is_none());
    assert!(queued.finished_order().is_none());
    assert!(!queued.running());
    assert_eq!(manager.job(second).map(Job::status), Some(Status::Queued));
    manager.cancel(second);
    let mut invalid = auth("again");
    invalid.displayed_origin = "https://wrong.test".to_owned();
    assert_eq!(
        manager.authenticate(third, invalid),
        Err(ManualCredentialsError::OriginMismatch)
    );
    manager.shutdown();
    assert_eq!(manager.active_count(), 0);
    Ok(())
}

#[test]
fn partial_recording_flushes_on_exit_and_rejects_uncached_sources() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    let mut manager = MediaManager::default();
    for cached in [true, false] {
        let id = RecordId::next();
        let job = Job::from_recording(
            manager.next_job_id(),
            target.directory.clone(),
            observe::Recording {
                id,
                name: "clip.ts".into(),
                live: true,
                segments: 1,
                bytes: 564,
                hls: true,
                quality: None,
            },
        );
        let job_id = manager.add(job);
        let plan = if cached {
            Plan::Hls(Box::new(hls_plan()?))
        } else {
            Plan::Dash(Box::new(dash_plan()?))
        };
        manager.finalize(
            id,
            Ready {
                plan,
                origins: vec![],
                partial: true,
                quality: None,
            },
            &target,
        );
        if !cached {
            assert_eq!(
                manager.job(job_id).map(Job::status),
                Some(Status::Incomplete)
            );
        }
    }
    manager.shutdown();
    let first = manager.jobs().first().ok_or("missing first")?;
    assert_eq!(first.status(), Status::Partial, "{:?}", first.hls_outcome());
    assert_eq!(first.duration_secs, Some(30));
    assert_eq!(first.bytes(), 564);
    assert_eq!(first.reused(), 1);
    assert_eq!(
        std::fs::read(first.path().ok_or("missing published file")?)?,
        vec![0x47; 564]
    );
    assert!(!first.can_retry());
    Ok(())
}

#[test]
fn history_discards_old_plans_without_removing_output_files() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    let mut manager = MediaManager::default();
    std::fs::write(directory.path().join("clip.ts"), b"keep")?;
    for _ in 0..=HISTORY_LIMIT {
        let mut job = Job::stream(
            manager.next_job_id(),
            Plan::Hls(Box::new(hls_plan()?)),
            target.clone(),
            None,
        );
        job.cancel();
        manager.add(job);
    }
    manager.poll();
    assert_eq!(manager.jobs().len(), HISTORY_LIMIT);
    assert_eq!(
        manager.jobs().iter().filter(|job| job.can_retry()).count(),
        RETRY_LIMIT
    );
    assert_eq!(std::fs::read(directory.path().join("clip.ts"))?, b"keep");
    Ok(())
}

#[test]
fn switching_from_full_drains_only_the_buffered_segments() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    for mode in [DownloadMode::Playback, DownloadMode::Off] {
        for complete in [false, true] {
            let mut manager = MediaManager::new(MediaSettings {
                mode: DownloadMode::Full,
                min_segments: 1,
                directory: target.directory.clone(),
                ..MediaSettings::default()
            });
            let mut session = Session::detached(8);
            session.push_record(captured(
                "clip.m3u8",
                b"#EXTM3U\n#EXTINF:15,\na.ts\n#EXTINF:15,\nb.ts\n#EXT-X-ENDLIST",
            )?);
            session.push_record(captured("a.ts", &[0x47; 564])?);
            if complete {
                session.push_record(captured("b.ts", &[0x47; 564])?);
            }
            let (wake, replies) = std::sync::mpsc::channel();
            manager.capture(
                &session,
                if complete { 3 } else { 2 },
                &target.storage,
                Arc::new(move || {
                    let _ = wake.send(());
                }),
            );
            if !complete {
                // Let the worker acknowledge the batch and enqueue Event::Full
                // after buffering. Change mode before consuming that event.
                manager.poll_workers(false);
                for _ in 0..2 {
                    replies.recv_timeout(std::time::Duration::from_secs(10))?;
                }
            }
            manager.configure(MediaSettings {
                mode,
                ..manager.settings.clone()
            });
            manager.poll_workers(true);
            assert!(manager.workers.is_empty());
            let [job] = manager.jobs() else {
                return Err("expected one cached job".into());
            };
            assert!(job.recording.is_some());
            assert!(job.playback.is_none());
            assert_eq!(job.status(), Status::Queued);
            assert_eq!(job.total, if complete { 2 } else { 1 });
        }
    }
    Ok(())
}

#[test]
fn disabling_playback_flushes_the_inflight_batch_without_accepting_network_jobs() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    let mut manager = MediaManager::new(MediaSettings {
        mode: DownloadMode::Playback,
        min_segments: 1,
        directory: target.directory.clone(),
        ..MediaSettings::default()
    });
    let dash = dash_plan()?;
    manager.automatic(
        Ready {
            origins: vec![dash.manifest_url.origin()],
            plan: Plan::Dash(Box::new(dash)),
            partial: false,
            quality: None,
        },
        &target,
        None,
    );
    assert!(manager.jobs().is_empty());

    let mut session = Session::detached(8);
    session.push_record(captured(
        "clip.m3u8",
        b"#EXTM3U\n#EXTINF:15,\na.ts\n#EXTINF:15,\nb.ts\n#EXT-X-ENDLIST",
    )?);
    session.push_record(captured("a.ts", &[0x47; 564])?);
    manager.capture(&session, 2, &target.storage, target.wake);
    manager.poll_workers(false);
    manager.configure(MediaSettings::default());
    manager.poll_workers(true);
    let job = manager.jobs().first().ok_or("missing recording")?;
    assert!(job.recording.is_some());
    assert_eq!(job.status(), Status::Queued);
    assert_eq!(job.total, 1);
    assert!(manager.workers.is_empty());
    Ok(())
}

#[test]
fn shutdown_drains_a_page_of_images_with_identical_names_once_each() -> TestResult {
    use crate::settings::DownloadFormat;
    let directory = tempfile::tempdir()?;
    let mut manager = MediaManager::new(MediaSettings {
        directory: directory.path().join("new"),
        mode: DownloadMode::Playback,
        formats: [DownloadFormat::Jpeg].into(),
        extra_extensions: vec!["jpg".into()],
        concurrency: 1,
        ..MediaSettings::default()
    });
    let mut session = Session::detached(64);
    let images = 45_u8;
    for id in 0..images {
        session.push_record(captured(&format!("album.jpg?signature=hidden{id}"), &[id])?);
    }
    manager.capture(
        &session,
        usize::from(images),
        &Storage::unavailable(),
        Arc::new(|| ()),
    );
    manager.poll();
    manager.shutdown();
    assert_eq!(manager.jobs().len(), usize::from(images));
    let mut bodies = HashSet::new();
    for job in manager.jobs() {
        assert_eq!(job.file_format(), Some("JPEG"));
        assert_eq!(job.status(), Status::Completed);
        assert!(!job.name.contains("hidden"));
        assert_eq!(job.bytes(), 1);
        bodies.insert(std::fs::read(job.path().ok_or("missing image")?)?);
    }
    assert_eq!(bodies, (0..images).map(|id| vec![id]).collect());
    Ok(())
}

#[test]
fn file_jobs_can_pause_cancel_and_retry_a_post_response() -> TestResult {
    use crate::settings::DownloadFormat;
    let directory = tempfile::tempdir()?;
    let storage = Storage::unavailable();
    let mut manager = MediaManager::new(MediaSettings {
        directory: directory.path().to_owned(),
        mode: DownloadMode::Full,
        formats: [DownloadFormat::Html].into(),
        ..MediaSettings::default()
    });
    let mut session = Session::detached(8);
    let record = |method| ExchangeBuilder::http(method, "http://cdn.test/page.html");
    let body =
        || ResponseFixture::new(StatusCode::OK).body(b"<html/>".to_vec(), BodyLifecycle::Complete);
    session.push_record(record(Method::POST)?.respond(body())?);
    session.push_record(
        record(Method::GET)?
            .replay_of(RecordId::next())
            .respond(body())?,
    );
    session.push_record(record(Method::HEAD)?.respond(ResponseFixture::new(StatusCode::OK))?);
    manager.capture(&session, 3, &storage, Arc::new(|| ()));
    manager.finish_capture();
    manager.poll_workers(true);
    assert_eq!(manager.jobs().len(), 1);
    let id = manager.jobs().first().ok_or("missing post body")?.id;
    manager.pause(id, true);
    manager.poll();
    assert_eq!(manager.job(id).map(Job::status), Some(Status::Paused));
    manager.cancel(id);
    assert!(manager.job(id).is_some_and(Job::can_retry));
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    manager.retry(id);
    manager.shutdown();
    let job = manager.job(id).ok_or("missing job")?;
    assert_eq!(job.status(), Status::Completed);
    assert_eq!(
        std::fs::read(job.path().ok_or("missing file")?)?,
        b"<html/>"
    );
    Ok(())
}

#[test]
fn selecting_images_during_a_recording_keeps_stream_and_response_boundaries() -> TestResult {
    use crate::settings::DownloadFormat;
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    let mut manager = MediaManager::new(MediaSettings {
        mode: DownloadMode::Playback,
        min_segments: 1,
        directory: target.directory.clone(),
        ..MediaSettings::default()
    });
    let mut session = Session::detached(8);
    session.push_record(captured(
        "concert.m3u8",
        b"#EXTM3U\n#EXTINF:15,\na.ts\n#EXTINF:15,\nb.ts",
    )?);
    session.push_record(captured("a.ts", &[0x47; 564])?);
    session.push_record(captured("before.jpg", b"before")?);
    manager.capture(&session, 3, &target.storage, target.wake.clone());
    let mut policy = manager.settings().clone();
    policy.formats.insert(DownloadFormat::Jpeg);
    manager.configure(policy);
    session.push_record(captured("after.jpg", b"after")?);
    session.push_record(captured("b.ts", &[0x47; 564])?);
    manager.capture(&session, 2, &target.storage, target.wake);
    manager.finish_capture();
    manager.poll_workers(true);
    assert_eq!(manager.jobs().len(), 2);
    let stream = manager
        .jobs()
        .iter()
        .find(|job| job.recording.is_some())
        .ok_or("lost recording")?;
    assert_eq!(stream.status(), Status::Queued);
    assert_eq!(stream.total, 2);
    let file = manager
        .jobs()
        .iter()
        .find(|job| job.file_format().is_some())
        .ok_or("missing JPEG")?;
    assert_eq!(file.name, "after.jpg");
    Ok(())
}

fn receiving_jpeg() -> (Session, BodyPreviewWriter) {
    let mut session = Session::detached(4);
    let writer = ExchangeWriter::start(
        RecordId::next(),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::GET,
            "http://cdn.test/still.jpg".into(),
            HeaderPreview::default(),
            vec![],
        ),
    );
    let body = BodyPreviewWriter::new(100);
    assert!(writer.settle(Outcome::Response(CapturedResponse::new(
        StatusCode::OK,
        Version::HTTP_11,
        "OK".into(),
        HeaderPreview::default(),
        body.preview(),
    ))));
    body.observe(b"first");
    session.push_record(writer.exchange().clone());
    (session, body)
}

#[test]
fn a_pending_file_survives_adding_a_second_file_type() -> TestResult {
    use crate::settings::DownloadFormat;
    let directory = tempfile::tempdir()?;
    let mut manager = MediaManager::new(MediaSettings {
        mode: DownloadMode::Full,
        formats: [DownloadFormat::Jpeg].into(),
        directory: directory.path().to_owned(),
        ..MediaSettings::default()
    });
    let (session, body) = receiving_jpeg();
    manager.capture(&session, 1, &Storage::unavailable(), Arc::new(|| ()));
    let mut policy = manager.settings().clone();
    policy.formats.insert(DownloadFormat::Html);
    manager.configure(policy);
    body.observe(b"-last");
    body.complete();
    manager.capture(&session, 0, &Storage::unavailable(), Arc::new(|| ()));
    manager.shutdown();
    assert_eq!(
        std::fs::read(directory.path().join("still.jpg"))?,
        b"first-last"
    );
    Ok(())
}

#[test]
fn a_pending_file_completed_after_the_last_frame_is_flushed_at_shutdown() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut manager = MediaManager::new(MediaSettings {
        mode: DownloadMode::Full,
        formats: [crate::settings::DownloadFormat::Jpeg].into(),
        directory: directory.path().to_owned(),
        ..MediaSettings::default()
    });
    let (session, body) = receiving_jpeg();
    manager.capture(&session, 1, &Storage::unavailable(), Arc::new(|| ()));
    body.complete();
    manager.shutdown();
    assert_eq!(std::fs::read(directory.path().join("still.jpg"))?, b"first");
    Ok(())
}

#[test]
fn late_results_survive_many_more_recently_started_file_jobs() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    let mut manager = MediaManager::default();
    let mut video = Job::stream(
        manager.next_job_id(),
        Plan::Hls(Box::new(hls_plan()?)),
        target,
        None,
    );
    video.pause(true);
    let id = manager.add(video);
    for _ in 0..HISTORY_LIMIT {
        let job = Job::test_published(
            manager.next_job_id(),
            directory.path().join("image.jpg"),
            false,
        );
        manager.add(job);
    }
    manager.poll();
    manager.pause(id, false);
    manager.poll();
    manager.job_mut(id).ok_or("lost video")?.wait();
    manager.poll();
    assert_eq!(manager.jobs().len(), HISTORY_LIMIT);
    assert_eq!(manager.job(id).map(Job::status), Some(Status::Completed));
    Ok(())
}

#[test]
fn late_authentication_challenges_keep_their_retry_plan() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    let mut manager = MediaManager::default();
    let mut video = Job::stream(
        manager.next_job_id(),
        Plan::Hls(Box::new(hls_plan()?)),
        target.clone(),
        None,
    );
    video.pause(true);
    let id = manager.add(video);
    for _ in 0..RETRY_LIMIT {
        let mut job = Job::stream(
            manager.next_job_id(),
            Plan::Hls(Box::new(hls_plan()?)),
            target.clone(),
            None,
        );
        job.cancel();
        manager.add(job);
    }
    // No intervening frame. These eight cancellations are still older than
    // the authentication challenge for the long-running video.
    manager.job_mut(id).ok_or("lost video")?.require_auth();
    manager.poll();
    assert!(manager.job(id).is_some_and(Job::can_retry));
    assert_eq!(
        manager.jobs().iter().filter(|job| job.can_retry()).count(),
        RETRY_LIMIT
    );
    Ok(())
}

#[test]
fn repeated_gets_publish_once_per_session_url_and_body() -> TestResult {
    use crate::settings::DownloadFormat;
    let directory = tempfile::tempdir()?;
    let mut manager = MediaManager::new(MediaSettings {
        directory: directory.path().to_owned(),
        mode: DownloadMode::Playback,
        formats: [DownloadFormat::Html].into(),
        concurrency: 8,
        ..MediaSettings::default()
    });
    let mut session = Session::detached(40);
    let id = SessionId::next();
    let record = |session, path: &str, body: &str| -> TestResult<Exchange> {
        Ok(
            ExchangeBuilder::http(Method::GET, format!("http://example.test/{path}"))?
                .session(session)
                .respond(
                    ResponseFixture::new(StatusCode::OK)
                        .body(body.as_bytes().to_vec(), BodyLifecycle::Complete),
                )?,
        )
    };
    for _ in 0..24 {
        session.push_record(record(id, "page.html?n=1", "first")?);
    }
    session.push_record(record(id, "page.html?n=1", "other")?);
    session.push_record(record(id, "page.html?n=2", "first")?);
    session.push_record(record(SessionId::next(), "page.html?n=1", "first")?);
    manager.capture(&session, 27, &Storage::unavailable(), Arc::new(|| ()));
    manager.finish_capture();
    manager.poll_workers(true);
    manager.poll();
    assert_eq!(manager.jobs().iter().filter(|j| j.running()).count(), 8);
    manager.shutdown();
    let mut bodies = std::fs::read_dir(directory.path())?
        .map(|entry| std::fs::read_to_string(entry?.path()))
        .collect::<Result<Vec<_>, _>>()?;
    bodies.sort();
    assert_eq!(bodies, ["first", "first", "first", "other"]);
    assert_eq!(manager.jobs().len(), 4);
    assert!(
        manager
            .jobs()
            .iter()
            .all(|job| job.status() == Status::Completed)
    );
    Ok(())
}

#[test]
fn ending_full_capture_during_buffering_queues_only_the_captured_video() -> TestResult {
    use crate::settings::DownloadFormat;
    for received in [2, 3] {
        let directory = tempfile::tempdir()?;
        let mut manager = MediaManager::new(MediaSettings {
            mode: DownloadMode::Full,
            directory: directory.path().to_owned(),
            formats: [DownloadFormat::Hls, DownloadFormat::Jpeg].into(),
            ..MediaSettings::default()
        });
        let mut session = Session::detached(8);
        session.push_record(captured(
            "clip.m3u8",
            b"#EXTM3U\n#EXTINF:10,\na.jpg\n#EXTINF:10,\nb.jpg\n#EXTINF:10,\nc.jpg\n#EXT-X-ENDLIST",
        )?);
        for name in ["a.jpg", "b.jpg", "c.jpg"].into_iter().take(received) {
            session.push_record(captured(name, &[0x47; 564])?);
        }
        manager.capture(
            &session,
            received + 1,
            &Storage::unavailable(),
            Arc::new(|| ()),
        );
        manager.configure(MediaSettings::default());
        manager.poll_workers(true);
        let [job] = manager.jobs() else {
            return Err("expected a single recording and no loose JPEGs".into());
        };
        assert!(job.recording.is_some());
        assert_eq!(job.status(), Status::Queued);
        assert_eq!(job.total, received);
        assert_eq!(job.name, "clip.mp4");
    }
    Ok(())
}

#[test]
fn changing_stream_policy_preserves_file_history_but_changing_directory_does_not() -> TestResult {
    use crate::settings::DownloadFormat;
    let directory = tempfile::tempdir()?;
    let mut manager = MediaManager::new(MediaSettings {
        mode: DownloadMode::Playback,
        directory: directory.path().to_owned(),
        formats: [DownloadFormat::Jpeg].into(),
        ..MediaSettings::default()
    });
    let mut session = Session::detached(8);
    for (mode, folder) in [
        (DownloadMode::Playback, directory.path().to_owned()),
        (DownloadMode::Full, directory.path().to_owned()),
        (DownloadMode::Full, directory.path().join("other")),
    ] {
        manager.configure(MediaSettings {
            mode,
            directory: folder,
            ..manager.settings.clone()
        });
        session.push_record(captured("poster.jpg", b"image")?);
        manager.capture(&session, 1, &Storage::unavailable(), Arc::new(|| ()));
    }
    manager.shutdown();
    assert_eq!(manager.jobs().len(), 2);
    for file in ["poster.jpg", "other/poster.jpg"] {
        assert_eq!(std::fs::read(directory.path().join(file))?, b"image");
    }
    Ok(())
}

#[test]
fn full_stream_queue_reports_incomplete_instead_of_exporting_mislabeled_jpegs() -> TestResult {
    use crate::settings::DownloadFormat;
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    let mut manager = MediaManager::new(MediaSettings {
        mode: DownloadMode::Playback,
        directory: target.directory.clone(),
        formats: [DownloadFormat::Hls, DownloadFormat::Jpeg].into(),
        ..MediaSettings::default()
    });
    for _ in 0..AUTOMATIC_QUEUE_LIMIT {
        let job = Job::from_recording(
            manager.next_job_id(),
            target.directory.clone(),
            Recording {
                id: RecordId::next(),
                name: "clip.ts".into(),
                live: false,
                segments: 0,
                bytes: 0,
                hls: true,
                quality: None,
            },
        );

        manager.add(job);
    }
    let mut session = Session::detached(8);
    session.push_record(captured(
        "film.m3u8",
        b"#EXTM3U\n#EXTINF:15,\na.jpg\n#EXTINF:15,\nb.jpg\n#EXT-X-ENDLIST",
    )?);
    session.push_record(captured("a.jpg", b"a")?);
    session.push_record(captured("b.jpg", b"b")?);
    manager.capture(&session, 3, &target.storage, target.wake);
    manager.finish_capture();
    manager.poll_workers(true);
    assert_eq!(manager.jobs().len(), AUTOMATIC_QUEUE_LIMIT + 1);
    let rejected = manager.jobs().last().ok_or("no status")?;
    assert_eq!(rejected.status(), Status::Incomplete);
    assert_eq!(rejected.name, "film.mp4");
    Ok(())
}

#[test]
fn only_failed_full_downloads_fall_back_before_or_after_capture_ends() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = target(&directory);
    for (finished, cancel) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut manager = MediaManager::new(MediaSettings {
            mode: DownloadMode::Full,
            directory: directory.path().to_owned(),
            ..MediaSettings::default()
        });
        let id = RecordId::next();
        let info = Recording {
            id,
            name: "clip.ts".into(),
            live: false,
            segments: 1,
            bytes: 564,
            hls: true,
            quality: Some(720),
        };
        let captured = Ready {
            plan: Plan::Hls(Box::new(hls_plan()?)),
            origins: Vec::new(),
            partial: true,
            quality: Some(720),
        };
        let mut full = hls_plan()?;
        let origin = full.playlist.url.origin();
        full.suggested_file_name = "full.ts".into();
        manager.automatic(
            Ready {
                plan: Plan::Hls(Box::new(full)),
                origins: vec![origin],
                partial: false,
                quality: Some(1080),
            },
            &target,
            Some(info),
        );
        let mut pending = Some(captured);
        if finished {
            manager.finalize(id, pending.take().ok_or("missing capture")?, &target);
        }
        let job = manager.recording(id).ok_or("missing row")?;
        let row = job.id;
        if cancel {
            manager.cancel(row);
            if let Some(ready) = pending {
                manager.finalize(id, ready, &target);
            }
            let cancelled = manager.job_mut(row).ok_or("lost cancelled row")?;
            assert_eq!(cancelled.status(), Status::Cancelled);
            assert!(cancelled.playback.is_none());
            assert!(!cancelled.fall_back());
            continue;
        }
        if finished {
            job.require_auth();
        } else {
            job.test_fail();
        }
        assert!(job.fall_back());
        if let Some(ready) = pending {
            assert_eq!(job.status(), Status::Recording);
            assert_eq!(job.completed(), 1);
            manager.finalize(id, ready, &target);
        }
        assert_eq!(manager.jobs().len(), 1);
        let job = manager.job_mut(row).ok_or("lost row")?;
        assert_eq!(job.status(), Status::Queued);
        assert_eq!(job.quality, Some(720));
        assert!(job.can_flush());
        job.test_fail();
        assert!(!job.fall_back());
        assert_eq!(manager.settings().mode, DownloadMode::Full);
    }
    Ok(())
}

#[test]
fn removing_downloads_keeps_live_jobs_and_failed_deletions() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let mut selected = HashSet::new();
    for (name, status) in [
        ("done", Status::Completed),
        ("active", Status::Running),
        ("changed", Status::Partial),
    ] {
        let id = manager.next_job_id();
        let path = directory.path().join(name);
        std::fs::write(&path, b"data")?;
        let job = if status == Status::Running {
            let mut job = Job::stream(
                id,
                Plan::Hls(Box::new(hls_plan()?)),
                target(&directory),
                None,
            );
            job.start(None)?;
            job
        } else {
            Job::test_published(id, path, status == Status::Partial)
        };
        selected.insert(job.id);
        manager.jobs.push(job);
    }
    let plan = manager.plan_deletion(&selected);
    assert_eq!(plan.paths().len(), 2);
    let changed = directory.path().join("changed");
    std::fs::write(&changed, b"replacement")?;
    let removed = plan.delete();
    manager.remove_history(&removed);
    assert_eq!(manager.jobs().len(), 2);
    assert!(!directory.path().join("done").exists());
    manager.remove_history(&selected);
    assert_eq!(manager.jobs().len(), 1);
    assert_eq!(manager.active_count(), 1);
    assert_eq!(std::fs::read(changed)?, b"replacement");
    assert!(directory.path().join("active").exists());
    Ok(())
}
