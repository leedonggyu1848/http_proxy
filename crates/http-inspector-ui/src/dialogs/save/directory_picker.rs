use super::{BackgroundTask, SaveControls, SaveFailure, TaskPoll};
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
    pub(crate) fn start_browse(&mut self, context: &egui::Context) {
        if !self.picker_available || self.picker.is_some() || self.pending.is_some() {
            return;
        }
        let start = self.directory().ok().or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        });
        self.picker = Some(BackgroundTask::start(
            "pick-save-directory",
            context,
            move || {
                let dialog = rfd::FileDialog::new();
                let dialog = if let Some(path) = start {
                    dialog.set_directory(path)
                } else {
                    dialog
                };
                Ok(dialog.pick_folder())
            },
        ));
    }

    pub(super) fn finish_browse(&mut self, result: io::Result<Option<PathBuf>>) {
        match result {
            Ok(Some(path)) => self.set_directory(path.display().to_string()),
            Ok(None) => {}
            Err(error) => self.status = Some(Err(SaveFailure::from_io(error))),
        }
    }

    pub(super) fn poll_browse(&mut self) {
        let Some(task) = &self.picker else { return };
        match task.poll() {
            TaskPoll::Pending => return,
            TaskPoll::Ready(result) => self.finish_browse(result),
            TaskPoll::Disconnected => self.status = Some(Err(SaveFailure::PickerStopped)),
        }
        self.picker = None;
    }
}
