use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use http_inspector_trust::CaTrustStatus;

type LaunchResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct DropCounter(Arc<AtomicUsize>);

impl Drop for DropCounter {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn firefox(executable: PathBuf) -> Browser {
    Browser {
        name: "Test Firefox",
        executable,
        kind: Kind::Firefox { snap: false },
    }
}

#[tokio::test]
async fn firefox_profile_trusts_only_public_ca_and_is_removed() -> LaunchResult<()> {
    let directory = tempfile::tempdir()?;
    let ca_directory = directory.path().join("ca");
    let browser = firefox(PathBuf::from("/unused"));
    let proxy = "127.0.0.1:18765".parse()?;
    let profile = prepare(&browser, proxy, Some(&ca_directory)).await?;
    let path = profile.path().to_owned();
    let ca = CaInfo::load_or_create(&ca_directory)?;
    assert_eq!(
        CaTrustStore::for_firefox_profile(&path)?
            .status(&ca)
            .await?,
        CaTrustStatus::Trusted
    );
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o700);
    assert!(!path.join("ca-identity.pem").exists());
    let prefs = fs::read_to_string(path.join("user.js"))?;
    assert!(prefs.contains("network.proxy.http_port\", 18765"));
    assert!(prefs.contains("network.proxy.ssl_port\", 18765"));
    assert!(prefs.contains("network.proxy.allow_hijacking_localhost\", true"));
    drop(profile);
    assert!(!path.exists());
    assert!(ca.certificate_path().exists());
    Ok(())
}

async fn next_event(session: &mut BrowserSession) -> LaunchResult<BrowserEvent> {
    Ok(tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(event) = session.try_receive() {
                break event;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?)
}

#[tokio::test]
async fn private_launch_owns_process_and_profile_until_closed() -> LaunchResult<()> {
    let directory = tempfile::tempdir()?;
    let executable = directory.path().join("test browser");
    fs::write(
        &executable,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\nprintf '%s' \"$$\" > \"$0.pid\"\nexec sleep 60\n",
    )?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
    let browser = firefox(executable.clone());
    let proxy = "127.0.0.1:18765".parse()?;
    let (registered, registrations) = mpsc::channel();
    let drops = Arc::new(AtomicUsize::new(0));
    let guard_drops = Arc::clone(&drops);
    let mut session = browser.open(
        proxy,
        None,
        Box::new(move |pid, address| {
            let _received = registered.send((pid, address)).is_ok();
            Some(Box::new(DropCounter(guard_drops)))
        }),
    )?;
    assert!(matches!(
        next_event(&mut session).await?,
        BrowserEvent::Opened
    ));
    let pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(pid) = fs::read_to_string(executable.with_extension("pid"))
                && !pid.is_empty()
            {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    let args = fs::read_to_string(executable.with_extension("args"))?;
    let mut args = args.lines();
    assert_eq!(args.next(), Some("--no-remote"));
    assert_eq!(args.next(), Some("--profile"));
    let profile = PathBuf::from(args.next().ok_or("profile missing")?);
    assert_eq!(
        args.collect::<Vec<_>>(),
        ["--private-window", "about:blank"]
    );
    assert!(profile.join("user.js").exists());
    assert!(
        std::process::Command::new("kill")
            .args(["-0", &pid])
            .status()?
            .success()
    );
    assert_eq!(registrations.try_recv()?, (Some(pid.parse()?), proxy));
    assert!(registrations.try_recv().is_err());
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(session);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert!(
        !std::process::Command::new("kill")
            .args(["-0", &pid])
            .status()?
            .success()
    );
    assert!(!profile.exists());
    Ok(())
}

#[tokio::test]
async fn startup_failure_is_reported_instead_of_opened() -> LaunchResult<()> {
    let browser = firefox(PathBuf::from("false"));
    let proxy = "127.0.0.1:18765".parse()?;
    let (registered, registrations) = mpsc::channel();
    let drops = Arc::new(AtomicUsize::new(0));
    let guard_drops = Arc::clone(&drops);
    let mut session = browser.open(
        proxy,
        None,
        Box::new(move |pid, address| {
            let _received = registered.send((pid, address)).is_ok();
            Some(Box::new(DropCounter(guard_drops)))
        }),
    )?;
    assert!(matches!(
        next_event(&mut session).await?,
        BrowserEvent::Finished(Err(BrowserLaunchError::ExitedBeforeOpen { .. }))
    ));
    assert!(registrations.try_recv()?.0.is_some());
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    drop(session);
    let called = Arc::new(AtomicUsize::new(0));
    let hook_called = Arc::clone(&called);
    let mut session = browser.open(
        "192.0.2.1:8080".parse()?,
        None,
        Box::new(move |_, _| {
            hook_called.fetch_add(1, Ordering::SeqCst);
            None
        }),
    )?;
    assert!(matches!(
        next_event(&mut session).await?,
        BrowserEvent::Finished(Err(BrowserLaunchError::InvalidProxyAddress))
    ));
    assert_eq!(called.load(Ordering::SeqCst), 0);
    assert!(
        prepare(&browser, "192.0.2.1:8080".parse()?, None)
            .await
            .is_err()
    );
    assert!(
        prepare(&browser, "127.0.0.1:0".parse()?, None)
            .await
            .is_err()
    );
    Ok(())
}

#[test]
fn chrome_preserves_profile_path_and_enables_private_proxy() {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStringExt;
    let profile = PathBuf::from(OsString::from_vec(b"/tmp/inspection \xff".to_vec()));
    let browser = Browser {
        name: "Chrome",
        executable: PathBuf::from("/unused"),
        kind: Kind::Chrome,
    };
    let proxy = SocketAddr::from(([127, 0, 0, 1], 8080));
    let command = command(&browser, proxy, &profile);
    let args: Vec<_> = command.as_std().get_args().collect();
    let mut expected = OsString::from("--user-data-dir=");
    expected.push(&profile);
    assert_eq!(args.first().copied(), Some(expected.as_os_str()));
    for flag in [
        "--incognito",
        "--proxy-server=http://127.0.0.1:8080",
        "--proxy-bypass-list=<-loopback>",
        "--disable-quic",
    ] {
        assert!(args.contains(&OsStr::new(flag)));
    }
}
