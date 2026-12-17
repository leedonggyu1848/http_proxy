use std::fs;

use http::{HeaderValue, header};
use http_inspector_exchange::{ExchangeBuilder, ResponseFixture, body_preview_fixture};
use http_inspector_store::body_store::BodyRecorder;

use super::*;
use crate::settings::{DownloadFormat as F, DownloadMode};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn settings(formats: &[F]) -> MediaSettings {
    MediaSettings {
        mode: DownloadMode::Playback,
        formats: formats.iter().copied().collect(),
        ..MediaSettings::default()
    }
}

fn file_plan(record: &Exchange, settings: &MediaSettings) -> Option<FilePlan> {
    let url = HlsUrl::parse_absolute(record.request().target()).ok()?;
    FileHistory::default().plan(record, &url, settings)
}

fn captured(path: &str, response: ResponseFixture) -> TestResult<Exchange> {
    Ok(
        ExchangeBuilder::inspected_https(Method::GET, format!("https://cdn.test/{path}"))?
            .respond(response)?,
    )
}

fn response(mime: &'static str) -> ResponseFixture {
    ResponseFixture::new(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static(mime))
        .body("body", BodyLifecycle::Complete)
}

#[test]
fn mime_controls_selection_and_fixes_misleading_extensions() -> TestResult {
    let selected = settings(&[F::Jpeg, F::Html, F::Css, F::JavaScript, F::Json]);
    for (path, mime, name) in [
        ("img?token=x", "Image/JPEG; quality=85", "img.jpg"),
        ("thumb.jpg", "text/html", "thumb.html"),
        ("", "application/xhtml+xml", "response.html"),
        ("code.exe", "text/javascript", "code.js"),
        ("style", "text/css", "style.css"),
        ("data", "application/problem+json", "data.json"),
        ("raw.JPG?t=x", "application/octet-stream", "raw.jpg"),
    ] {
        let plan = file_plan(&captured(path, response(mime))?, &selected).ok_or("missing file")?;
        assert_eq!(plan.name, name);
    }
    for mime in ["image/png", "text/html", "image/gif", "application/pdf"] {
        assert!(file_plan(&captured("raw.jpg", response(mime))?, &settings(&[F::Jpeg])).is_none());
    }
    Ok(())
}

#[test]
fn custom_extensions_cannot_override_a_specific_response_format() -> TestResult {
    let mut selected = settings(&[]);
    selected.extra_extensions = vec!["epub".into(), ".log".into(), "jpg".into(), "wasm".into()];
    for mime in [
        "text/html",
        "image/png",
        "application/json",
        "application/problem+json",
    ] {
        let record = captured("book.epub", response(mime))?;
        assert!(file_plan(&record, &selected).is_none(), "{mime}");
    }
    for (path, mime) in [
        ("book.epub", "application/epub+zip"),
        ("book.epub", "application/octet-stream"),
        ("trace.log", "text/plain"),
        ("photo.jpg", "image/jpeg"),
        ("engine.wasm", "application/wasm"),
    ] {
        let record = captured(path, response(mime))?;
        let file = file_plan(&record, &selected).ok_or(mime)?;
        assert_eq!(file.name, path);
    }
    let record = captured("book.epub", response("text/html"))?;
    selected.formats.insert(F::Html);
    let file = file_plan(&record, &selected).ok_or("selected HTML")?;
    assert_eq!(file.name, "book.html");
    Ok(())
}

#[test]
fn plain_text_preserves_an_explicit_custom_extension() -> TestResult {
    let record = captured("session.log", response("text/plain; charset=utf-8"))?;
    let mut selected = settings(&[F::Text]);
    let file = file_plan(&record, &selected).ok_or("TXT only")?;
    assert_eq!(
        (file.name.as_str(), file.format.as_str()),
        ("session.txt", "TXT")
    );

    selected.extra_extensions = vec![".LoG".into(), "jpg".into()];
    let file = file_plan(&record, &selected).ok_or("TXT and LOG")?;
    assert_eq!(
        (file.name.as_str(), file.format.as_str()),
        ("session.log", "LOG")
    );

    let page = captured("session.log", response("text/html"))?;
    assert!(file_plan(&page, &selected).is_none());
    selected.formats.insert(F::Jpeg);
    let photo = captured("photo.jpg", response("image/jpeg"))?;
    let file = file_plan(&photo, &selected).ok_or("JPEG and JPG")?;
    assert_eq!(
        (file.name.as_str(), file.format.as_str()),
        ("photo.jpg", "JPEG")
    );
    Ok(())
}

#[test]
fn custom_suffixes_and_disposition_use_a_single_safe_component() -> TestResult {
    let mut selected = settings(&[F::Jpeg]);
    selected.extra_extensions = vec![".WaSm".into()];
    let record = captured("engine.WASM?token=x", response("application/wasm"))?;
    let plan = file_plan(&record, &selected).ok_or("custom type")?;
    assert_eq!(
        (plan.name.as_str(), plan.format.as_str()),
        ("engine.wasm", "WASM")
    );
    for (disposition, name) in [
        ("attachment; filename=../../../CON.jpg", "response.jpg"),
        ("attachment; filename=../../Lpt2.more.JPG", "response.jpg"),
        (
            "attachment; filename*=UTF-8''..%2Fphoto%20new.JPEG",
            "photo new.jpeg",
        ),
    ] {
        let fixture = ResponseFixture::new(StatusCode::OK)
            .header(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static(disposition),
            )
            .body("x", BodyLifecycle::Complete);
        let record = captured("download?token=secret", fixture)?;
        let plan = file_plan(&record, &selected).ok_or("attachment")?;
        assert_eq!(plan.name, name);
    }
    Ok(())
}

#[test]
fn manifests_and_fragments_are_not_ordinary_xml_or_mp4() -> TestResult {
    let ordinary = settings(&[F::Hls, F::Dash, F::Xml, F::Mp4, F::Text]);
    let segments = settings(&[F::Ts, F::M4s]);
    for (path, mime) in [
        ("index.MPD", "application/xml"),
        ("manifest", "application/dash+xml"),
        ("list.M3U8", "text/plain"),
        ("stream", "application/vnd.apple.mpegurl"),
    ] {
        let record = captured(path, response(mime))?;
        assert!(file_plan(&record, &ordinary).is_none());
    }
    for (path, mime, label) in [
        ("frag.M4S", "video/mp4", "M4S"),
        ("piece.m4s", "audio/mp4", "M4S"),
        ("seg", "video/mp2t", "TS"),
        ("frag.ts", "application/octet-stream", "TS"),
    ] {
        let record = captured(path, response(mime))?;
        assert!(file_plan(&record, &ordinary).is_none());
        assert_eq!(file_plan(&record, &segments).ok_or("raw")?.format, label);
    }
    Ok(())
}

#[test]
fn only_complete_successful_responses_from_allowed_hosts() -> TestResult {
    let mut selected = settings(&[F::Jpeg]);
    for fixture in [
        ResponseFixture::new(StatusCode::PARTIAL_CONTENT).body("x", BodyLifecycle::Complete),
        ResponseFixture::new(StatusCode::NOT_FOUND).body("x", BodyLifecycle::Complete),
        ResponseFixture::new(StatusCode::OK).body("x", BodyLifecycle::Interrupted),
        ResponseFixture::new(StatusCode::OK),
    ] {
        assert!(file_plan(&captured("file.jpg", fixture)?, &selected).is_none());
    }
    let builder = ExchangeBuilder::inspected_https(Method::POST, "https://cdn.test/result.jpg")?;
    let replay = builder
        .clone()
        .replay_of(RecordId::new(1))
        .respond(response("image/jpeg"))?;
    assert!(file_plan(&replay, &selected).is_none());
    let record = builder
        .respond(ResponseFixture::new(StatusCode::CREATED).body("x", BodyLifecycle::Complete))?;
    assert!(file_plan(&record, &selected).is_some());
    selected.exclude_domains.push("cdn.test".into());
    assert!(file_plan(&record, &selected).is_none());
    selected.exclude_domains.clear();
    selected.mode = DownloadMode::Off;
    assert!(file_plan(&record, &selected).is_none());
    Ok(())
}

const GZIP: &[u8] = &[
    31, 139, 8, 0, 0, 0, 0, 0, 2, 3, 203, 72, 205, 201, 201, 7, 0, 134, 166, 16, 54, 5, 0, 0, 0,
];

fn gzip_plan(bytes: &[u8]) -> TestResult<FilePlan> {
    let record = captured(
        "hello.txt",
        ResponseFixture::new(StatusCode::OK)
            .header(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"))
            .body(bytes.to_vec(), BodyLifecycle::Complete),
    )?;
    file_plan(&record, &settings(&[F::Text])).ok_or_else(|| "gzip".into())
}

#[test]
fn preview_and_store_publish_decoded_bytes_without_overwriting() -> TestResult {
    let parent = tempfile::tempdir()?;
    let directory = parent.path().join("new/downloads");
    let root = tempfile::tempdir()?;
    let storage = Storage::at(root.path(), 1, 0);
    let mut plan = gzip_plan(GZIP)?;
    let start = |plan, store| {
        FileHandle::start(plan, directory.clone(), store, Arc::new(|| ())).map_err(|_| "start")
    };
    let preview = start(gzip_plan(GZIP)?, Storage::unavailable())?;
    plan.body = body_preview_fixture(GZIP, Some(1), BodyLifecycle::Complete);
    let mut recorder = BodyRecorder::new(
        storage.store().ok_or("store")?.clone(),
        plan.id.value(),
        BodySide::Response,
    );
    recorder.observe(GZIP);
    recorder.end(BodyLifecycle::Complete);
    let disk = start(plan, storage)?;
    for worker in [preview, disk] {
        let FileOutcome::Completed(path, bytes) = worker.wait() else {
            return Err("download failed".into());
        };
        assert_eq!(bytes, 5);
        assert_eq!(fs::read(path)?, b"hello");
    }
    assert!(directory.join("hello.txt").exists());
    assert!(directory.join("hello (1).txt").exists());
    Ok(())
}

#[test]
fn errors_and_cancellation_leave_no_partial_files() -> TestResult {
    let directory = tempfile::tempdir()?;
    let storage = Storage::unavailable();
    let mut plan = gzip_plan(b"invalid gzip")?;
    let save = |plan: &FilePlan| plan.save(directory.path(), &storage, &State::default());
    assert_eq!(save(&plan), Err(FileError::Decode));
    plan.body = body_preview_fixture(GZIP, Some(1), BodyLifecycle::Complete);
    assert_eq!(save(&plan), Err(FileError::Missing));
    let (_, result) = mpsc::channel();
    let handle = FileHandle {
        state: Arc::default(),
        result,
    };
    handle.set_paused(true);
    let state = handle.state.clone();
    let path = directory.path().to_owned();
    let worker = std::thread::spawn(move || {
        gzip_plan(GZIP).is_ok_and(|plan| plan.save(&path, &storage, &state).is_err())
    });
    handle.cancel();
    assert!(worker.join().map_err(|_| "cancel")?);
    assert_eq!(handle.bytes(), 0);
    assert_eq!(directory.path().read_dir()?.count(), 0);
    Ok(())
}

#[test]
fn over_limit_preview_and_insufficient_space_are_errors() -> TestResult {
    let plan = gzip_plan(GZIP)?;
    let body = plan.body.snapshot().ok_or("preview")?;
    assert_eq!(
        PreviewBodies::copy_complete_decoded_to(&body, &plan.encodings, 4, &mut io::sink())
            .err()
            .map(|err| err.kind()),
        Some(io::ErrorKind::InvalidData)
    );
    let directory = tempfile::tempdir()?;
    assert_eq!(
        DownloadPolicy::automatic(vec![])
            .check_space(directory.path(), u64::MAX)
            .map_err(|err| write_error(&err)),
        Err(FileError::Space)
    );
    Ok(())
}

#[test]
fn each_file_checkbox_recognizes_its_mime_without_a_path_suffix() -> TestResult {
    let mut selected = settings(&[]);
    for (format, mime, ext) in [
        (F::Jpeg, "image/jpeg", "jpg"),
        (F::Png, "image/png", "png"),
        (F::Gif, "image/gif", "gif"),
        (F::WebP, "image/webp", "webp"),
        (F::Avif, "image/avif", "avif"),
        (F::Svg, "image/svg+xml", "svg"),
        (F::Bmp, "image/bmp", "bmp"),
        (F::Ico, "image/vnd.microsoft.icon", "ico"),
        (F::Html, "text/html", "html"),
        (F::Css, "text/css", "css"),
        (F::JavaScript, "application/javascript", "js"),
        (F::Json, "application/json", "json"),
        (F::Xml, "application/xml", "xml"),
        (F::Text, "text/plain", "txt"),
        (F::Csv, "text/csv", "csv"),
        (F::Pdf, "application/pdf", "pdf"),
        (F::Zip, "application/zip", "zip"),
        (F::Woff, "font/woff", "woff"),
        (F::Woff2, "font/woff2", "woff2"),
        (F::Mp4, "video/mp4", "mp4"),
        (F::WebM, "video/webm", "webm"),
        (F::Mp3, "audio/mpeg", "mp3"),
        (F::Aac, "audio/aac", "aac"),
        (F::Ts, "video/mp2t", "ts"),
        (F::M4s, "video/iso.segment", "m4s"),
    ] {
        let record = captured("asset?file=wrong.png", response(mime))?;
        assert!(file_plan(&record, &selected).is_none(), "{mime}");
        assert!(selected.formats.insert(format));
        let file = file_plan(&record, &selected).ok_or(mime)?;
        assert_eq!(file.format, format.label());
        assert_eq!(file.name, format!("asset.{ext}"));
    }
    assert_eq!(selected.formats.len(), 25);
    Ok(())
}

#[test]
fn deduplication_tracks_decoded_bytes_and_only_existing_successful_saves() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut plan = gzip_plan(GZIP)?;
    let storage = Storage::unavailable();
    let save = |file: &FilePlan| file.save(directory.path(), &storage, &State::default());
    let mut invalid = plan.clone();
    invalid.body = body_preview_fixture(b"broken", Some(6), BodyLifecycle::Complete);
    assert_eq!(save(&invalid), Err(FileError::Decode));
    let first = save(&plan).map_err(|_| "first save")?.ok_or("first file")?;
    plan.encodings.clear();
    plan.body = body_preview_fixture(b"hello", Some(5), BodyLifecycle::Complete);
    assert_eq!(save(&plan), Ok(None));
    fs::remove_file(&first)?;
    assert_eq!(save(&plan), Ok(Some(first.clone())));
    fs::write(&first, b"an external edit")?;
    assert_eq!(
        save(&plan),
        Ok(Some(directory.path().join("hello (1).txt")))
    );
    assert_eq!(fs::read(&first)?, b"an external edit");
    plan.name = "other.txt".into();
    assert_eq!(save(&plan), Ok(Some(directory.path().join("other.txt"))));
    Ok(())
}
