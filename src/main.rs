#![forbid(unsafe_code)]

use std::process::ExitCode;

/// Runs a command when the first argument names one, such as
/// `http-proxy proxy start`; otherwise opens the desktop app.
#[cfg(feature = "gui")]
fn main() -> Result<ExitCode, http_inspector_ui::Error> {
    let args: Vec<_> = std::env::args_os().collect();
    if http_inspector_cli::is_cli_invocation(&args) {
        return Ok(http_inspector_cli::run(args));
    }
    http_inspector_ui::run().map(|()| ExitCode::SUCCESS)
}

#[cfg(not(feature = "gui"))]
fn main() -> ExitCode {
    use std::io::Write;

    let args: Vec<_> = std::env::args_os().collect();
    if http_inspector_cli::is_cli_invocation(&args) {
        return http_inspector_cli::run(args);
    }
    let _write_failed = std::io::stderr()
        .write_all(b"This build does not include the GUI. Build with --features gui (the default), or run a command (http-proxy --help).\n")
        .is_err();
    ExitCode::from(2)
}
