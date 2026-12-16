use super::pairs::{PairRow, PairSyntax, edit_query, join_pairs};
use super::*;

fn edit(table: &mut PairTable, index: usize, change: impl FnOnce(&mut PairRow)) {
    let row = table.rows.get_mut(index);
    assert!(row.is_some(), "missing row {index}");
    if let Some(row) = row {
        change(row);
    }
}

#[test]
fn large_bodies_are_summarized_instead_of_edited() {
    assert_eq!(BodyView::new(b"a=1").text.as_deref(), Some("a=1"));
    assert!(
        BodyView::new(&vec![b'a'; EDITABLE_BODY_BYTES + 1])
            .text
            .is_none()
    );
    assert!(BodyView::new(&[0xff]).text.is_none());
}

#[test]
fn json_check_is_cached_until_the_body_changes() {
    let mut view = BodyView::new(b"{");
    assert!(view.json_error(b"{").is_some());
    // A cached result is reused even when given other bytes; callers rebuild on change.
    assert!(view.json_error(b"{}").is_some());
    assert!(BodyView::new(b"{}").json_error(b"{}").is_none());
}

fn has_accessible_text(names: &[AccessibleNode], text: &str) -> bool {
    names
        .iter()
        .any(|(_, label, value)| label == text || value.as_deref() == Some(text))
}

#[test]
fn body_controls_follow_the_first_enabled_content_type() -> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder};

    let exchange = ExchangeBuilder::http(http::Method::POST, "http://example.test/p")?
        .request_body(b"{".to_vec(), BodyLifecycle::Complete)
        .in_flight()?;
    let mut panel = ReplayPanel::new(exchange)?;
    let json_error = panel
        .body
        .json_error(&panel.draft.body)
        .ok_or("expected invalid JSON")?
        .to_owned();

    for (header, json_check, form_fields) in [
        ("Application/Problem+JSON; charset=utf-8", true, false),
        ("application/json; charset=utf-8", true, false),
        ("application/jsonp", false, false),
        (
            "application/x-www-form-urlencoded; charset=UTF-8",
            false,
            true,
        ),
        ("Application/X-WWW-Form-Urlencoded", false, true),
        ("invalid media type", false, false),
    ] {
        panel.draft.headers = vec![ReplayField {
            enabled: true,
            name: "Content-Type".into(),
            value: header.into(),
        }];
        let names = accessible_names(|ui| {
            panel.body_ui(ui, Language::English, &mut Vec::new());
        })?;
        assert_eq!(
            has_accessible_text(&names, &json_error),
            json_check,
            "{header}: JSON error visibility"
        );
        assert_eq!(
            has_accessible_text(&names, Language::English.replay().form_fields),
            form_fields,
            "{header}: form fields visibility"
        );
    }

    panel.draft.headers = vec![
        ReplayField {
            enabled: false,
            name: "Content-Type".into(),
            value: "application/json".into(),
        },
        ReplayField {
            enabled: true,
            name: "content-type".into(),
            value: "application/x-www-form-urlencoded".into(),
        },
        ReplayField {
            enabled: true,
            name: "Content-Type".into(),
            value: "application/json".into(),
        },
    ];
    let names = accessible_names(|ui| {
        panel.body_ui(ui, Language::English, &mut Vec::new());
    })?;
    assert!(has_accessible_text(
        &names,
        Language::English.replay().form_fields
    ));
    assert!(!has_accessible_text(&names, &json_error));

    panel.draft.headers.remove(1);
    panel.draft.body = br#"{"ok":true}"#.to_vec().into();
    panel.body = BodyView::new(&panel.draft.body);
    let names = accessible_names(|ui| {
        panel.body_ui(ui, Language::English, &mut Vec::new());
    })?;
    assert!(has_accessible_text(
        &names,
        Language::English.replay().valid_json
    ));
    Ok(())
}

#[test]
fn form_fields_open_for_declared_form_type() -> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder};

    let exchange = ExchangeBuilder::http(http::Method::POST, "http://example.test/p")?
        .request_body(b"name=x".to_vec(), BodyLifecycle::Complete)
        .in_flight()?;
    let mut panel = ReplayPanel::new(exchange)?;
    panel.draft.headers = vec![ReplayField {
        enabled: true,
        name: "Content-Type".into(),
        value: "Application/X-WWW-Form-Urlencoded; charset=utf-8".into(),
    }];

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut first = ctx.run_ui(egui::RawInput::default(), |ui| {
        panel.body_ui(ui, Language::English, &mut Vec::new());
    });
    first.textures_delta.clear();
    let tree = first
        .platform_output
        .accesskit_update
        .ok_or("missing form accessibility tree")?;
    let bounds = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label() == Some(Language::English.replay().form_fields)
                || node.value() == Some(Language::English.replay().form_fields)
        })
        .and_then(|(_, node)| node.bounds())
        .ok_or("missing form fields toggle")?;
    #[expect(clippy::cast_possible_truncation, reason = "test UI bounds fit in f32")]
    let point = egui::pos2(
        f64::midpoint(bounds.x0, bounds.x1) as f32,
        f64::midpoint(bounds.y0, bounds.y1) as f32,
    );
    let mut opened = ctx.run_ui(
        egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
        |ui| panel.body_ui(ui, Language::English, &mut Vec::new()),
    );
    opened.textures_delta.clear();
    let update = opened
        .platform_output
        .accesskit_update
        .ok_or("missing opened form accessibility tree")?;
    assert!(update.nodes.iter().any(|(_, node)| {
        node.label() == Some("Remove form field name")
            || node.value() == Some("Remove form field name")
    }));
    Ok(())
}

fn joined(text: &str, syntax: PairSyntax) -> String {
    join_pairs(&syntax.rows(text), syntax.joiner())
}

#[test]
fn preserves_encoded_query_and_cookie_values() {
    assert_eq!(
        joined("a=x%26y&a=two%20words", PairSyntax::UrlEncoded),
        "a=x%26y&a=two%20words"
    );
    assert_eq!(
        joined("session=a=b; theme=dark", PairSyntax::Cookie),
        "session=a=b; theme=dark"
    );
}

#[test]
fn opening_a_table_does_not_change_the_text() {
    for (text, syntax) in [
        ("flag&a=1&&b=2", PairSyntax::UrlEncoded),
        ("a=1;flag; b=2 ", PairSyntax::Cookie),
    ] {
        let mut table = PairTable::default();
        table.sync(text, syntax);
        table.sync(text, syntax);
        assert_eq!(table.source.as_deref(), Some(text));
        assert_eq!(table.rows.len(), 3);
    }
}

#[test]
fn editing_query_rows_preserves_fragments_for_request_validation()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder};
    use http_inspector_app::replay::ReplayUrlError;

    let exchange = ExchangeBuilder::http(http::Method::GET, "http://example.test/p")?
        .request_body(Vec::new(), BodyLifecycle::Complete)
        .in_flight()?;
    let mut draft = ReplayDraft::new(exchange)?;
    for (original, actual_query) in [
        ("http://example.test/p#section?x=1", ""),
        (
            "http://example.test/p?flag&&empty=#section?x=1",
            "flag&&empty=",
        ),
    ] {
        draft.url = original.to_owned();
        edit_query(&mut draft.url, |query| {
            assert_eq!(query, actual_query);
            false
        });
        assert_eq!(draft.url, original);
        edit_query(&mut draft.url, |query| {
            "a=b".clone_into(query);
            true
        });
        assert_eq!(draft.url, "http://example.test/p?a=b#section?x=1");
        assert!(matches!(
            draft.request("127.0.0.1:8080".parse()?),
            Err(ReplayError::Url(ReplayUrlError::CredentialsOrFragment))
        ));
        edit_query(&mut draft.url, |query| {
            query.clear();
            true
        });
        assert_eq!(draft.url, "http://example.test/p#section?x=1");
    }
    Ok(())
}

#[test]
fn disabled_rows_can_be_enabled_again() {
    let mut text = "a=1; b=2".to_owned();
    let mut table = PairTable::default();
    table.sync(&text, PairSyntax::Cookie);
    edit(&mut table, 0, |row| row.enabled = false);
    table.apply(&mut text, PairSyntax::Cookie);
    assert_eq!(text, "b=2");
    table.sync(&text, PairSyntax::Cookie);
    assert_eq!(table.rows.len(), 2);
    edit(&mut table, 0, |row| row.enabled = true);
    table.apply(&mut text, PairSyntax::Cookie);
    assert_eq!(text, "a=1; b=2");
}

#[test]
fn editing_one_row_keeps_other_rows_verbatim() {
    let mut text = "flag&a=1".to_owned();
    let mut table = PairTable::default();
    table.sync(&text, PairSyntax::UrlEncoded);
    edit(&mut table, 1, |row| {
        row.value = "2".to_owned();
        row.raw = None;
    });
    table.apply(&mut text, PairSyntax::UrlEncoded);
    assert_eq!(text, "flag&a=2");
}

#[test]
fn empty_added_rows_are_not_sent() {
    let mut text = "a=1".to_owned();
    let mut table = PairTable::default();
    table.sync(&text, PairSyntax::Cookie);
    table.rows.push(PairRow {
        enabled: true,
        name: String::new(),
        value: String::new(),
        raw: None,
    });
    table.apply(&mut text, PairSyntax::Cookie);
    assert_eq!(text, "a=1");
}

type AccessibleNode = (egui::Role, String, Option<String>);

/// Draws `draw` with AccessKit enabled and collects node roles, labels, and values.
fn accessible_names(
    draw: impl FnOnce(&mut egui::Ui),
) -> Result<Vec<AccessibleNode>, Box<dyn std::error::Error>> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut draw = Some(draw);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        if let Some(draw) = draw.take() {
            draw(ui);
        }
    });
    output.textures_delta.clear();
    let tree = output
        .platform_output
        .accesskit_update
        .ok_or("missing accessibility tree")?;
    Ok(tree
        .nodes
        .iter()
        .map(|(_, node)| {
            (
                node.role(),
                node.label().unwrap_or_default().to_owned(),
                node.value().map(str::to_owned),
            )
        })
        .collect())
}

fn assert_named(names: &[AccessibleNode], remove: &str, send: &str) {
    assert!(
        names
            .iter()
            .any(|(r, l, _)| *r == egui::Role::Button && l == remove),
        "{remove}"
    );
    assert!(
        names
            .iter()
            .any(|(r, l, _)| *r == egui::Role::CheckBox && l == send),
        "{send}"
    );
}

fn painted_text_contains(shape: &egui::Shape, value: &str) -> bool {
    match shape {
        egui::Shape::Text(text) => text.galley.text().contains(value),
        egui::Shape::Vec(shapes) => shapes
            .iter()
            .any(|shape| painted_text_contains(shape, value)),
        _ => false,
    }
}

fn edit_header_name(
    ctx: &egui::Context,
    headers: &mut Vec<ReplayField>,
    before: &str,
    after: &str,
) -> Result<egui::FullOutput, Box<dyn std::error::Error>> {
    let mut first = ctx.run_ui(egui::RawInput::default(), |ui| {
        fields(ui, headers, Language::English);
    });
    first.textures_delta.clear();
    let tree = first
        .platform_output
        .accesskit_update
        .ok_or("missing accessibility tree")?;
    let bounds = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == egui::Role::TextInput && node.value() == Some(before))
        .and_then(|(_, node)| node.bounds())
        .ok_or("missing header name input bounds")?;
    // AccessKit uses f64 coordinates; egui pointer events use f32.
    #[expect(clippy::cast_possible_truncation, reason = "test UI bounds fit in f32")]
    let point = egui::pos2(
        f64::midpoint(bounds.x0, bounds.x1) as f32,
        f64::midpoint(bounds.y0, bounds.y1) as f32,
    );
    let mut click = ctx.run_ui(
        egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
        |ui| fields(ui, headers, Language::English),
    );
    click.textures_delta.clear();
    let mut changed = ctx.run_ui(
        egui::RawInput {
            events: vec![
                egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
                egui::Event::Text(after.into()),
            ],
            ..Default::default()
        },
        |ui| fields(ui, headers, Language::English),
    );
    changed.textures_delta.clear();
    Ok(changed)
}

#[test]
fn header_name_edits_update_value_mask_in_the_same_frame() -> Result<(), Box<dyn std::error::Error>>
{
    for (before, after, hidden) in [
        ("X-Test", "Cookie", true),
        ("X-Test", "authorization", true),
        ("X-Test", "Proxy-Authorization", true),
        ("X-Test", "Set-Cookie", true),
        ("Cookie", "X-Test", false),
    ] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let secret = "fixture-secret-483";
        let mut headers = vec![ReplayField {
            enabled: true,
            name: before.into(),
            value: secret.into(),
        }];
        let changed = edit_header_name(&ctx, &mut headers, before, after)?;
        assert_eq!(
            headers.first().map(|header| header.name.as_str()),
            Some(after)
        );
        let update = changed
            .platform_output
            .accesskit_update
            .ok_or("missing accessibility update")?;
        let values: Vec<_> = update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::Role::TextInput)
            .filter_map(|(_, node)| node.value())
            .collect();
        assert_eq!(
            values.iter().any(|value| value.contains(secret)),
            !hidden,
            "{before} -> {after}"
        );
        assert_eq!(
            changed
                .shapes
                .iter()
                .any(|shape| painted_text_contains(&shape.shape, secret)),
            !hidden,
            "painted value after {before} -> {after}"
        );
    }
    Ok(())
}

#[test]
fn header_rows_have_named_remove_and_send_controls() -> Result<(), Box<dyn std::error::Error>> {
    for (lang, remove, send) in [
        (
            Language::English,
            "Remove header Accept",
            "Send header Accept",
        ),
        (Language::Korean, "Accept 헤더 삭제", "Accept 헤더 전송"),
    ] {
        let mut headers = vec![ReplayField {
            enabled: true,
            name: "Accept".into(),
            value: "*/*".into(),
        }];
        let names = accessible_names(|ui| fields(ui, &mut headers, lang))?;
        assert_named(&names, remove, send);
    }
    Ok(())
}

#[test]
fn pair_rows_have_named_controls_and_hide_cookie_values() -> Result<(), Box<dyn std::error::Error>>
{
    let cases = [
        (
            PairKind::Query,
            "page=1",
            PairSyntax::UrlEncoded,
            "Remove query parameter page",
            "Send query parameter page",
            "page 쿼리 매개변수 삭제",
            "page 쿼리 매개변수 전송",
        ),
        (
            PairKind::Cookie,
            "sid=secret",
            PairSyntax::Cookie,
            "Remove cookie sid",
            "Send cookie sid",
            "sid 쿠키 삭제",
            "sid 쿠키 전송",
        ),
        (
            PairKind::Form,
            "name=x",
            PairSyntax::UrlEncoded,
            "Remove form field name",
            "Send form field name",
            "name 폼 필드 삭제",
            "name 폼 필드 전송",
        ),
    ];
    for (kind, source, syntax, en_remove, en_send, ko_remove, ko_send) in cases {
        for (lang, remove, send) in [
            (Language::English, en_remove, en_send),
            (Language::Korean, ko_remove, ko_send),
        ] {
            let mut table = PairTable::default();
            let mut text = source.to_owned();
            let names = accessible_names(|ui| {
                table.show(ui, &mut text, syntax, kind, lang);
            })?;
            assert_named(&names, remove, send);
            assert!(names.iter().all(|(_, l, v)| !l.contains("secret")
                && v.as_deref().is_none_or(|v| !v.contains("secret"))));
        }
    }
    Ok(())
}

#[test]
fn unnamed_header_rows_use_their_table_row_number() -> Result<(), Box<dyn std::error::Error>> {
    for (lang, remove, send) in [
        (Language::English, "Remove empty row 3", "Send empty row 3"),
        (Language::Korean, "빈 행 3 삭제", "빈 행 3 전송"),
    ] {
        let mut headers = vec![
            ReplayField {
                enabled: false,
                name: String::new(),
                value: String::new(),
            };
            3
        ];
        let names = accessible_names(|ui| fields(ui, &mut headers, lang))?;
        assert_named(&names, remove, send);
    }
    Ok(())
}

#[test]
fn back_leaves_comparison_then_response_preserving_the_draft()
-> Result<(), Box<dyn std::error::Error>> {
    let record = http_inspector_app::exchange::ExchangeBuilder::http(
        http::Method::GET,
        "http://fixture.test/original",
    )?
    .in_flight()?;
    let mut panel = ReplayPanel::new(record)?;
    panel.draft.url = "http://fixture.test/edited".to_owned();
    panel.narrow_side = BodySide::Response;
    panel.compare = true;
    panel.back();
    assert!(!panel.compare);
    assert_eq!(panel.narrow_side, BodySide::Response);
    panel.back();
    assert_eq!(panel.narrow_side, BodySide::Request);
    assert_eq!(panel.draft.url, "http://fixture.test/edited");
    Ok(())
}
