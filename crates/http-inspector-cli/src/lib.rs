//! Command line interface for HTTP Inspector.
//!
//! `http-proxy <command>` talks to a headless daemon that owns the proxy and
//! the captured records. The daemon listens on a Unix domain socket that
//! only the current user can open; no TCP control port exists. Commands
//! print text for people or, with `--json`, versioned JSON documents for
//! scripts and agents. Display rules come from the same crates as the
//! desktop app, so both show the same bodies and select the same records.
//!
//! This crate has no `eframe`/`egui` dependency and needs no display.

#![forbid(unsafe_code)]

#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod args;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod body;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod client;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod control;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod daemon;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod endpoints;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod error;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod local;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod output;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod protocol;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod schema;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod shell;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod start;
#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items of a private module; `pub` would trip `unreachable_pub`"
)]
mod view;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser as _;

use args::{CaCommand, Cli, Command, LogCommand, ProxyCommand};
use control::ControlPath;
use error::{CliError, ErrorCode};
use output::{Kind, Output};
use protocol::{CAPABILITY_EXPORT_REDACT_QUERY, Request};

/// First arguments that select the command line instead of the desktop app.
const COMMANDS: [&str; 14] = [
    "proxy",
    "records",
    "log",
    "ca",
    "shell",
    "exec",
    "schema",
    "help",
    "__daemon",
    "--help",
    "-h",
    "--version",
    "-V",
    "--json",
];

/// Reports whether `args` (including the program name) run a command
/// instead of opening the desktop app. The app keeps its own `--port` option.
#[must_use]
pub fn is_cli_invocation(args: &[OsString]) -> bool {
    args.get(1)
        .and_then(|arg| arg.to_str())
        .is_some_and(|arg| COMMANDS.contains(&arg))
}

/// Runs one command and returns its exit code.
pub fn run(args: Vec<OsString>) -> ExitCode {
    // Arguments after `--` belong to the command `exec` runs.
    let json = args
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json");
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            if json && error.use_stderr() {
                Output::new(true).error(&CliError::new(ErrorCode::Usage, error.to_string()));
            } else {
                let _closed = error.print().is_err();
            }
            return ExitCode::from(u8::try_from(code).unwrap_or(2));
        }
    };
    let output = Output::new(cli.json);
    let control = ControlPath::locate(|name| std::env::var_os(name));
    match execute(&cli.command, &control, output) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            output.error(&error);
            ExitCode::from(error.code.exit_code())
        }
    }
}

fn execute(command: &Command, control: &ControlPath, output: Output) -> Result<u8, CliError> {
    match command {
        Command::Proxy(ProxyCommand::Start(start)) => start::start(control, start, output)?,
        Command::Proxy(ProxyCommand::Stop) => send(&Request::Stop, control, output)?,
        Command::Proxy(ProxyCommand::Status) => send(&Request::Status, control, output)?,
        Command::Proxy(ProxyCommand::Set(set)) => {
            let enabled = matches!(set.https_inspection, args::OnOff::On);
            send(&Request::SetHttpsInspection(enabled), control, output)?;
        }
        Command::Proxy(ProxyCommand::Env(env)) => {
            let status = client::call(control, &Request::Status)?;
            output.document(
                Kind::Env,
                &local::proxy_env(&status, env.ca_bundle, control)?,
            );
        }
        Command::Ca(CaCommand::Info) => output.document(Kind::CaInfo, &local::ca_info()?),
        Command::Records(records) => send(&records.request()?, control, output)?,
        Command::Log(LogCommand::Save { path }) => {
            send(&Request::SaveLog(absolute(path)?), control, output)?;
        }
        Command::Shell(args) => return shell::shell(args, control, output),
        Command::Exec(args) => return shell::exec(args, control, output),
        Command::Schema => output.document(Kind::Schema, &schema::document()),
        Command::Daemon(daemon) => return Ok(start::daemon_child(control, daemon)),
    }
    Ok(0)
}

/// Choose the response format from the exact request sent to the daemon.
fn send(request: &Request, control: &ControlPath, output: Output) -> Result<(), CliError> {
    if let Request::Export(export) = request
        && !export.redact_query.is_empty()
    {
        require_capability(control, CAPABILITY_EXPORT_REDACT_QUERY, "--redact-query")?;
    }
    let kind = match request {
        Request::Stream(_) => return client::stream(control, request, |event| output.event(event)),
        Request::Export(export) if export.output.is_none() => {
            return print_raw(control, request, "har");
        }
        Request::Endpoints { openapi: true, .. } => return print_raw(control, request, "openapi"),
        Request::Start(_) | Request::Status | Request::SetHttpsInspection(_) => Kind::Status,
        Request::Stop => Kind::Stopped,
        Request::SaveLog(_) => Kind::LogSaved,
        Request::List { .. } => Kind::List,
        Request::Show { .. } => Kind::Show,
        Request::Body(_) => Kind::Body,
        Request::Wait { .. } => Kind::Wait,
        Request::Curl { .. } => Kind::Curl,
        Request::Replay(_) => Kind::Replay,
        Request::Export(_) => Kind::Exported,
        Request::Endpoints { .. } => Kind::Endpoints,
        Request::Hls(_) => Kind::Hls,
        Request::Clear => Kind::Cleared,
    };
    output.document(kind, &client::call(control, request)?);
    Ok(())
}

fn print_raw(control: &ControlPath, request: &Request, field: &str) -> Result<(), CliError> {
    let reply = client::call(control, request)?;
    output::raw(reply.get(field).unwrap_or(&serde_json::Value::Null));
    Ok(())
}

/// Resolves `path` against this process's working directory, because the
/// daemon runs in `/`.
fn absolute(path: &std::path::Path) -> Result<PathBuf, CliError> {
    std::path::absolute(path).map_err(|error| {
        CliError::new(
            ErrorCode::Usage,
            format!("Could not resolve {}: {error}", path.display()),
        )
    })
}

/// Ensures the running daemon advertises `capability` before sending a
/// security-sensitive option that an older daemon would silently ignore.
fn require_capability(
    control: &ControlPath,
    capability: &str,
    option: &str,
) -> Result<(), CliError> {
    let status = client::call(control, &Request::Status)?;
    if daemon_supports(&status, capability) {
        return Ok(());
    }
    Err(CliError::new(
        ErrorCode::DaemonUnavailable,
        format!("The running daemon does not support {option}"),
    )
    .with_hint("run `http-proxy proxy stop && http-proxy proxy start` to restart the daemon"))
}

fn daemon_supports(status: &serde_json::Value, capability: &str) -> bool {
    status
        .get("capabilities")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(capability)))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::thread;

    use serde_json::{Value, json};

    use super::*;
    use crate::protocol::ok_line;

    #[test]
    fn commands_run_the_cli_and_other_arguments_open_the_app() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(is_cli_invocation(&args(&["http-proxy", "proxy", "start"])));
        assert!(is_cli_invocation(&args(&["http-proxy", "--help"])));
        assert!(!is_cli_invocation(&args(&["http-proxy"])));
        assert!(!is_cli_invocation(&args(&["http-proxy", "--port", "9000"])));
    }

    #[test]
    fn redact_query_fails_closed_against_older_daemon_without_capability()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let control = ControlPath::in_directory(dir.path().join("control"));
        let bound = control.bind()?;
        let server = thread::spawn(move || -> std::io::Result<Vec<String>> {
            let mut commands = Vec::new();
            let (mut stream, _) = bound.listener.accept()?;
            let mut line = String::new();
            let _ = BufReader::new(stream.try_clone()?).read_line(&mut line)?;
            let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            if let Some(command) = req.get("command").and_then(Value::as_str) {
                commands.push(command.to_owned());
            }
            let reply = ok_line(&json!({ "running": true })).to_string();
            stream.write_all(reply.as_bytes())?;
            stream.write_all(b"\n")?;
            stream.flush()?;
            Ok(commands)
        });

        let out_file = dir.path().join("out.har");
        let cli = Cli::try_parse_from([
            "http-proxy",
            "records",
            "export",
            "--redact-query",
            "token",
            "--output",
            out_file.to_str().ok_or("utf8 path")?,
        ])?;
        let Command::Records(records) = cli.command else {
            return Err("expected records command".into());
        };
        let error = send(&records.request()?, &control, Output::new(true))
            .err()
            .ok_or("expected outdated daemon error")?;
        assert_eq!(error.code, ErrorCode::DaemonUnavailable);
        assert!(error.message.contains("--redact-query"));
        assert!(!out_file.exists());

        let commands = server.join().map_err(|_| "mock daemon thread panicked")??;
        assert_eq!(commands, vec!["proxy.status"]);
        Ok(())
    }
}
