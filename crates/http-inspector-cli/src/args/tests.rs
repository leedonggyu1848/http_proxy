use clap::CommandFactory as _;

use super::*;

#[test]
fn the_grammar_is_consistent() {
    Cli::command().debug_assert();
}

#[test]
fn parses_durations() {
    assert_eq!(parse_duration("500ms"), Ok(Duration::from_millis(500)));
    assert_eq!(parse_duration("10"), Ok(Duration::from_secs(10)));
    assert_eq!(parse_duration("2m"), Ok(Duration::from_secs(120)));
    assert!(parse_duration("2d").is_err());
    assert!(parse_duration("2h").is_err());
    assert!(parse_duration("s").is_err());
    assert_eq!(
        parse_header("X-Debug:  1 2"),
        Ok(("X-Debug".to_owned(), "1 2".to_owned()))
    );
    assert!(parse_header("no colon").is_err());
    assert!(parse_header(": value").is_err());
}

#[test]
fn parses_repeatable_redact_query_keys() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::try_parse_from([
        "http-proxy",
        "records",
        "export",
        "--redact-query",
        "access_token",
        "--redact-query",
        "sig",
    ])?;
    let Command::Records(command) = cli.command else {
        return Err("expected records subcommand".into());
    };
    let crate::protocol::Request::Export(request) = command.request()? else {
        return Err("expected export request".into());
    };
    assert_eq!(request.redact_query, vec!["access_token", "sig"]);
    Ok(())
}
