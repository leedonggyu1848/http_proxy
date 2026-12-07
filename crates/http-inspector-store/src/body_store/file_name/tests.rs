use super::*;

fn source<'a>(target: &'a str, disposition: Option<&'a str>) -> NameSource<'a> {
    NameSource {
        record: 42,
        side: BodySide::Response,
        target,
        disposition,
        media_type: None,
        kept_encodings: &[],
        range: None,
        partial: false,
    }
}

fn named(target: &str, disposition: Option<&str>, media_type: Option<&str>) -> String {
    let media_type = media_type.and_then(MediaType::parse);
    file_name(&NameSource {
        media_type: media_type.as_ref(),
        ..source(target, disposition)
    })
}

#[test]
fn prefers_extended_disposition_then_plain_then_url_then_fallback() {
    let target = "http://example.test/files/from-url.pdf?x=1#top";
    assert_eq!(
        named(
            target,
            Some("attachment; filename=\"plain.pdf\"; filename*=UTF-8''%E2%82%AC%20rates.pdf"),
            None
        ),
        "€ rates.pdf"
    );
    assert_eq!(
        named(
            target,
            Some("attachment; filename=\"a \\\"quoted\\\" name.pdf\""),
            None
        ),
        "a _quoted_ name.pdf"
    );
    assert_eq!(
        named(target, Some("attachment; filename=token.pdf"), None),
        "token.pdf"
    );
    assert_eq!(named(target, Some("inline"), None), "from-url.pdf");
    assert_eq!(
        named("http://example.test/a%20b.txt", None, None),
        "a b.txt"
    );
    assert_eq!(named("http://example.test/", None, None), "response-42");
    assert_eq!(named("http://example.test", None, None), "response-42");
    assert_eq!(named("/relative/only.bin", None, None), "only.bin");
    assert_eq!(
        named(
            target,
            Some("attachment; filename*=ISO-8859-1''caf%E9.txt"),
            None
        ),
        "café.txt"
    );
}

#[test]
fn request_bodies_do_not_use_the_url() {
    let name = file_name(&NameSource {
        side: BodySide::Request,
        ..source("http://example.test/upload/form.php", None)
    });
    assert_eq!(name, "request-42");
}

#[test]
fn saved_names_decode_percent_escapes_once_and_keep_literal_plus() {
    for (encoded, expected) in [
        ("a+b", "a+b"),
        ("a%2Bb", "a+b"),
        ("a%252Bb", "a%2Bb"),
        ("a%+1b", "a%+1b"),
        ("a%ZZb", "a%ZZb"),
    ] {
        let target = format!("https://example.test/{encoded}.txt");
        assert_eq!(named(&target, None, None), format!("{expected}.txt"));

        let disposition = format!("attachment; filename*=UTF-8''{encoded}.txt");
        assert_eq!(
            named(&target, Some(&disposition), None),
            format!("{expected}.txt")
        );

        let directory_target = format!("https://example.test/{encoded}/file.txt");
        assert_eq!(
            url_directories(&directory_target),
            ["example.test", expected],
            "{encoded}"
        );
    }
}

#[test]
fn malicious_names_stay_one_plain_component() {
    for (disposition, expected) in [
        ("attachment; filename=\"../../etc/passwd\"", "passwd"),
        ("attachment; filename=\"/absolute/path.txt\"", "path.txt"),
        (
            "attachment; filename=\"..\\\\..\\\\windows\\\\evil.dll\"",
            "evil.dll",
        ),
        (
            "attachment; filename*=UTF-8''..%2F..%2Fescape.sh",
            "escape.sh",
        ),
        ("attachment; filename*=UTF-8''a%00b%0Ac%1Bd.txt", "abcd.txt"),
        ("attachment; filename=\"..\"", "response-42"),
        ("attachment; filename=\".hidden\"", "hidden"),
        ("attachment; filename=\"   \"", "response-42"),
        ("attachment; filename=\"con:name?.txt\"", "con_name_.txt"),
        (
            "attachment; filename*=UTF-8''photo%E2%80%AEgpj.exe",
            "photogpj.exe",
        ),
        (
            "attachment; filename*=UTF-8''a%E2%81%A6b%E2%81%A9c%E2%80%8Fd%D8%9Ce.txt",
            "abcde.txt",
        ),
    ] {
        let name = named("http://example.test/", Some(disposition), None);
        assert_eq!(name, expected, "{disposition}");
        assert!(!name.contains('/') && !name.contains('\\'));
    }
}

#[test]
fn long_names_are_shortened_and_keep_the_extension() {
    let long = format!("attachment; filename=\"{}.mp4\"", "é".repeat(400));
    let name = named("http://example.test/", Some(&long), None);
    assert!(name.len() <= MAX_NAME_BYTES, "{}", name.len());
    assert_eq!(split_extension(&name).1, Some("mp4"));
    let no_extension = format!("attachment; filename=\"{}\"", "x".repeat(1_000));
    assert_eq!(
        named("http://example.test/", Some(&no_extension), None).len(),
        MAX_NAME_BYTES
    );
}

#[test]
fn corrects_extensions_from_the_media_type() {
    let url = |path: &str| format!("http://example.test/{path}");
    assert_eq!(
        named(&url("segment"), None, Some("video/mp2t")),
        "segment.ts"
    );
    assert_eq!(named(&url("seg.php"), None, Some("video/MP2T")), "seg.ts");
    assert_eq!(
        named(&url("doc.PDF"), None, Some("application/pdf")),
        "doc.PDF"
    );
    assert_eq!(
        named(&url("photo.jpeg"), None, Some("image/jpeg")),
        "photo.jpeg"
    );
    assert_eq!(
        named(&url("data.json"), None, Some("text/plain")),
        "data.json"
    );
    assert_eq!(
        named(&url("readme"), None, Some("text/plain")),
        "readme.txt"
    );
    assert_eq!(
        named(&url(""), None, Some("application/json")),
        "response-42.json"
    );
    assert_eq!(
        named(&url("blob"), None, Some("application/octet-stream")),
        "blob"
    );
}

#[test]
fn kept_encodings_and_partial_bodies_add_suffixes() {
    let media_type = MediaType::parse("application/json");
    let encodings = ["br".to_owned(), "gzip".to_owned()];
    let name = file_name(&NameSource {
        media_type: media_type.as_ref(),
        kept_encodings: &encodings,
        partial: true,
        ..source("http://example.test/data", None)
    });
    assert_eq!(name, "data.json.br.gz.partial");
    let already = ["gzip".to_owned()];
    let name = file_name(&NameSource {
        kept_encodings: &already,
        ..source("http://example.test/archive.gz", None)
    });
    assert_eq!(name, "archive.gz");
}

#[test]
fn url_directories_are_safe_components() {
    assert_eq!(
        url_directories("https://user@cdn.example.test:8443/v/a%20b/seg-1.ts?x=/y"),
        ["cdn.example.test_8443", "v", "a b"]
    );
    assert_eq!(
        url_directories("http://example.test/../..%2F../etc/passwd"),
        ["example.test", "etc"]
    );
    assert_eq!(
        url_directories("http://example.test/file"),
        ["example.test"]
    );
    assert_eq!(url_directories("/origin/only"), Vec::<String>::new());
    let deep = format!("http://h/{}leaf", "d/".repeat(40));
    assert_eq!(url_directories(&deep).len(), MAX_DIRECTORY_DEPTH);
}

#[test]
fn partial_responses_name_their_byte_range() {
    let media_type = MediaType::parse("video/mp4");
    let name = file_name(&NameSource {
        media_type: media_type.as_ref(),
        range: Some((0, 1_048_575)),
        partial: true,
        ..source("http://example.test/movie.mp4", None)
    });
    assert_eq!(name, "movie.bytes-0-1048575.mp4.partial");
}

#[test]
fn numbers_names_before_the_extension() {
    assert_eq!(numbered("clip.ts", 1), "clip (1).ts");
    assert_eq!(numbered("clip.ts.partial", 2), "clip (2).ts.partial");
    assert_eq!(numbered("response-1", 3), "response-1 (3)");
    assert_eq!(numbered("data.json.gz", 1), "data.json (1).gz");
}
