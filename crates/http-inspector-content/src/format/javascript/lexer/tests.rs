use super::*;

fn tokens(text: &str) -> Result<Vec<(Kind, &str)>, JavaScriptFormatError> {
    Ok(lex(text)?
        .tokens
        .into_iter()
        .filter(|token| token.kind != Kind::Space)
        .map(|token| (token.kind, token.text))
        .collect())
}

fn kind_of(text: &str, piece: &str) -> Result<Vec<Kind>, JavaScriptFormatError> {
    Ok(tokens(text)?
        .into_iter()
        .filter(|(_, text)| *text == piece)
        .map(|(kind, _)| kind)
        .collect())
}

#[test]
fn tokens_reassemble_the_original_text() -> Result<(), JavaScriptFormatError> {
    let text =
        "#!/usr/bin/env node\nconst a = `x${ {b:'}'}.b }y` /* c */ + 0x1F + 1e-3 + .5n; // end\n";
    let lexed = lex(text)?;
    let joined: String = lexed.tokens.iter().map(|token| token.text).collect();
    assert_eq!(joined, text);
    assert_eq!(lexed.unfinished, None);
    assert_eq!(
        tokens(text)?,
        [
            (Kind::LineComment, "#!/usr/bin/env node"),
            (Kind::Word, "const"),
            (Kind::Word, "a"),
            (Kind::Punct, "="),
            (Kind::Template, "`x${ {b:'}'}.b }y`"),
            (Kind::BlockComment, "/* c */"),
            (Kind::Punct, "+"),
            (Kind::Number, "0x1F"),
            (Kind::Punct, "+"),
            (Kind::Number, "1e-3"),
            (Kind::Punct, "+"),
            (Kind::Number, ".5n"),
            (Kind::Punct, ";"),
            (Kind::LineComment, "// end"),
        ]
    );
    Ok(())
}

#[test]
fn tells_regular_expressions_from_division() -> Result<(), JavaScriptFormatError> {
    assert_eq!(kind_of("a = b / c / d", "/")?, [Kind::Punct, Kind::Punct]);
    assert_eq!(kind_of("x = /[/]{}/g.test(s)", "/[/]{}/g")?, [Kind::Regex]);
    assert_eq!(kind_of("return /a;b/.source", "/a;b/")?, [Kind::Regex]);
    assert_eq!(kind_of("if (x) /}/.test(y)", "/}/")?, [Kind::Regex]);
    assert_eq!(kind_of("f(x) / 2", "/")?, [Kind::Punct]);
    assert_eq!(kind_of("a[0] / 2", "/")?, [Kind::Punct]);
    assert_eq!(kind_of("i++ / 2", "/")?, [Kind::Punct]);
    assert_eq!(kind_of("x /= 2", "/=")?, [Kind::Punct]);
    assert_eq!(kind_of("{}\n/=a/.test(s)", "/=a/")?, [Kind::Regex]);
    assert_eq!(kind_of("x = {} / 2", "/")?, [Kind::Punct]);
    assert_eq!(kind_of("f(`${a}` / 2)", "/")?, [Kind::Punct]);
    assert_eq!(
        kind_of("a.return / b.if / 2", "/")?,
        [Kind::Punct, Kind::Punct]
    );
    Ok(())
}

#[test]
fn keeps_strings_templates_and_comments_whole() -> Result<(), JavaScriptFormatError> {
    assert_eq!(
        tokens(r#"s = "a\"b;{" + 'c,}'"#)?,
        [
            (Kind::Word, "s"),
            (Kind::Punct, "="),
            (Kind::String, r#""a\"b;{""#),
            (Kind::Punct, "+"),
            (Kind::String, "'c,}'"),
        ]
    );
    assert_eq!(
        kind_of("t = `a ${`b ${c}`} \\` ; {`", "`a ${`b ${c}`} \\` ; {`")?,
        [Kind::Template]
    );
    assert_eq!(kind_of("a /* ; { */ b", "/* ; { */")?, [Kind::BlockComment]);
    assert_eq!(kind_of("a?.5:b", "?")?, [Kind::Punct]);
    assert_eq!(kind_of("a?.b", "?.")?, [Kind::Punct]);
    Ok(())
}

#[test]
fn reports_what_a_truncated_script_left_unfinished() -> Result<(), JavaScriptFormatError> {
    for (text, unfinished) in [
        ("f(\"abc", "string"),
        ("x = `a ${b", "template literal"),
        ("/* note", "comment"),
        ("x = /ab", "regular expression"),
        ("function f() { if (a) {", "block or object"),
        ("call(a, [1", "array or index"),
        ("f(a", "parenthesis"),
    ] {
        let lexed = lex(text)?;
        let joined: String = lexed.tokens.iter().map(|token| token.text).collect();
        assert_eq!(joined, text);
        assert_eq!(lexed.unfinished, Some(unfinished), "{text}");
    }
    Ok(())
}

#[test]
fn rejects_text_that_needs_a_guess() {
    let string_err = lex("a = 'broken\nline'");
    assert_eq!(
        string_err,
        Err(JavaScriptFormatError::UnterminatedString { offset: 4 })
    );
    assert_eq!(
        string_err.err().map(|error| error.to_string()).as_deref(),
        Some("unterminated string at byte 4")
    );

    let regex_err = lex("x = /a\n/");
    assert_eq!(
        regex_err,
        Err(JavaScriptFormatError::UnterminatedRegex { offset: 4 })
    );
    assert_eq!(
        regex_err.err().map(|error| error.to_string()).as_deref(),
        Some("unterminated regular expression at byte 4")
    );

    let bracket_err = lex("f(]");
    assert_eq!(
        bracket_err,
        Err(JavaScriptFormatError::UnbalancedBracket {
            bracket: "]",
            offset: 2,
        })
    );
    assert_eq!(
        bracket_err.err().map(|error| error.to_string()).as_deref(),
        Some("unbalanced \"]\" at byte 2")
    );

    let brace_err = lex("}");
    assert_eq!(
        brace_err,
        Err(JavaScriptFormatError::UnbalancedBracket {
            bracket: "}",
            offset: 0,
        })
    );
    assert_eq!(
        brace_err.err().map(|error| error.to_string()).as_deref(),
        Some("unbalanced \"}\" at byte 0")
    );
}
