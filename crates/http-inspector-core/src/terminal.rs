//! An interactive inspection shell in a pseudo-terminal, for a terminal
//! pane drawn by the desktop app.
//!
//! The shell is a child of this process with the proxy and CA variables of
//! [`ShellEnvironment`] applied. A reader thread feeds its output to a
//! [`vt100`] screen that the pane draws; input is written by a writer
//! thread so a shell that stops reading never blocks the caller. Dropping a
//! [`TerminalSession`] hangs up and reaps the shell, then removes the CA
//! bundle.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::https::{CaInfo, HttpsSetupError};
use crate::shell::{self, Change, NoProxy, ShellEnvironment, ShellEnvironmentError};

pub use vt100::{Cell, Color, Screen};

/// Lines kept above the visible screen.
const SCROLLBACK_LINES: usize = 5_000;
/// The terminal type announced to programs; [`vt100`] follows xterm.
const TERM: &str = "xterm-256color";
/// Bytes read from the shell at a time.
const READ_CHUNK: usize = 8 * 1024;

/// Visible rows and columns of the terminal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalSize {
    rows: NonZeroU16,
    cols: NonZeroU16,
}

impl TerminalSize {
    /// A size of at least one row and one column.
    #[must_use]
    pub fn new(rows: u16, cols: u16) -> Self {
        Self {
            rows: NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN),
            cols: NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN),
        }
    }

    #[must_use]
    pub const fn rows(self) -> u16 {
        self.rows.get()
    }

    #[must_use]
    pub const fn cols(self) -> u16 {
        self.cols.get()
    }

    const fn pty(self) -> PtySize {
        PtySize {
            rows: self.rows.get(),
            cols: self.cols.get(),
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

/// The proxy a shell is started for and, while HTTPS is decrypted, the
/// directory of the CA it trusts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellTarget {
    proxy: SocketAddr,
    ca_directory: Option<PathBuf>,
}

impl ShellTarget {
    #[must_use]
    pub fn new(proxy: SocketAddr, ca_directory: Option<&Path>) -> Self {
        Self {
            proxy,
            ca_directory: ca_directory.map(Path::to_path_buf),
        }
    }

    /// The variables for this target. With a CA directory the public
    /// certificate is read and a temporary bundle is written.
    fn environment(&self) -> Result<ShellEnvironment, TerminalError> {
        let environment = ShellEnvironment::new(self.proxy, NoProxy::Clear)?;
        let Some(directory) = &self.ca_directory else {
            return Ok(environment);
        };
        let ca = CaInfo::load_public(directory)?;
        let parent = shell::private_parent(|name| std::env::var_os(name));
        Ok(environment.with_temporary_bundle(&ca, &parent)?)
    }
}

/// Reason a shell did not start or a resize failed.
#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    #[error(transparent)]
    Environment(#[from] ShellEnvironmentError),
    #[error(transparent)]
    Ca(#[from] HttpsSetupError),
    /// The pseudo-terminal could not be opened, resized, or spawned into.
    #[error("{0}")]
    Pty(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl TerminalError {
    fn pty(error: &impl std::fmt::Display) -> Self {
        Self::Pty(error.to_string())
    }
}

/// A running shell and the screen its output is drawn on.
pub struct TerminalSession {
    program: PathBuf,
    target: ShellTarget,
    pty: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    input: Sender<Vec<u8>>,
    screen: Arc<Mutex<vt100::Parser>>,
    size: TerminalSize,
    /// Owns the CA bundle; dropped after the shell is reaped.
    _environment: ShellEnvironment,
}

impl TerminalSession {
    /// Starts the user's `$SHELL` (or `/bin/sh`) for `target`. `wake` is
    /// called from the reader thread whenever output arrives.
    pub fn start(
        target: ShellTarget,
        size: TerminalSize,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, TerminalError> {
        Self::start_program(&default_shell(), target, size, wake)
    }

    /// Starts `program` with no arguments in a new pseudo-terminal.
    fn start_program(
        program: &OsStr,
        target: ShellTarget,
        size: TerminalSize,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, TerminalError> {
        let environment = target.environment()?;
        let pair = native_pty_system()
            .openpty(size.pty())
            .map_err(|error| TerminalError::pty(&error))?;
        let child = pair
            .slave
            .spawn_command(command(program, &environment))
            .map_err(|error| TerminalError::pty(&error))?;
        // The shell holds the only slave descriptor now, so reads end when
        // it and its children exit.
        drop(pair.slave);
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|error| TerminalError::pty(&error))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|error| TerminalError::pty(&error))?;
        let screen = Arc::new(Mutex::new(vt100::Parser::new(
            size.rows,
            size.cols,
            SCROLLBACK_LINES,
        )));
        spawn_reader(reader, Arc::clone(&screen), wake)?;
        let input = spawn_writer(writer)?;
        Ok(Self {
            program: PathBuf::from(program),
            target,
            pty: pair.master,
            child,
            input,
            screen,
            size,
            _environment: environment,
        })
    }

    /// The shell's executable.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The target the shell's variables name.
    #[must_use]
    pub const fn target(&self) -> &ShellTarget {
        &self.target
    }

    /// Sends `bytes` to the shell as typed input.
    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            // A closed writer means the shell exited; `exited` reports it.
            let _closed = self.input.send(bytes.to_vec()).is_err();
        }
    }

    /// The current size.
    #[must_use]
    pub const fn size(&self) -> TerminalSize {
        self.size
    }

    /// Resizes the screen and the pseudo-terminal, which signals the
    /// foreground program with `SIGWINCH`.
    pub fn resize(&mut self, size: TerminalSize) -> Result<(), TerminalError> {
        if size == self.size {
            return Ok(());
        }
        self.lock_screen().set_size(size.rows, size.cols);
        self.pty
            .resize(size.pty())
            .map_err(|error| TerminalError::pty(&error))?;
        self.size = size;
        Ok(())
    }

    /// Runs `read` with the screen as currently drawn.
    pub fn with_screen<R>(&self, read: impl FnOnce(&Screen) -> R) -> R {
        read(self.lock_screen().screen())
    }

    /// Moves the view `lines` into the scrollback (positive) or back
    /// toward the live screen (negative).
    pub fn scroll(&self, lines: isize) {
        let mut parser = self.lock_screen();
        let offset = parser.screen().scrollback().saturating_add_signed(lines);
        parser.screen_mut().set_scrollback(offset);
        drop(parser);
    }

    /// Shows the live screen again.
    pub fn scroll_to_bottom(&self) {
        self.lock_screen().screen_mut().set_scrollback(0);
    }

    /// Whether the shell has exited.
    pub fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// The shell's process ID while it runs.
    #[must_use]
    pub fn process_id(&self) -> Option<u32> {
        self.child.process_id()
    }

    fn lock_screen(&self) -> MutexGuard<'_, vt100::Parser> {
        self.screen.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        // `kill` hangs up first and kills after a short grace period; it
        // fails only when the shell has already exited.
        let _exited = self.child.kill().is_err();
        let _reaped = self.child.wait().is_ok();
    }
}

/// `$SHELL` when it is an absolute path, otherwise `/bin/sh`.
fn default_shell() -> OsString {
    std::env::var_os("SHELL")
        .filter(|shell| Path::new(shell).is_absolute())
        .unwrap_or_else(|| OsString::from("/bin/sh"))
}

/// The command for `program` with the inspection variables, in the home
/// directory like a new terminal window.
fn command(program: &OsStr, environment: &ShellEnvironment) -> CommandBuilder {
    let mut command = CommandBuilder::new(program);
    command.env("TERM", TERM);
    for change in environment.changes() {
        match change {
            Change::Set(name, value) => command.env(name, value),
            Change::Remove(name) => command.env_remove(name),
        }
    }
    if let Some(home) = std::env::var_os("HOME").filter(|home| Path::new(home).is_dir()) {
        command.cwd(home);
    }
    command
}

fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    screen: Arc<Mutex<vt100::Parser>>,
    wake: impl Fn() + Send + 'static,
) -> io::Result<()> {
    std::thread::Builder::new()
        .name("terminal-reader".to_owned())
        .spawn(move || {
            let mut buffer = vec![0; READ_CHUNK];
            // Reads fail with EIO once every slave descriptor is closed.
            while let Ok(read) = reader.read(&mut buffer) {
                let Some(bytes) = buffer.get(..read).filter(|bytes| !bytes.is_empty()) else {
                    break;
                };
                screen
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .process(bytes);
                wake();
            }
            wake();
        })?;
    Ok(())
}

fn spawn_writer(mut writer: Box<dyn Write + Send>) -> io::Result<Sender<Vec<u8>>> {
    let (sender, receiver) = mpsc::channel::<Vec<u8>>();
    std::thread::Builder::new()
        .name("terminal-writer".to_owned())
        .spawn(move || {
            for bytes in receiver {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        })?;
    Ok(sender)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const PROXY: &str = "127.0.0.1:18080";
    const TIMEOUT: Duration = Duration::from_secs(10);

    /// A `/bin/sh` session and the wake-ups its reader sends.
    struct Shell {
        session: TerminalSession,
        woken: Receiver<()>,
    }

    impl Shell {
        fn start(target: ShellTarget, size: TerminalSize) -> Result<Self, TerminalError> {
            let (wake, woken) = mpsc::channel();
            let session =
                TerminalSession::start_program(OsStr::new("/bin/sh"), target, size, move || {
                    let _closed = wake.send(()).is_err();
                })?;
            Ok(Self { session, woken })
        }

        /// Waits for output until `done` holds.
        fn wait(&mut self, mut done: impl FnMut(&mut TerminalSession) -> bool) -> TestResult {
            let deadline = Instant::now() + TIMEOUT;
            while !done(&mut self.session) {
                let remaining = deadline.saturating_duration_since(Instant::now());
                match self.woken.recv_timeout(remaining) {
                    Ok(()) | Err(RecvTimeoutError::Disconnected) if !remaining.is_zero() => {}
                    _ => return Err("timed out".into()),
                }
            }
            Ok(())
        }

        /// Waits until the screen shows `text`.
        fn wait_for(&mut self, text: &str) -> TestResult {
            self.wait(|session| session.with_screen(Screen::contents).contains(text))
                .map_err(|_| {
                    let contents = self.session.with_screen(Screen::contents);
                    format!("{text:?} not shown; screen:\n{contents}").into()
                })
        }
    }

    fn target() -> Result<ShellTarget, Box<dyn std::error::Error>> {
        Ok(ShellTarget::new(PROXY.parse()?, None))
    }

    fn running(pid: u32) -> io::Result<bool> {
        Ok(std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()?
            .success())
    }

    #[test]
    fn size_is_at_least_one_cell() {
        let size = TerminalSize::new(0, 0);
        assert_eq!((size.rows(), size.cols()), (1, 1));
    }

    #[test]
    fn shell_echoes_output_with_the_proxy_variables() -> TestResult {
        let mut shell = Shell::start(target()?, TerminalSize::new(24, 80))?;
        assert_eq!(shell.session.program(), Path::new("/bin/sh"));
        shell
            .session
            .write(b"echo \"out:$http_proxy:${NO_PROXY-unset}:$TERM\"\n");
        shell.wait_for(&format!("out:http://{PROXY}:unset:xterm-256color"))
    }

    #[test]
    fn resize_reaches_the_shell() -> TestResult {
        let mut shell = Shell::start(target()?, TerminalSize::new(24, 80))?;
        let size = TerminalSize::new(30, 100);
        shell.session.resize(size)?;
        assert_eq!(shell.session.size(), size);
        assert_eq!(
            shell.session.with_screen(Screen::size),
            (size.rows, size.cols)
        );
        shell.session.write(b"echo \"rows=$(stty size)\"\n");
        shell.wait_for("rows=30 100")
    }

    #[test]
    fn interrupt_stops_the_running_command() -> TestResult {
        let mut shell = Shell::start(target()?, TerminalSize::new(24, 80))?;
        // The arithmetic keeps the typed line from matching the output.
        // The child prints the marker and then becomes `sleep`, so once
        // it is shown the interrupt cannot reach the shell between the
        // two commands. `&&` prints only if sleep was not interrupted:
        // after `;` some shells (macOS /bin/sh) run the rest anyway.
        shell
            .session
            .write(b"/bin/sh -c 'echo ready$((40+2)); exec sleep 30' && echo slept\n");
        shell.wait_for("ready42")?;
        let started = Instant::now();
        shell.session.write(&[0x03]);
        shell.wait_for("^C")?;
        shell.session.write(b"echo after$((1+1))\n");
        shell.wait_for("after2")?;
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            !shell
                .session
                .with_screen(Screen::contents)
                .contains("\nslept")
        );
        Ok(())
    }

    #[test]
    fn exit_is_reported() -> TestResult {
        let mut shell = Shell::start(target()?, TerminalSize::new(24, 80))?;
        shell.session.write(b"exit 0\n");
        shell.wait(TerminalSession::exited)
    }

    #[test]
    fn drop_ends_the_shell_and_removes_the_bundle() -> TestResult {
        let root = tempfile::tempdir()?;
        let ca_directory = root.path().join("ca");
        CaInfo::load_or_create(&ca_directory)?;
        let mut shell = Shell::start(
            ShellTarget::new(PROXY.parse()?, Some(&ca_directory)),
            TerminalSize::new(24, 200),
        )?;
        let pid = shell.session.process_id().ok_or("no pid")?;
        shell.session.write(b"echo \"bundle=$SSL_CERT_FILE=\"\n");
        shell.wait_for("bundle=/")?;
        let contents = shell.session.with_screen(Screen::contents);
        // Typed input may be echoed before the prompt: find the value.
        let bundle = contents
            .split("bundle=/")
            .nth(1)
            .and_then(|rest| rest.split('=').next())
            .map(|path| PathBuf::from(format!("/{path}")))
            .ok_or_else(|| format!("no bundle line: {contents:?}"))?;
        assert!(bundle.is_file());
        assert!(running(pid)?);
        drop(shell);
        assert!(!running(pid)?);
        assert!(!bundle.exists());
        Ok(())
    }

    #[test]
    fn missing_ca_is_an_error() -> TestResult {
        let root = tempfile::tempdir()?;
        let result = Shell::start(
            ShellTarget::new(PROXY.parse()?, Some(root.path())),
            TerminalSize::new(24, 80),
        );
        assert!(matches!(result, Err(TerminalError::Ca(_))));
        Ok(())
    }
}
