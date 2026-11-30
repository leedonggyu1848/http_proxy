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
