#![forbid(unsafe_code)]

use std::process::ExitCode;

/// Both builds accept the same commands. GUI flags such as `--port`
/// leave startup to the build-specific entry point.
fn run_command() -> Option<ExitCode> {
    let args: Vec<_> = std::env::args_os().collect();
    http_inspector_cli::is_cli_invocation(&args).then(|| http_inspector_cli::run(args))
}

#[cfg(feature = "gui")]
fn main() -> Result<ExitCode, http_inspector_ui::Error> {
    if let Some(status) = run_command() {
        return Ok(status);
    }
    http_inspector_ui::run().map(|()| ExitCode::SUCCESS)
}

#[cfg(not(feature = "gui"))]
fn main() -> ExitCode {
    use std::io::Write;

    if let Some(status) = run_command() {
        return status;
    }
    let _write_failed = std::io::stderr()
        .write_all(b"This build does not include the GUI. Build with --features gui (the default), or run a command (http-proxy --help).\n")
        .is_err();
    ExitCode::from(2)
}
