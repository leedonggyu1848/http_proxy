//! Host integrations used by the desktop UI.
//!
//! The terminal and browser workers belong to this layer. The UI only
//! borrows screen data or receives progress values during its frame poll.

use std::io;
use std::net::SocketAddr;
use std::path::Path;

use http_inspector_exchange::ProcessIdentity;
use http_inspector_host::launcher::BrowserSession;
use http_inspector_host::terminal::TerminalSession;

use crate::Wake;

pub use http_inspector_core::process::ProcessStatus;
pub use http_inspector_host::launcher::{Browser, BrowserEvent, BrowserLaunchError};
pub use http_inspector_host::shell;
pub use http_inspector_host::terminal::{
    Cell, Color, Screen, ShellTarget, TerminalError, TerminalSize,
};

/// The proxy and optional CA directory used by a new inspection shell.
#[must_use]
pub fn shell_target(proxy: SocketAddr, ca_directory: Option<&Path>) -> ShellTarget {
    ShellTarget::new(proxy, ca_directory)
}

/// An inspection shell. Dropping it reaps the child and removes its CA bundle.
pub struct Terminal {
    session: TerminalSession,
}

impl Terminal {
    pub fn start(
        target: ShellTarget,
        size: TerminalSize,
        wake: Wake,
    ) -> Result<Self, TerminalError> {
        Ok(Self {
            session: TerminalSession::start(target, size, move || wake())?,
        })
    }

    #[must_use]
    pub fn program(&self) -> &Path {
        self.session.program()
    }

    #[must_use]
    pub const fn target(&self) -> &ShellTarget {
        self.session.target()
    }

    #[must_use]
    pub const fn size(&self) -> TerminalSize {
        self.session.size()
    }

    pub fn resize(&mut self, size: TerminalSize) -> Result<(), TerminalError> {
        self.session.resize(size)
    }

    pub fn with_screen<R>(&self, read: impl FnOnce(&Screen) -> R) -> R {
        self.session.with_screen(read)
    }

    pub fn write(&self, bytes: &[u8]) {
        self.session.write(bytes);
    }

    pub fn scroll(&self, lines: isize) {
        self.session.scroll(lines);
    }

    pub fn scroll_to_bottom(&self) {
        self.session.scroll_to_bottom();
    }

    #[must_use]
    pub fn exited(&mut self) -> bool {
        self.session.exited()
    }
}

pub struct BrowserLauncher;

impl BrowserLauncher {
    #[must_use]
    pub fn installed() -> Vec<Browser> {
        Browser::installed()
    }

    pub fn launch(
        browser: &Browser,
        proxy: SocketAddr,
        ca_directory: Option<&Path>,
    ) -> Result<BrowserRun, io::Error> {
        Ok(BrowserRun {
            session: browser.open(
                proxy,
                ca_directory.map(Path::to_path_buf),
                Box::new(|pid, proxy| {
                    http_inspector_core::process::register_browser(pid, proxy)
                        .map(|registration| Box::new(registration) as Box<dyn Send>)
                }),
            )?,
        })
    }
}

/// A private browser profile. Dropping it closes the browser and cleans up.
pub struct BrowserRun {
    session: BrowserSession,
}

impl BrowserRun {
    #[must_use]
    pub fn try_receive(&mut self) -> Option<BrowserEvent> {
        self.session.try_receive()
    }
}

#[cfg(target_os = "linux")]
#[must_use]
pub fn process_status(identity: ProcessIdentity) -> ProcessStatus {
    http_inspector_core::process::process_status(identity)
}

#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn process_status(identity: ProcessIdentity) -> ProcessStatus {
    http_inspector_core::process::process_status(identity)
}

/// Opens a published MP4 or its directory with the desktop's default handler.
///
/// The caller runs this on a background thread. Pass the local output path
/// returned by the download worker, never the manifest URL.
pub fn open_download(path: &Path, folder: bool) -> io::Result<()> {
    use std::process::{Command, Stdio};

    validate_download_path(path, folder)?;
    let opener = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    let status = Command::new(opener)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("could not open the download"))
    }
}

fn validate_download_path(path: &Path, folder: bool) -> io::Result<()> {
    let valid = path.is_absolute()
        && if folder {
            path.is_dir()
        } else {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
                && path.symlink_metadata()?.is_file()
        };
    if valid {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid download path",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_output_files_and_folders_can_be_opened() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let movie = folder.path().join("test video.mp4");
        std::fs::write(&movie, [])?;
        validate_download_path(folder.path(), true)?;
        validate_download_path(&movie, false)?;
        assert!(validate_download_path(&movie, true).is_err());
        assert!(validate_download_path(folder.path(), false).is_err());
        for invalid in [
            "https://example.org/file.mp4",
            "video.mp4",
            "/tmp/app.desktop",
        ] {
            assert!(validate_download_path(Path::new(invalid), false).is_err());
        }
        #[cfg(unix)]
        {
            let link = folder.path().join("replaced.mp4");
            std::os::unix::fs::symlink(movie, &link)?;
            assert!(validate_download_path(&link, false).is_err());
        }
        Ok(())
    }
}
