use super::*;
use crate::format::NoticeLevel;

fn pieces(styled: &Styled, kind: TokenKind) -> Vec<&str> {
    styled
        .pieces()
        .filter(|(_, piece_kind)| *piece_kind == kind)
        .map(|(text, _)| text)
        .collect()
}

fn formatted(text: &str) -> Result<String, JavaScriptFormatError> {
    Ok(pretty(text)?.styled.text().to_owned())
}

/// Removes whitespace outside tokens, which formatting may change.
fn significant(text: &str) -> Result<Vec<String>, JavaScriptFormatError> {
    Ok(lexer::lex(text)?
        .tokens
        .into_iter()
        .filter(|token| token.kind != Kind::Space)
        .map(|token| token.text.to_owned())
        .collect())
}

#[test]
fn indents_minified_script() -> Result<(), JavaScriptFormatError> {
    assert_eq!(
        formatted(
            "!function(e){var t={a:1,b:[1,2]};for(var n=0;n<3;n++){if(n)t.a++;else{e(n)}}try{e()}catch(r){}return t}(window);"
        )?,
        "!function(e){\n  var t={\n    a:1,\n    b:[1,2]\n  };\n  for(var n=0;n<3;n++){\n    if(n)t.a++;\n    else{\n      e(n)\n    }\n  }\n  try{\n    e()\n  }catch(r){}\n  return t\n}(window);"
    );
    Ok(())
}

#[test]
fn keeps_source_line_ends_and_spaces() -> Result<(), JavaScriptFormatError> {
    assert_eq!(
        formatted("function f() {\n\n\n  return\n  x\n}\na++\n/re/g.test(s)")?,
        "function f() {\n\n  return\n  x\n}\na++\n/re/g.test(s)"
    );
    assert_eq!(formatted("let  a =\t1")?, "let a = 1");
    Ok(())
}

#[test]
fn never_changes_token_text() -> Result<(), JavaScriptFormatError> {
    let text = r#"var r=/[;{,]}/g,s="a;{b,}c",t=`x;${{k:"}"}.k},{y`;/* a;{,} */x=a/b/c;"#;
    let output = formatted(text)?;
    assert_eq!(significant(&output)?, significant(text)?);
    assert!(output.contains("/[;{,]}/g"));
    assert!(output.contains("`x;${{k:\"}\"}.k},{y`"));
    assert!(output.contains("/* a;{,} */"));
    Ok(())
}

#[test]
fn formats_truncated_script_and_says_so() -> Result<(), JavaScriptFormatError> {
    let result = pretty("(function(){var a={b:\"unfinish")?;
    assert_eq!(
        result.styled.text(),
        "(function(){\n  var a={\n    b:\"unfinish"
    );
    assert!(matches!(
        result.notices.as_slice(),
        [Notice { level: NoticeLevel::Warning, text }] if text.contains("string")
    ));
    let result = pretty("f(function(){a;b")?;
    assert_eq!(result.styled.text(), "f(function(){\n  a;\n  b");
    assert!(matches!(
        result.notices.as_slice(),
        [Notice { level: NoticeLevel::Warning, text }] if text.contains("block")
    ));
    assert_eq!(pretty("a=1;")?.notices, []);
    Ok(())
}

#[test]
fn shows_the_source_map_url_without_fetching_it() -> Result<(), JavaScriptFormatError> {
    let result = pretty("a();\n//# sourceMappingURL=app.min.js.map")?;
    assert_eq!(
        result.notices,
        [Notice::info("Source map: app.min.js.map (not fetched).")]
    );
    assert!(
        pieces(&result.styled, TokenKind::Comment).contains(&"//# sourceMappingURL=app.min.js.map")
    );
    let inline = pretty("a()\n/*# sourceMappingURL=data:application/json;base64,e30= */")?;
    assert_eq!(
        inline.notices,
        [Notice::info("Source map: inline data: URL (not fetched).")]
    );
    Ok(())
}

#[test]
fn classifies_tokens_for_highlighting() -> Result<(), JavaScriptFormatError> {
    let styled = pretty("const n=a.return+1.5;if(x)return /a/g.test(`t`)?'s':null// c")?.styled;
    assert_eq!(pieces(&styled, TokenKind::Key), ["const", "if", "return"]);
    assert_eq!(pieces(&styled, TokenKind::Number), ["1.5"]);
    assert_eq!(pieces(&styled, TokenKind::Literal), ["/a/g", "null"]);
    assert_eq!(pieces(&styled, TokenKind::String), ["`t`", "'s'"]);
    assert_eq!(pieces(&styled, TokenKind::Comment), ["// c"]);
    assert!(pieces(&styled, TokenKind::Text).contains(&"return"));
    assert!(pieces(&styled, TokenKind::Punctuation).contains(&")?"));
    Ok(())
}

#[test]
fn falls_back_when_tokens_need_a_guess() {
    assert!(matches!(
        pretty("a = 'line\nbreak'"),
        Err(JavaScriptFormatError::UnterminatedString { offset: 4 })
    ));
    assert!(matches!(
        pretty("<html>}</html>"),
        Err(JavaScriptFormatError::UnbalancedBracket {
            bracket: "}",
            offset: 6
        })
    ));
}

#[test]
fn visually_indents_multiline_templates_and_block_comments_without_altering_text()
-> Result<(), JavaScriptFormatError> {
    let js = "const data={nested:{msg:`line1\nline2\nline3`,next:1}};/* a\nb */";
    let out = pretty(js)?;
    let text = out.styled.text();
    assert!(text.contains("`line1\nline2\nline3`"), "{text}");
    assert!(text.contains("/* a\nb */"), "{text}");
    assert_eq!(significant(text)?, significant(js)?);

    let indents = out.styled.indents();
    let align_for = |needle: &str| {
        let pos = text.find(needle)?;
        indents
            .iter()
            .find(|indent| indent.offset == pos)
            .map(|indent| indent.align_to.as_str())
    };
    assert_eq!(align_for("line2"), Some("    msg:`"));
    assert_eq!(align_for("line3"), Some("    msg:`"));
    assert_eq!(align_for("b */"), Some("/* "));
    assert_eq!(align_for("next:1"), None);
    Ok(())
}
