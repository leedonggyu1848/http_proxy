#![expect(clippy::unwrap_used, reason = "synthetic fixtures in tests")]

use std::ffi::OsString;
use std::io::{self, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use http::{Method, StatusCode};
use http_inspector_exchange::{
    BodyLifecycle, BodySide, ExchangeBuilder, ResponseFixture, SessionId,
};
use http_inspector_hls::CachedSegment;
use http_inspector_hls::media::valid_whole_fmp4;
use http_inspector_store::BodyStore;
use http_inspector_store::body_store::BodyRecorder;
use tokio::sync::watch;

use super::assemble::{
    AssembledTrack, CANCEL_CHUNK_BYTES, CancellableWriter, Source, copy_resource_cancellable,
};
use super::handle::run_job;
use super::mux::{arguments, mux};
use super::progress::SharedProgress;
use super::types::{
    DashDownloadConfig, DashDownloadError, DashDownloadOutcome, DashDownloadPhase, DashResource,
};
use crate::mpd::{DashContainer, DashTrackKind};
use crate::plan::{DashSegmentRole, build_download_plan, inspect_dash_session};

fn track(dir: &std::path::Path, name: &str, container: DashContainer) -> AssembledTrack {
    let path = dir.join(name);
    std::fs::write(&path, b"x").unwrap();
    AssembledTrack { path, container }
}

fn strings(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn window(args: &[String], needle: &[&str]) -> bool {
    args.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn separate_audio_and_video_map_one_stream_each_from_local_files() {
    let dir = tempfile::tempdir().unwrap();
    let video = track(dir.path(), "track0.mp4", DashContainer::Fmp4);
    let audio = track(dir.path(), "track1.mp4", DashContainer::Fmp4);
    let args = strings(
        &arguments(
            (&video, DashTrackKind::Video),
            Some(&audio),
            &dir.path().join("out.mp4"),
        )
        .unwrap(),
    );
    assert!(window(&args, &["-map", "0:v:0", "-map", "1:a:0"]));
    assert_eq!(args.iter().filter(|a| *a == "-i").count(), 2);
    assert_eq!(
        args.iter().filter(|a| *a == "-protocol_whitelist").count(),
        3
    );
    assert!(window(&args, &["-f", "mov", "-enable_drefs", "0", "-i"]));
    for (index, arg) in args.iter().enumerate() {
        if args
            .get(index.wrapping_sub(1))
            .is_some_and(|prev| prev == "-i")
        {
            assert!(arg.starts_with("file:/"), "{arg}");
        }
        assert!(!arg.contains("://"), "{arg}");
    }
    assert!(args.last().unwrap().starts_with("file:/"));
    assert!(args.last().unwrap().ends_with("out.mp4"));
}

#[test]
fn muxed_ts_keeps_audio_unless_separate_audio_is_selected() {
    let dir = tempfile::tempdir().unwrap();
    let muxed = track(dir.path(), "track0.ts", DashContainer::MpegTs);
    let out = dir.path().join("out.mp4");
    let args = strings(&arguments((&muxed, DashTrackKind::Muxed), None, &out).unwrap());
    assert!(window(&args, &["-f", "mpegts", "-i"]));
    assert!(window(&args, &["-map", "0:v:0", "-map", "0:a?"]));

    let audio = track(dir.path(), "track1.mp4", DashContainer::Fmp4);
    let args = strings(&arguments((&muxed, DashTrackKind::Muxed), Some(&audio), &out).unwrap());
    assert!(window(&args, &["-map", "0:v:0", "-map", "1:a:0"]));
    assert!(!args.iter().any(|a| a == "0:a?"));

    let video = track(dir.path(), "track2.ts", DashContainer::MpegTs);
    let args = strings(&arguments((&video, DashTrackKind::Video), None, &out).unwrap());
    assert!(window(&args, &["-map", "0:v:0", "-dn"]));
    assert!(!args.iter().any(|a| a.contains(":a")));
}

#[test]
fn error_messages_name_only_track_and_position() {
    let resource = DashResource {
        track: DashTrackKind::Audio,
        role: DashSegmentRole::Media(2),
    };
    let error = DashDownloadError::HttpStatus {
        resource,
        status: 403,
    };
    assert_eq!(error.to_string(), "HTTP 403 on audio segment #3");
    let init = DashResource {
        track: DashTrackKind::Video,
        role: DashSegmentRole::Init,
    };
    assert_eq!(
        DashDownloadError::InvalidMedia { resource: init }.to_string(),
        "video initialization segment is not valid media for its declared container"
    );
    let whole = DashResource {
        track: DashTrackKind::Video,
        role: DashSegmentRole::Whole,
    };
    assert_eq!(whole.to_string(), "video media file");
}

fn mp4_box(kind: [u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + payload.len()).unwrap();
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(payload);
    out
}

#[test]
fn valid_whole_fmp4_accepts_fragmented_and_progressive_and_rejects_partial() {
    let fragmented = [
        mp4_box(*b"ftyp", b"iso5"),
        mp4_box(*b"moov", b"head"),
        mp4_box(*b"sidx", b"idx"),
        mp4_box(*b"moof", b"frag"),
        mp4_box(*b"mdat", b"data"),
    ]
    .concat();
    let progressive_faststart = [
        mp4_box(*b"ftyp", b"isom"),
        mp4_box(*b"moov", b"head"),
        mp4_box(*b"mdat", b"data"),
    ]
    .concat();
    let progressive_moov_last = [
        mp4_box(*b"ftyp", b"isom"),
        mp4_box(*b"free", b""),
        mp4_box(*b"mdat", b"data"),
        mp4_box(*b"moov", b"head"),
    ]
    .concat();
    for valid in [fragmented, progressive_faststart, progressive_moov_last] {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&valid).unwrap();
        assert!(valid_whole_fmp4(&mut file, 0, valid.len() as u64).unwrap());
    }

    let init_only = [mp4_box(*b"ftyp", b"iso5"), mp4_box(*b"moov", b"head")].concat();
    let fragment_only = [mp4_box(*b"moof", b"frag"), mp4_box(*b"mdat", b"data")].concat();
    let dangling_moof = [
        mp4_box(*b"ftyp", b"iso5"),
        mp4_box(*b"moov", b"head"),
        mp4_box(*b"moof", b"frag"),
    ]
    .concat();
    let truncated = [
        mp4_box(*b"ftyp", b"iso5"),
        mp4_box(*b"moov", b"head"),
        b"\0\0\0\x20mdat1234".to_vec(),
    ]
    .concat();
    let fake_playlist = b"#EXTM3U\nhttps://attacker.invalid/secret\n".to_vec();
    for invalid in [
        init_only,
        fragment_only,
        dangling_moof,
        truncated,
        fake_playlist,
    ] {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&invalid).unwrap();
        assert!(!valid_whole_fmp4(&mut file, 0, invalid.len() as u64).unwrap());
    }
}

/// Sink that flips `cancelled` right after accepting its first non-empty write.
struct CancelAfterFirstWrite<'a> {
    cancelled: &'a AtomicBool,
    written: usize,
}

impl io::Write for CancelAfterFirstWrite<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.written += buf.len();
        if !buf.is_empty() {
            self.cancelled.store(true, Ordering::Release);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn cancellable_writer_stops_write_all_after_first_chunk() {
    let payload = vec![0xAB; CANCEL_CHUNK_BYTES * 8];
    let cancelled = AtomicBool::new(false);
    let mut sink = CancelAfterFirstWrite {
        cancelled: &cancelled,
        written: 0,
    };
    let mut writer = CancellableWriter::new(&mut sink, &cancelled);
    let result = writer.write_all(&payload);
    assert!(result.is_err());
    assert!(writer.is_aborted());
    assert_eq!(sink.written, CANCEL_CHUNK_BYTES);
}

#[test]
fn copy_resource_cancellable_stops_mid_copy_for_body_store_and_fetched_file() {
    let total_size = CANCEL_CHUNK_BYTES * 8;
    let payload = [
        mp4_box(*b"ftyp", b"iso5"),
        mp4_box(*b"moov", b"head"),
        mp4_box(*b"mdat", &vec![0x55; total_size]),
    ]
    .concat();

    // 1) Disk-backed BodyStore cached segment (> preview size).
    let store_dir = tempfile::tempdir().unwrap();
    let store = BodyStore::open(store_dir.path()).unwrap();
    let exchange = ExchangeBuilder::http(Method::GET, "http://cdn.test/vod/single.mp4")
        .unwrap()
        .respond(
            ResponseFixture::new(StatusCode::OK).body(payload.clone(), BodyLifecycle::Complete),
        )
        .unwrap();
    let mut recorder = BodyRecorder::new(store.clone(), exchange.id().value(), BodySide::Response);
    recorder.observe(&payload);
    recorder.end(BodyLifecycle::Complete);
    // Wait deterministically for the BodyStore writer barrier via CachedSegment lookup.
    let cached = loop {
        if let Some(cached) = CachedSegment::from_complete_response(&exchange, Some(&store)) {
            break cached;
        }
        std::thread::yield_now();
    };
    let cancelled = AtomicBool::new(false);
    let mut sink = CancelAfterFirstWrite {
        cancelled: &cancelled,
        written: 0,
    };
    let result =
        copy_resource_cancellable(Source::Cached(&cached), Some(&store), &mut sink, &cancelled)
            .unwrap();
    assert_eq!(result, None);
    assert!(sink.written > 0 && sink.written <= CANCEL_CHUNK_BYTES);

    // 2) Fetched temporary `.part` file.
    let file_dir = tempfile::tempdir().unwrap();
    let part_path = file_dir.path().join("t0-000000.part");
    std::fs::write(&part_path, &payload).unwrap();
    let cancelled = AtomicBool::new(false);
    let mut sink = CancelAfterFirstWrite {
        cancelled: &cancelled,
        written: 0,
    };
    let result =
        copy_resource_cancellable(Source::Fetched(part_path), None, &mut sink, &cancelled).unwrap();
    assert_eq!(result, None);
    assert!(sink.written > 0 && sink.written <= CANCEL_CHUNK_BYTES);
}

#[test]
fn mux_skips_ffmpeg_when_already_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    // Nonexistent input would fail canonicalize/ffmpeg if mux did not short-circuit.
    let missing = AssembledTrack {
        path: dir.path().join("does-not-exist.mp4"),
        container: DashContainer::Fmp4,
    };
    let cancelled = AtomicBool::new(true);
    let result = mux(
        (&missing, DashTrackKind::Video),
        None,
        dir.path(),
        &cancelled,
    )
    .unwrap();
    assert!(result.is_none());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

fn cached_config(output: &std::path::Path) -> DashDownloadConfig {
    let mpd_xml = br#"<?xml version="1.0" encoding="utf-8"?>
<MPD type="static" mediaPresentationDuration="PT2S">
  <Period id="0">
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <Representation id="v" bandwidth="500000" width="160" height="90">
        <BaseURL>single.mp4</BaseURL>
        <SegmentBase indexRange="100-199"><Initialization range="0-99" /></SegmentBase>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    let payload = [
        mp4_box(*b"ftyp", b"iso5"),
        mp4_box(*b"moov", b"head"),
        mp4_box(*b"mdat", &[0x11; 64]),
    ]
    .concat();
    let session = SessionId::next();
    let mpd = ExchangeBuilder::http(Method::GET, "http://cdn.test/vod/demo.mpd")
        .unwrap()
        .session(session)
        .respond(
            ResponseFixture::new(StatusCode::OK).body(mpd_xml.to_vec(), BodyLifecycle::Complete),
        )
        .unwrap();
    let media = ExchangeBuilder::http(Method::GET, "http://cdn.test/vod/single.mp4")
        .unwrap()
        .session(session)
        .respond(ResponseFixture::new(StatusCode::OK).body(payload, BodyLifecycle::Complete))
        .unwrap();
    let inspected = inspect_dash_session(&mpd, None).unwrap();
    let plan =
        build_download_plan(&inspected, inspected.default_selection, &[mpd, media], None).unwrap();
    assert_eq!(plan.cached_count, 1);
    assert_eq!(plan.missing_count, 0);

    DashDownloadConfig::new(plan, output.to_owned(), None)
}

#[test]
fn cancelling_paused_assembly_wakes_the_worker_and_removes_private_files() {
    use std::sync::mpsc;
    use std::time::Duration;

    let out_dir = tempfile::tempdir().unwrap();
    let config = cached_config(out_dir.path());
    let (started, assembling) = mpsc::channel();
    let (release, proceed) = mpsc::channel();
    let proceed = Mutex::new(Some(proceed));
    let handle = super::start_dash_download(config, move || {
        let gate = proceed.lock().unwrap().take();
        if let Some(receiver) = gate {
            started.send(()).unwrap();
            receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        }
    })
    .unwrap();
    assembling.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(handle.progress().phase, DashDownloadPhase::Assembling);
    assert_eq!(handle.totals().completed, 1);
    assert_eq!(handle.totals().reused, 1);
    assert_eq!(handle.totals().downloaded_bytes, 0);
    handle.set_paused(true);
    release.send(()).unwrap();
    handle.cancel();
    assert_eq!(handle.wait(), DashDownloadOutcome::Cancelled);
    assert_eq!(std::fs::read_dir(out_dir.path()).unwrap().count(), 0);
}

#[test]
fn cancelling_single_segment_cached_job_during_assembling_never_enters_muxing() {
    let out_dir = tempfile::tempdir().unwrap();
    let config = cached_config(out_dir.path());
    let shared = Arc::new(SharedProgress::from_plan(&config.plan));
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let phases: Arc<Mutex<Vec<DashDownloadPhase>>> = Arc::default();
    let notify_shared = Arc::clone(&shared);
    let notify_phases = Arc::clone(&phases);
    let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let phase = notify_shared.snapshot().phase;
        notify_phases.lock().unwrap().push(phase);
        if phase == DashDownloadPhase::Assembling {
            notify_shared.cancelled.store(true, Ordering::Release);
        }
    });

    let outcome = run_job(&config, None, &shared, &cancel_tx, cancel_rx, &notify);
    assert_eq!(outcome, DashDownloadOutcome::Cancelled);
    let observed = phases.lock().unwrap().clone();
    assert!(observed.contains(&DashDownloadPhase::Assembling));
    assert!(!observed.contains(&DashDownloadPhase::Muxing));
    assert_eq!(std::fs::read_dir(out_dir.path()).unwrap().count(), 0);
}
