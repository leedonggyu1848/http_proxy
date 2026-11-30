use super::*;
use crate::recording::body_store::BodyRecorder;
use http_inspector_exchange::{BodyLifecycle, RecordId};

fn body(record: u64, target: &str, directory: &Path) -> SaveBody {
    SaveBody {
        record: RecordId::new(record),
        side: BodySide::Response,
        format: SaveFormat::AsReceived,
        directory: directory.to_path_buf(),
        target: target.to_owned(),
        method: "GET".to_owned(),
        status: Some(200),
        disposition: None,
        media_type: None,
        encodings: Vec::new(),
        content_range: None,
        validator: None,
    }
}

fn manifest_of(folder: &Path) -> io::Result<Value> {
    serde_json::from_slice(&std::fs::read(folder.join(MANIFEST))?).map_err(io::Error::other)
}

#[test]
fn cancelled_saves_stop_and_still_write_a_manifest() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), u64::MAX, 0)?;
    let output = tempfile::tempdir()?;
    let folder = output.path().join("bulk");
    DirBuilder::new().mode(0o700).create(&folder)?;
    let progress = BulkProgress {
        total: 1,
        done: AtomicUsize::new(0),
        bytes: AtomicU64::new(0),
        cancelled: AtomicBool::new(true),
    };
    let bodies = [body(1, "http://example.test/a", &folder)];
    let summary = store.save_all_now(&bodies, BodyLayout::Flat, &folder, &progress)?;
    assert!(summary.cancelled());
    assert_eq!(summary.saved(), 0);
    let manifest = manifest_of(&folder)?;
    assert_eq!(manifest.pointer("/cancelled"), Some(&Value::Bool(true)));
    assert_eq!(
        manifest
            .pointer("/entries")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0)
    );
    Ok(())
}

#[test]
fn missing_bodies_are_listed_as_errors() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), u64::MAX, 0)?;
    let mut recorder = BodyRecorder::new(store.clone(), 2, BodySide::Response);
    recorder.observe(b"stored");
    recorder.end(BodyLifecycle::Complete);
    let output = tempfile::tempdir()?;
    let folder = output.path().join("bulk");
    let bodies = vec![
        body(2, "http://example.test/dir/stored.bin", &folder),
        body(3, "http://example.test/missing", &folder),
    ];
    let running = store.save_all(bodies, BodyLayout::HostPath, folder.clone())?;
    let summary = loop {
        if let Some(result) = running.try_finish() {
            break result?;
        }
        thread::yield_now();
    };
    assert_eq!((summary.saved(), summary.failed()), (1, 1));
    let manifest = manifest_of(&folder)?;
    assert_eq!(
        manifest.pointer("/entries/0/file").and_then(Value::as_str),
        Some("example.test/dir/stored.bin")
    );
    assert!(
        manifest
            .pointer("/entries/1/error")
            .is_some_and(Value::is_string)
    );
    assert_eq!(
        std::fs::read(folder.join("example.test/dir/stored.bin"))?,
        b"stored"
    );
    assert!(
        store
            .save_all(Vec::new(), BodyLayout::Flat, folder)
            .is_err(),
        "an existing folder is never reused"
    );
    Ok(())
}

#[test]
fn a_body_named_like_the_manifest_gets_a_numbered_name() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), u64::MAX, 0)?;
    let mut recorder = BodyRecorder::new(store.clone(), 4, BodySide::Response);
    recorder.observe(b"{}");
    recorder.end(BodyLifecycle::Complete);
    let output = tempfile::tempdir()?;
    let folder = output.path().join("bulk");
    let bodies = vec![body(4, "http://example.test/manifest.json", &folder)];
    let running = store.save_all(bodies, BodyLayout::Flat, folder.clone())?;
    loop {
        if let Some(result) = running.try_finish() {
            result?;
            break;
        }
        thread::yield_now();
    }
    assert_eq!(std::fs::read(folder.join("manifest (1).json"))?, b"{}");
    let manifest = manifest_of(&folder)?;
    assert_eq!(
        manifest.pointer("/entries/0/file").and_then(Value::as_str),
        Some("manifest (1).json")
    );
    Ok(())
}

fn finish(running: &BulkSave) -> io::Result<BulkSummary> {
    loop {
        if let Some(result) = running.try_finish() {
            return result;
        }
        thread::yield_now();
    }
}

fn record(store: &BodyStore, id: u64, bytes: &[u8]) {
    let mut recorder = BodyRecorder::new(store.clone(), id, BodySide::Response);
    recorder.observe(bytes);
    recorder.end(BodyLifecycle::Complete);
}

#[test]
fn folders_get_numbers_when_a_file_has_their_name() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), u64::MAX, 0)?;
    record(&store, 5, b"file a");
    record(&store, 6, b"file b");
    let output = tempfile::tempdir()?;
    let folder = output.path().join("bulk");
    let bodies = vec![
        body(5, "http://example.test/a", &folder),
        body(6, "http://example.test/a/b", &folder),
    ];
    let summary = finish(&store.save_all(bodies, BodyLayout::HostPath, folder.clone())?)?;
    assert_eq!((summary.saved(), summary.failed()), (2, 0));
    assert_eq!(std::fs::read(folder.join("example.test/a"))?, b"file a");
    assert_eq!(
        std::fs::read(folder.join("example.test/a (1)/b"))?,
        b"file b"
    );
    Ok(())
}

#[test]
fn many_bodies_with_one_name_get_consecutive_numbers() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = BodyStore::with_limits(root.path(), u64::MAX, 0)?;
    let output = tempfile::tempdir()?;
    let folder = output.path().join("bulk");
    let mut bodies = Vec::new();
    for id in 10..20 {
        record(&store, id, &id.to_le_bytes());
        bodies.push(body(id, "http://example.test/same.bin", &folder));
    }
    let summary = finish(&store.save_all(bodies, BodyLayout::Flat, folder.clone())?)?;
    assert_eq!(summary.saved(), 10);
    assert_eq!(
        std::fs::read(folder.join("same.bin"))?,
        10_u64.to_le_bytes()
    );
    for number in 1..10_u64 {
        assert_eq!(
            std::fs::read(folder.join(format!("same ({number}).bin")))?,
            (10 + number).to_le_bytes()
        );
    }
    Ok(())
}
