//! The command line grammar. Arguments are parsed here and converted into
//! protocol requests before anything else runs.

use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::protocol::{MAX_WAIT, StartOptions};

mod filter;
mod records;

pub(crate) use records::RecordsCommand;

const EXAMPLES: &str = "\
Examples:
  http-proxy proxy start --port 0 --json
  curl -x http://127.0.0.1:8080 http://example.test/api/users
  http-proxy records wait --filter 'method:GET url:/api/users' --timeout 10s --json
  http-proxy records body 42 --side response --view pretty --max-bytes 4096
  http-proxy log save ./session.log
  http-proxy proxy stop

Without a subcommand, http-proxy opens the desktop app.
Commands, JSON output, and exit codes: `http-proxy schema` or docs/cli.md.";

/// HTTP Inspector command line. Every command accepts `--json`.
#[derive(Debug, Parser)]
#[command(
    name = "http-proxy",
    version,
    about = "Inspect HTTP traffic through a local proxy from the command line",
    after_help = EXAMPLES
)]
pub(crate) struct Cli {
    /// Print one JSON document (NDJSON for streams) with `"schema": 1`.
    #[arg(long, global = true)]
    pub(crate) json: bool,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Start, stop, and inspect the proxy daemon.
    #[command(subcommand)]
    Proxy(ProxyCommand),
    /// List, read, watch, and clear captured records.
    #[command(subcommand)]
    Records(RecordsCommand),
    /// Save the full session log.
    #[command(subcommand)]
    Log(LogCommand),
    /// Show the local HTTPS inspection CA certificate.
    #[command(subcommand)]
    Ca(CaCommand),
    /// Open an interactive shell whose programs use the running proxy.
    /// Its CA bundle is removed when the shell exits.
    #[command(
        after_help = "Example:\n  http-proxy shell\n  curl https://example.test/   # captured, no options needed\n  exit"
    )]
    Shell(ShellArgs),
    /// Run one command through the running proxy and return its exit code.
    #[command(
        after_help = "Example:\n  http-proxy exec -- curl -sS https://example.test/api/users"
    )]
    Exec(ExecArgs),
    /// Print every command, output field, error code, and exit code as JSON.
    Schema,
    /// Run the daemon in this process (used by `proxy start`).
    #[command(name = "__daemon", hide = true)]
    Daemon(StartArgs),
}

#[derive(Debug, Subcommand)]
pub(crate) enum ProxyCommand {
    /// Start the daemon and proxy, or report the running one.
    #[command(after_help = "Example:\n  http-proxy proxy start --port 0 --https-inspection --json")]
    Start(StartCommand),
    /// Stop the proxy and the daemon. Unsaved records are discarded.
    Stop,
    /// Show the proxy address, HTTPS inspection, and record counts.
    Status,
    /// Change a setting of the running proxy.
    #[command(after_help = "Example:\n  http-proxy proxy set --https-inspection on")]
    Set(SetArgs),
    /// Print shell `export` lines that send programs through the proxy.
    #[command(after_help = "Example:\n  eval \"$(http-proxy proxy env)\"")]
    Env(EnvArgs),
}

#[derive(Debug, Args)]
pub(crate) struct EnvArgs {
    /// Also write a bundle of the system roots and the local CA and export
    /// `SSL_CERT_FILE`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`,
    /// `GIT_SSL_CAINFO`, `AWS_CA_BUNDLE`, and `DENO_CERT` naming it.
    /// `proxy stop` removes the bundle.
    #[arg(long)]
    pub(crate) ca_bundle: bool,
}

/// Options shared by `shell` and `exec`.
#[derive(Debug, Args)]
pub(crate) struct InspectionArgs {
    /// Keep inherited `NO_PROXY` and `no_proxy`. By default they are removed
    /// so requests to local servers are captured too.
    #[arg(long)]
    pub(crate) keep_no_proxy: bool,
    /// Use this proxy instead of asking the daemon, such as one the
    /// desktop app runs.
    #[arg(long, hide = true)]
    pub(crate) proxy: Option<std::net::SocketAddr>,
    /// Trust the CA in this directory (with `--proxy`).
    #[arg(long, hide = true, requires = "proxy")]
    pub(crate) ca_directory: Option<PathBuf>,
    /// Wait for Enter after a setup error, so a terminal window opened
    /// just for this command does not close before the error is read.
    #[arg(long, hide = true)]
    pub(crate) hold_on_error: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ShellArgs {
    #[command(flatten)]
    pub(crate) options: InspectionArgs,
}

#[derive(Debug, Args)]
pub(crate) struct ExecArgs {
    #[command(flatten)]
    pub(crate) options: InspectionArgs,
    /// The command and its arguments, after `--`.
    #[arg(
        required = true,
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "COMMAND",
        value_parser = clap::value_parser!(std::ffi::OsString)
    )]
    pub(crate) command: Vec<std::ffi::OsString>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum CaCommand {
    /// Print the CA certificate path, SHA-256 fingerprint, and validity.
    /// Creates the CA when it does not exist. The private key is never printed.
    Info,
}

#[derive(Debug, Args)]
pub(crate) struct StartArgs {
    /// Loopback port; 0 picks a free port. Defaults to the saved port or 8080.
    #[arg(long)]
    pub(crate) port: Option<u16>,
    /// Decrypt HTTPS with the local CA (off by default, as in the app).
    #[arg(long)]
    pub(crate) https_inspection: bool,
}

#[derive(Debug, Args)]
pub(crate) struct StartCommand {
    #[command(flatten)]
    pub(crate) options: StartArgs,
    /// Serve in this process instead of a background daemon.
    #[arg(long)]
    pub(crate) foreground: bool,
}

#[derive(Debug, Args)]
pub(crate) struct SetArgs {
    /// Restart the proxy on the same port with HTTPS inspection on or off.
    #[arg(long, value_enum)]
    pub(crate) https_inspection: OnOff,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum OnOff {
    On,
    Off,
}

#[derive(Debug, Subcommand)]
pub(crate) enum LogCommand {
    /// Write every exchange of this daemon session to a new file.
    Save {
        /// Destination; an existing file is never overwritten.
        path: PathBuf,
    },
}

/// Parses `Name: value`. The name and value are checked when the request
/// is built, by the same rules as the app's editor.
pub(crate) fn parse_header(text: &str) -> Result<(String, String), String> {
    let (name, value) = text
        .split_once(':')
        .ok_or_else(|| format!("{text:?} is not a header such as 'X-Debug: 1'"))?;
    let name = name.trim();
    if name.is_empty() {
        return Err(format!("{text:?} has no header name"));
    }
    Ok((name.to_owned(), value.trim_start().to_owned()))
}

/// Parses `500ms`, `10s`, `2m`, `1h`, or a bare number of seconds.
pub(crate) fn parse_duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let split = text
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let value: u64 = number
        .parse()
        .map_err(|_| format!("{text:?} is not a duration such as 10s"))?;
    let duration = match unit {
        "ms" => Duration::from_millis(value),
        "" | "s" => Duration::from_secs(value),
        "m" => Duration::from_secs(value.saturating_mul(60)),
        "h" => Duration::from_secs(value.saturating_mul(3600)),
        _ => return Err(format!("unknown unit {unit:?}; use ms, s, m, or h")),
    };
    if duration > MAX_WAIT {
        return Err("the timeout must be at most 1h".to_owned());
    }
    Ok(duration)
}

impl From<&StartArgs> for StartOptions {
    fn from(args: &StartArgs) -> Self {
        Self {
            port: args.port,
            https_inspection: args.https_inspection,
        }
    }
}

#[cfg(test)]
mod tests;
