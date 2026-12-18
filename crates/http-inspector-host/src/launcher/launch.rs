use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{self, SyncSender};
use std::time::Duration;

use tempfile::TempDir;
use tokio::process::{Child, Command};
use tokio::sync::oneshot;

use super::{Browser, BrowserEvent, BrowserLaunchError, BrowserSession, Kind, RegisterBrowser};
use http_inspector_settings::paths;
use http_inspector_trust::{CaInfo, CaTrustStore};

pub(super) fn open(
    browser: Browser,
    proxy: SocketAddr,
    ca_directory: Option<PathBuf>,
    register: RegisterBrowser,
) -> Result<BrowserSession, std::io::Error> {
    let (sender, events) = mpsc::sync_channel(2);
    let (stop, receiver) = oneshot::channel();
    let worker = std::thread::Builder::new()
        .name("inspection-browser".to_owned())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(BrowserLaunchError::from)
                .and_then(|runtime| {
                    runtime.block_on(run(
                        &browser,
                        proxy,
                        ca_directory.as_deref(),
                        register,
                        receiver,
                        &sender,
                    ))
                });
            let _closed = sender.send(BrowserEvent::Finished(result)).is_err();
        })?;
    Ok(BrowserSession {
        events,
        stop: Some(stop),
        worker: Some(worker),
    })
}

async fn run(
    browser: &Browser,
    proxy: SocketAddr,
    ca_directory: Option<&Path>,
    register: RegisterBrowser,
    mut stop: oneshot::Receiver<()>,
    events: &SyncSender<BrowserEvent>,
) -> Result<(), BrowserLaunchError> {
    let profile = tokio::select! {
        result = prepare(browser, proxy, ca_directory) => result?,
        _ = &mut stop => return Ok(()),
    };
    let mut child = command(browser, proxy, profile.path()).spawn()?;
    let _registration = register(child.id(), proxy);
    tokio::select! {
        result = monitor(&mut child, browser.name, events) => result,
        _ = stop => {
            child.kill().await?;
            Ok(())
        }
    }
}

/// A missing package or sandbox failure should surface before the opened
/// event. The owner can cancel either phase with the same shutdown path.
async fn monitor(
    child: &mut Child,
    browser: &'static str,
    events: &SyncSender<BrowserEvent>,
) -> Result<(), BrowserLaunchError> {
    tokio::select! {
        status = child.wait() => {
            return Err(BrowserLaunchError::ExitedBeforeOpen { browser, status: status? });
        }
        () = tokio::time::sleep(Duration::from_millis(700)) => {},
    }
    let _closed = events.send(BrowserEvent::Opened).is_err();
    let status = child.wait().await?;
    if !status.success() {
        return Err(BrowserLaunchError::ExitedWithStatus { browser, status });
    }
    Ok(())
}

async fn prepare(
    browser: &Browser,
    proxy: SocketAddr,
    ca_directory: Option<&Path>,
) -> Result<TempDir, BrowserLaunchError> {
    if !crate::is_local_proxy(proxy) {
        return Err(BrowserLaunchError::InvalidProxyAddress);
    }
    let profile = profile_directory(browser.kind)?;
    if matches!(browser.kind, Kind::Firefox { .. }) {
        fs::write(profile.path().join("user.js"), firefox_preferences(proxy))?;
    }
    if let Some(directory) = ca_directory {
        let ca = CaInfo::load_or_create(directory)?;
        let store = match browser.kind {
            Kind::Firefox { .. } => CaTrustStore::for_firefox_profile(profile.path())?,
            Kind::Chrome => CaTrustStore::for_current_user()?,
        };
        store.install(&ca).await?;
    }
    Ok(profile)
}

fn profile_directory(kind: Kind) -> Result<TempDir, BrowserLaunchError> {
    let mut builder = tempfile::Builder::new();
    builder
        .prefix("http-inspector-browser-")
        .permissions(fs::Permissions::from_mode(0o700));
    if kind == (Kind::Firefox { snap: true }) {
        let home = paths::home_directory(|name| std::env::var_os(name))
            .ok_or(BrowserLaunchError::MissingSnapHome)?;
        let common = home.join("snap/firefox/common");
        fs::create_dir_all(&common)?;
        Ok(builder.tempdir_in(common)?)
    } else {
        Ok(builder.tempdir()?)
    }
}

fn firefox_preferences(proxy: SocketAddr) -> String {
    format!(
        r#"user_pref("network.proxy.type", 1);
user_pref("network.proxy.http", "{host}");
user_pref("network.proxy.http_port", {port});
user_pref("network.proxy.ssl", "{host}");
user_pref("network.proxy.ssl_port", {port});
user_pref("network.proxy.no_proxies_on", "");
user_pref("network.proxy.allow_hijacking_localhost", true);
user_pref("network.http.http3.enable", false);
user_pref("network.proxy.failover_direct", false);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.page", 0);
user_pref("browser.startup.homepage_override.mstone", "ignore");
"#,
        host = proxy.ip(),
        port = proxy.port()
    )
}

fn command(browser: &Browser, proxy: SocketAddr, profile: &Path) -> Command {
    let mut command = Command::new(&browser.executable);
    match browser.kind {
        Kind::Firefox { .. } => {
            command
                .args(["--no-remote", "--profile"])
                .arg(profile)
                .args(["--private-window", "about:blank"]);
        }
        Kind::Chrome => {
            let mut data_directory = std::ffi::OsString::from("--user-data-dir=");
            data_directory.push(profile);
            command
                .arg(data_directory)
                .arg("--incognito")
                .arg(format!("--proxy-server=http://{proxy}"))
                .args([
                    "--proxy-bypass-list=<-loopback>",
                    "--disable-quic",
                    "--no-first-run",
                    "--no-default-browser-check",
                    "about:blank",
                ]);
        }
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

#[cfg(test)]
mod tests;
