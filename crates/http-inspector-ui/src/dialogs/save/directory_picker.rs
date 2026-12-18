use super::{BackgroundTask, BrowseResult, BrowseSource, SaveControls, SaveFailure, TaskPoll};
use eframe::egui;
use std::io;
use std::path::PathBuf;

#[cfg(not(target_os = "linux"))]
pub(super) const fn available() -> bool {
    true
}

#[cfg(target_os = "linux")]
pub(super) fn available() -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    linux_available(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
        std::env::var_os("PATH").as_deref(),
        std::path::Path::exists,
        |path| {
            path.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        },
    )
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn linux_available(
    address: Option<&std::ffi::OsStr>,
    runtime: Option<&std::ffi::OsStr>,
    search_path: Option<&std::ffi::OsStr>,
    bus_exists: impl Fn(&std::path::Path) -> bool,
    executable: impl Fn(&std::path::Path) -> bool,
) -> bool {
    address.is_some_and(|value| !value.is_empty())
        || runtime
            .filter(|value| !value.is_empty())
            .is_some_and(|path| bus_exists(&PathBuf::from(path).join("bus")))
        || search_path.is_some_and(|paths| {
            std::env::split_paths(paths).any(|path| executable(&path.join("zenity")))
        })
}

impl SaveControls {
    pub(crate) fn start_browse(
        &mut self,
        context: &egui::Context,
        frame: &eframe::Frame,
        source: BrowseSource,
    ) -> bool {
        self.start_browse_at(context, frame, source, self.directory().ok())
    }

    pub(crate) fn start_browse_at(
        &mut self,
        context: &egui::Context,
        frame: &eframe::Frame,
        source: BrowseSource,
        initial: Option<PathBuf>,
    ) -> bool {
        if !self.picker_available || self.picker.is_some() || self.pending.is_some() {
            return false;
        }
        let start = initial.or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        });
        #[cfg(target_os = "macos")]
        let picker = start_picker(context, frame, start);
        #[cfg(not(target_os = "macos"))]
        let picker = Some(start_picker(context, start));
        #[cfg(not(target_os = "macos"))]
        let _ = frame;

        if let Some(picker) = picker {
            self.picker = Some(picker);
            self.picker_source = source;
            true
        } else {
            self.set_status(Err(SaveFailure::PickerStopped));
            false
        }
    }

    pub(super) fn finish_browse(
        &mut self,
        source: BrowseSource,
        result: io::Result<Option<PathBuf>>,
    ) -> Option<PathBuf> {
        match result {
            Ok(Some(path)) => {
                if source == BrowseSource::SaveDirectory {
                    self.set_directory(path.display().to_string());
                }
                Some(path)
            }
            Ok(None) => None,
            Err(error) => {
                self.set_status(Err(SaveFailure::from_io(error)));
                None
            }
        }
    }

    pub(super) fn poll_browse(&mut self) -> Option<BrowseResult> {
        let task = self.picker.as_ref()?;
        let selected = match task.poll() {
            TaskPoll::Pending => return None,
            TaskPoll::Ready(result) => self.finish_browse(self.picker_source, result),
            TaskPoll::Disconnected => {
                self.set_status(Err(SaveFailure::PickerStopped));
                None
            }
        };
        self.picker = None;
        Some(BrowseResult {
            source: self.picker_source,
            directory: selected,
        })
    }
}

#[cfg(target_os = "macos")]
fn start_picker(
    context: &egui::Context,
    frame: &eframe::Frame,
    start: Option<PathBuf>,
) -> Option<BackgroundTask<Option<PathBuf>>> {
    use raw_window_handle::HasWindowHandle as _;

    frame.window_handle().ok()?;
    let mut dialog = rfd::AsyncFileDialog::new().set_parent(frame);
    if let Some(path) = start {
        dialog = dialog.set_directory(path);
    }

    // rfd resolves the AppKit parent and opens the sheet when it creates the future.
    let selection = dialog.pick_folder();
    Some(BackgroundTask::start(
        "pick-save-directory",
        context,
        move || Ok(pollster::block_on(selection).map(|folder| folder.path().to_path_buf())),
    ))
}

#[cfg(not(target_os = "macos"))]
fn start_picker(
    context: &egui::Context,
    start: Option<PathBuf>,
) -> BackgroundTask<Option<PathBuf>> {
    BackgroundTask::start("pick-save-directory", context, move || {
        let mut dialog = rfd::FileDialog::new();
        if let Some(path) = start {
            dialog = dialog.set_directory(path);
        }
        Ok(dialog.pick_folder())
    })
}
