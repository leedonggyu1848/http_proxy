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
