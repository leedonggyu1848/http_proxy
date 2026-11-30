use super::*;

fn spans(matcher: &Matcher, haystack: &[u8]) -> Vec<(usize, usize)> {
    matcher
        .find_all(haystack)
        .into_iter()
        .map(|range| (range.start, range.end))
        .collect()
}

fn matcher(query: &str, case_sensitive: bool, regex: bool) -> Result<Matcher, MatcherError> {
    Matcher::new(
        query,
        MatchOptions {
            case_sensitive,
            regex,
        },
    )
}

#[test]
fn case_options_choose_how_letters_compare() -> Result<(), MatcherError> {
    let caseless = matcher("token", false, false)?;
    assert!(caseless.is_match(b"x-TOKEN: 1"));
    let exact = matcher("token", true, false)?;
    assert!(!exact.is_match(b"x-TOKEN: 1"));
    assert!(exact.is_match(b"a token"));
    Ok(())
}

#[test]
fn non_ascii_letters_fold_case_and_hangul_matches_as_is() -> Result<(), MatcherError> {
    assert!(matcher("café", false, false)?.is_match("CAFÉ".as_bytes()));
    assert!(!matcher("café", true, false)?.is_match("CAFÉ".as_bytes()));
    assert!(matcher("주문", false, false)?.is_match("새 주문 번호".as_bytes()));
    Ok(())
}

#[test]
fn literal_text_with_regex_syntax_is_not_a_pattern() -> Result<(), MatcherError> {
    let literal = matcher("a.b(É)", false, false)?;
    assert!(literal.is_match("x A.B(é) y".as_bytes()));
    assert!(!literal.is_match("axb(é)".as_bytes()));
    Ok(())
}

#[test]
fn regular_expressions_match_and_report_errors() -> Result<(), MatcherError> {
    let pattern = matcher(r"id=\d+", false, true)?;
    assert!(pattern.is_match(b"ID=42"));
    assert!(!pattern.is_match(b"id=x"));
    assert!(matches!(
        matcher("(", false, true),
        Err(MatcherError::Regex(_))
    ));
    assert!(matches!(
        matcher("", false, false),
        Err(MatcherError::Empty)
    ));
    Ok(())
}

#[test]
fn finds_every_non_empty_match_in_order() -> Result<(), MatcherError> {
    let haystack = b"Ab ab AB";
    for matcher in [matcher("ab", false, false)?, matcher("ab", false, true)?] {
        assert_eq!(spans(&matcher, haystack), [(0, 2), (3, 5), (6, 8)]);
    }
    assert_eq!(spans(&matcher("ab", true, false)?, haystack), [(3, 5)]);
    assert_eq!(spans(&matcher("x*", false, true)?, b"axxb"), [(1, 3)]);
    Ok(())
}

#[test]
fn caseless_search_finds_matches_across_fold_blocks() -> Result<(), MatcherError> {
    let needle = "Boundary-Needle";
    let caseless = matcher(needle, false, false)?;
    for start in [
        0,
        FOLD_BLOCK - 20,
        FOLD_BLOCK - 7,
        FOLD_BLOCK,
        3 * FOLD_BLOCK - 1,
    ] {
        let mut haystack = vec![b'x'; 4 * FOLD_BLOCK];
        haystack
            .get_mut(start..start + needle.len())
            .unwrap_or_default()
            .copy_from_slice(b"BOUNDARY-needle");
        assert!(caseless.is_match(&haystack), "{start}");
        assert_eq!(spans(&caseless, &haystack), [(start, start + needle.len())]);
    }
    assert!(!caseless.is_match(&vec![b'x'; 4 * FOLD_BLOCK]));
    let long = "q".repeat(FOLD_BLOCK);
    assert!(matcher(&long, false, false)?.is_match(long.to_uppercase().as_bytes()));
    Ok(())
}

#[test]
fn searches_bytes_that_are_not_utf8() -> Result<(), MatcherError> {
    let haystack = b"\xff\xfeneedle\x00";
    assert!(matcher("NEEDLE", false, false)?.is_match(haystack));
    assert!(matcher("needle", true, false)?.is_match(haystack));
    assert!(matcher("ne+dle", false, true)?.is_match(haystack));
    Ok(())
}
