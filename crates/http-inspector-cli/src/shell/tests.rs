use std::fs;

use clap::Parser as _;

use super::*;
use crate::args::{Cli, Command};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn inspection(proxy: &str, ca_directory: Option<&Path>) -> Result<InspectionArgs, CliError> {
    let mut args: Vec<OsString> = ["http-proxy", "shell", "--hold-on-error", "--proxy", proxy]
        .map(OsString::from)
        .into();
    if let Some(directory) = ca_directory {
        args.push("--ca-directory".into());
        args.push(directory.as_os_str().to_owned());
    }
    match Cli::try_parse_from(args).map(|cli| cli.command) {
        Ok(Command::Shell(shell)) => Ok(shell.options),
        _ => Err(CliError::new(ErrorCode::Usage, "not a shell command")),
    }
}

#[test]
fn hidden_target_options_parse_into_the_shell_command() -> TestResult {
    let ca = Path::new("/home/user/.local/share/http-inspector/ca");
    let options = inspection("127.0.0.1:18080", Some(ca))?;
    assert_eq!(options.proxy, Some("127.0.0.1:18080".parse()?));
    assert_eq!(options.ca_directory.as_deref(), Some(ca));
    assert!(options.hold_on_error);
    assert!(!options.keep_no_proxy);
    Ok(())
}

/// Runs `script` through `exec` with the given proxy and CA directory.
fn exec_script(script: &str, ca_directory: Option<&Path>) -> Result<u8, CliError> {
    let mut options = inspection("127.0.0.1:18080", ca_directory)?;
    // Holding would wait for Enter on the test's stdin.
    options.hold_on_error = false;
    let args = ExecArgs {
        options,
        command: ["/bin/sh", "-c", script].map(OsString::from).into(),
    };
    exec(
        &args,
        &ControlPath::in_directory(PathBuf::from("/nonexistent")),
        Output::new(false),
    )
}

#[test]
fn exec_preserves_exit_codes_and_sets_the_proxy() -> TestResult {
    assert_eq!(exec_script("exit 7", None)?, 7);
    assert_eq!(
        exec_script(
            "[ \"$https_proxy\" = http://127.0.0.1:18080 ] && [ -z \"${NO_PROXY+x}\" ] && [ -z \"${GIT_SSL_CAINFO+x}\" ]",
            None
        )?,
        0
    );
    assert_eq!(exec_script("kill -TERM $$", None)?, 128 + 15);
    let mut options = inspection("127.0.0.1:18080", None)?;
    options.hold_on_error = false;
    let missing = ExecArgs {
        options,
        command: vec![OsString::from("/nonexistent/command")],
    };
    let control = ControlPath::in_directory(PathBuf::from("/nonexistent"));
    assert_eq!(exec(&missing, &control, Output::new(true))?, NOT_FOUND);
    Ok(())
}

#[test]
fn exec_bundle_is_private_and_removed_after_the_command() -> TestResult {
    let root = tempfile::tempdir()?;
    let ca_directory = root.path().join("ca");
    let record = root.path().join("bundle");
    // The shell reads only the public certificate: no identity needed.
    http_inspector_core::https::CaInfo::load_or_create(&ca_directory)?;
    fs::remove_file(ca_directory.join("ca-identity.pem"))?;
    let script = format!(
        "printf '%s' \"$SSL_CERT_FILE\" > '{}'; [ \"$GIT_SSL_CAINFO\" = \"$SSL_CERT_FILE\" ] && [ \"$NODE_EXTRA_CA_CERTS\" = '{}' ] && ! grep -q 'PRIVATE KEY' \"$SSL_CERT_FILE\" && [ \"$(ls -l \"$SSL_CERT_FILE\" | cut -c1-10)\" = -rw------- ] && [ \"$(ls -ld \"$(dirname \"$SSL_CERT_FILE\")\" | cut -c1-10)\" = drwx------ ]",
        record.display(),
        ca_directory.join("root-ca.pem").display(),
    );
    assert_eq!(exec_script(&script, Some(&ca_directory))?, 0);
    let bundle = PathBuf::from(fs::read_to_string(&record)?);
    assert!(bundle.ends_with(shell::BUNDLE_FILE));
    assert!(!bundle.exists());
    assert!(!bundle.parent().is_some_and(Path::exists));
    Ok(())
}

#[test]
fn missing_ca_fails_without_creating_one() {
    let root = tempfile::tempdir().ok();
    let ca_directory = root.as_ref().map(|root| root.path().join("ca"));
    let result = exec_script("exit 0", ca_directory.as_deref());
    assert_eq!(
        result.err().map(|error| error.code),
        Some(ErrorCode::HttpsUnavailable)
    );
    assert!(!ca_directory.is_some_and(|directory| directory.exists()));
}

#[test]
fn stopped_proxy_is_reported() {
    let error = proxy_address(&serde_json::json!({ "address": null })).err();
    assert_eq!(
        error.map(|error| error.code),
        Some(ErrorCode::ProxyNotRunning)
    );
}
