use super::*;

#[test]
fn accepts_only_private_paths_of_the_current_user() {
    assert_eq!(check_private(1000, 0o140_600, 1000), Ok(()));
    assert_eq!(check_private(1000, 0o040_700, 1000), Ok(()));
    assert_eq!(
        check_private(0, 0o140_600, 1000),
        Err("belongs to another user")
    );
    assert_eq!(
        check_private(1000, 0o140_660, 1000),
        Err("is accessible to other users")
    );
    assert_eq!(
        check_private(1000, 0o040_755, 1000),
        Err("is accessible to other users")
    );
}

#[test]
fn prefers_an_absolute_runtime_directory() {
    let located = ControlPath::locate(|_| Some("/run/user/1000".into()));
    assert_eq!(
        located.socket(),
        Path::new("/run/user/1000/http-inspector/control.sock")
    );
    let relative = ControlPath::locate(|_| Some("relative".into()));
    assert!(relative.socket().starts_with(std::env::temp_dir()));
}

#[test]
fn creates_a_private_directory_and_socket() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let control = ControlPath::in_directory(root.path().join("control"));
    let first = control.bind()?;
    let directory = fs::metadata(root.path().join("control"))?;
    assert_eq!(directory.mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(control.socket())?.mode() & 0o777, 0o600);
    let _client = control.connect()?;
    // A live daemon keeps its path.
    let second = control.bind().err().map(|error| error.code);
    assert_eq!(second, Some(ErrorCode::DaemonAlreadyRunning));
    assert!(control.socket().exists());

    // Closing removes the path before the listener goes away, so a new
    // daemon can bind and nothing of the old one removes its socket.
    control.close(first);
    assert!(!control.socket().exists());
    let replacement = control.bind()?;
    let _client = control.connect()?;

    // A daemon that died without closing leaves a stale socket, which
    // the next bind replaces.
    drop(replacement.listener);
    assert!(control.socket().exists());
    let after_crash = control.bind()?;
    let _client = control.connect()?;
    control.close(after_crash);
    Ok(())
}

/// The control socket is never visible with a mode other than 0600,
/// even for an instant while a daemon starts.
#[test]
fn the_socket_appears_only_with_mode_0600() -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let root = tempfile::tempdir()?;
    let control = ControlPath::in_directory(root.path().join("control"));
    control.prepare_directory()?;
    let done = Arc::new(AtomicBool::new(false));
    let watcher = {
        let socket = control.socket().to_path_buf();
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            let mut seen = 0_u64;
            let mut wrong = std::collections::BTreeSet::new();
            while !done.load(Ordering::Acquire) {
                if let Ok(metadata) = fs::symlink_metadata(&socket) {
                    seen += 1;
                    let mode = metadata.mode() & 0o777;
                    if mode != 0o600 {
                        wrong.insert(mode);
                    }
                }
            }
            (seen, wrong)
        })
    };
    for _ in 0..300 {
        let bound = control.bind()?;
        control.close(bound);
    }
    done.store(true, Ordering::Release);
    let (seen, wrong) = watcher.join().map_err(|_| "watcher panicked")?;
    assert!(seen > 0, "the watcher never saw the socket");
    assert!(
        wrong.is_empty(),
        "the socket was visible with modes {wrong:?} (decimal)"
    );
    assert!(!root.path().join("control").join(PENDING_NAME).exists());
    Ok(())
}

#[test]
fn a_leftover_pending_socket_is_replaced() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let control = ControlPath::in_directory(root.path().join("control"));
    control.prepare_directory()?;
    let leftover = root.path().join("control").join(PENDING_NAME);
    drop(UnixListener::bind(&leftover)?);
    let bound = control.bind()?;
    let _client = control.connect()?;
    assert!(!leftover.exists());
    control.close(bound);
    Ok(())
}

#[test]
fn refuses_a_shared_directory() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let shared = root.path().join("control");
    fs::create_dir(&shared)?;
    fs::set_permissions(&shared, Permissions::from_mode(0o777))?;
    let control = ControlPath::in_directory(shared);
    let error = control.bind().err().ok_or("bind must fail")?;
    assert_eq!(error.code, ErrorCode::InsecureControlPath);
    Ok(())
}
