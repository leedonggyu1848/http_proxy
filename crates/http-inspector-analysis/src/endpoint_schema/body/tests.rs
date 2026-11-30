use super::*;

fn media(value: &str) -> Option<MediaType> {
    MediaType::parse(value)
}

#[test]
fn parses_as_the_detected_format() {
    let parse = |value: &str, head: &[u8]| {
        let media = media(value);
        BodyParse::new(content_detect::detect(media.as_ref(), head), Some(value))
    };
    assert_eq!(parse("application/problem+json", b""), BodyParse::Json);
    assert_eq!(
        parse("application/x-www-form-urlencoded", b""),
        BodyParse::Form
    );
    assert_eq!(parse("multipart/form-data", b""), BodyParse::Unstructured);
    assert!(matches!(
        parse("multipart/form-data; boundary=B", b""),
        BodyParse::Multipart(_)
    ));
    assert_eq!(parse("text/plain", b"{}"), BodyParse::MaybeJson);
    assert_eq!(parse("text/plain", b"hello"), BodyParse::Unstructured);
    assert_eq!(
        BodyParse::new(content_detect::detect(None, b"[1]"), None),
        BodyParse::MaybeJson
    );
    assert_eq!(parse("text/html", b"{}"), BodyParse::Unstructured);
    assert!(!BodyParse::Unstructured.needs_bytes());
}

#[test]
fn groups_count_samples_exclusions_and_invalid_bodies() {
    let mut group = BodySchema::default();
    let json = |text: &str| {
        BodyAnalysis::describe(&BodyParse::Json, ReadBodyOutcome::Complete(text.into()))
    };
    group.record(&json(r#"{"a":1}"#));
    group.record(&json(r#"{"a":null,"b":"x"}"#));
    group.record(&json("{not json"));
    group.record(&BodyAnalysis::describe(
        &BodyParse::Json,
        ReadBodyOutcome::Incomplete,
    ));
    group.record(&BodyAnalysis::describe(
        &BodyParse::Json,
        ReadBodyOutcome::Complete(Vec::new()),
    ));
    assert_eq!(group.bodies(), 5);
    assert_eq!(group.structured_samples(), 2);
    assert_eq!(group.invalid(), 1);
    assert_eq!(group.empty(), 1);
    assert_eq!(group.excluded_total(), 1);
    assert_eq!(group.excluded().get(&ExclusionReason::Truncated), Some(&1));
    assert_eq!(
        group
            .fields()
            .fields()
            .get("a")
            .map(|a| a.types().summary()),
        Some("null | integer".to_owned())
    );

    let mut merged = BodySchema::default();
    merged.merge(&group);
    merged.merge(&group);
    assert_eq!(merged.structured_samples(), 4);
    assert_eq!(merged.excluded_total(), 2);
}

#[test]
fn form_bodies_keep_names_and_types_only() {
    let analysis = BodyAnalysis::describe(
        &BodyParse::Form,
        ReadBodyOutcome::Complete(b"user=SECRET_USER&remember=true&age=33&q=a+b".to_vec()),
    );
    let BodyAnalysis::Fields(shape) = &analysis else {
        unreachable!("form bodies describe fields");
    };
    assert_eq!(
        shape
            .fields()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["age", "q", "remember", "user"]
    );
    assert!(!format!("{analysis:?}").contains("SECRET_USER"));
}

#[test]
fn multipart_groups_count_part_presence() {
    let Some(boundary) = Boundary::from_content_type("multipart/form-data; boundary=B") else {
        unreachable!("valid boundary");
    };
    let parse = BodyParse::Multipart(boundary);
    let body = b"--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nx\r\n--B--".to_vec();
    let mut group = BodySchema::default();
    group.record(&BodyAnalysis::describe(
        &parse,
        ReadBodyOutcome::Complete(body),
    ));
    let part = group.parts().get("file");
    assert_eq!(part.map(PartStats::files), Some(1));
    assert_eq!(group.part_samples(), 1);
    assert_eq!(group.structured_samples(), 1);
}
