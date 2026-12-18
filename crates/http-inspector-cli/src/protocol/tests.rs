use http_inspector_analysis::filter::RecordFilter;
use http_inspector_analysis::search::{MatchOptions, SearchScope};
use http_inspector_exchange::BodySide;

use super::*;

fn sample_filter() -> FilterSpec {
    FilterSpec {
        text: "method:GET users".to_owned(),
        scope: SearchScope::ResponseBody,
        options: MatchOptions {
            case_sensitive: true,
            regex: false,
        },
        kind: Kind(RecordFilter::Failures),
    }
}

const COMMANDS: [&str; 16] = [
    "proxy.status",
    "proxy.start",
    "proxy.set",
    "records.list",
    "records.show",
    "records.body",
    "records.watch",
    "records.wait",
    "records.clear",
    "log.save",
    "records.replay",
    "records.curl",
    "records.export",
    "records.endpoints",
    "records.hls",
    "proxy.stop",
];

#[test]
fn requests_survive_the_wire() -> Result<(), CliError> {
    let filter = sample_filter();
    for (request, command) in [
        Request::Status,
        Request::Start(StartOptions {
            port: Some(0),
            https_inspection: true,
        }),
        Request::SetHttpsInspection(false),
        Request::List {
            filter: filter.clone(),
            since: Some(RecordRef::new(4)),
            limit: Some(10),
            full: true,
        },
        Request::Show {
            id: RecordRef::new(7),
            part: Part::Response,
        },
        Request::Body(BodyRequest {
            id: RecordRef::new(7),
            side: BodySide::Request,
            view: Some(BodyView::Tree),
            max_bytes: Some(4096),
            path: Some(TreePath::Json("$.items[0]".to_owned())),
        }),
        Request::Stream(StreamRequest::Watch {
            filter: filter.clone(),
            since: None,
            full: false,
        }),
        Request::Wait {
            filter,
            since: None,
            timeout: Duration::from_millis(1500),
        },
        Request::Clear,
        Request::SaveLog(PathBuf::from("/tmp/session.log")),
        Request::Replay(ReplayRequest {
            id: RecordRef::new(3),
            method: Some("PUT".to_owned()),
            url: Some("http://example.test/a".to_owned()),
            headers: vec![("X-Debug".to_owned(), "1".to_owned())],
            remove_headers: vec!["Cookie".to_owned()],
            body_file: Some(PathBuf::from("/tmp/body.json")),
            yes: true,
            dry_run: false,
            timeout: Duration::from_secs(5),
        }),
        Request::Curl {
            id: RecordRef::new(3),
            placeholders: true,
        },
        Request::Export(ExportRequest {
            filter: FilterSpec::default(),
            output: Some(PathBuf::from("/tmp/session.har")),
            include_bodies: true,
            include_redacted_headers: false,
            redact_query: vec!["access_token".to_owned(), "sig".to_owned()],
        }),
        Request::Endpoints {
            filter: FilterSpec::default(),
            openapi: true,
        },
        Request::hls(
            HlsRequest {
                id: RecordRef::new(9),
                variant: Some(1),
            },
            Some(PathBuf::from("/tmp/video.ts")),
        ),
        Request::Stop,
    ]
    .into_iter()
    .zip(COMMANDS)
    {
        assert_eq!(request.to_json().get("command"), Some(&json!(command)));
        assert_eq!(Request::from_json(&request.to_json())?, request);
    }
    Ok(())
}

#[test]
fn legacy_schema_one_requests_keep_their_wire_shape() -> Result<(), CliError> {
    let filter = sample_filter();
    let cases = [
        (
            json!({"schema": 1, "command": "records.wait", "args": {
                "filter": {"text": "method:GET users", "scope": "response-body",
                    "case_sensitive": true, "regex": false, "kind": "failures"},
                "since": 4, "timeout_ms": 1500
            }}),
            Request::Wait {
                filter,
                since: Some(RecordRef::new(4)),
                timeout: Duration::from_millis(1500),
            },
        ),
        (
            json!({"schema": 1, "command": "records.body", "args": {
                "id": 7, "side": "request", "view": "tree", "max_bytes": 4096,
                "json_path": "$.items[0]", "xpath": null
            }}),
            Request::Body(BodyRequest {
                id: RecordRef::new(7),
                side: BodySide::Request,
                view: Some(BodyView::Tree),
                max_bytes: Some(4096),
                path: Some(TreePath::Json("$.items[0]".to_owned())),
            }),
        ),
        (
            json!({"schema": 1, "command": "records.replay", "args": {
                "id": 3, "method": "PUT", "url": "http://example.test/a",
                "headers": [["X-Debug", "1"]], "remove_headers": ["Cookie"],
                "body_file": "/tmp/body.json", "yes": true, "dry_run": false,
                "timeout_ms": 5000
            }}),
            Request::Replay(ReplayRequest {
                id: RecordRef::new(3),
                method: Some("PUT".to_owned()),
                url: Some("http://example.test/a".to_owned()),
                headers: vec![("X-Debug".to_owned(), "1".to_owned())],
                remove_headers: vec!["Cookie".to_owned()],
                body_file: Some(PathBuf::from("/tmp/body.json")),
                yes: true,
                dry_run: false,
                timeout: Duration::from_secs(5),
            }),
        ),
        (
            json!({"schema": 1, "command": "records.export", "args": {
                "filter": {}, "output": "/tmp/session.har", "include_bodies": true,
                "include_redacted_headers": false
            }}),
            Request::Export(ExportRequest {
                filter: FilterSpec::default(),
                output: Some(PathBuf::from("/tmp/session.har")),
                include_bodies: true,
                include_redacted_headers: false,
                redact_query: Vec::new(),
            }),
        ),
    ];

    for (legacy, request) in cases {
        assert_eq!(Request::from_json(&legacy)?, request);
        let mut emitted = legacy;
        if let Some(args) = emitted.get_mut("args").and_then(Value::as_object_mut)
            && matches!(request, Request::Export(_))
        {
            args.insert("redact_query".to_owned(), json!([]));
            args.insert(
                "filter".to_owned(),
                json!({
                    "text": "", "scope": "all", "case_sensitive": false,
                    "regex": false, "kind": "all"
                }),
            );
        }
        assert_eq!(request.to_json(), emitted);
    }
    Ok(())
}

#[test]
fn hls_uses_an_event_stream_only_for_downloads() -> Result<(), CliError> {
    let message = |output: Option<&str>| {
        json!({
            "schema": 1, "command": "records.hls",
            "args": { "id": 7, "variant": null, "output": output },
        })
    };
    let wire = message(None);
    let inspect = Request::from_json(&wire)?;
    assert!(matches!(inspect, Request::Hls(_)));
    assert_eq!(inspect.to_json(), wire);

    let wire = message(Some("/tmp/movie.mp4"));
    let download = Request::from_json(&wire)?;
    assert!(matches!(
        download,
        Request::Stream(StreamRequest::Download { .. })
    ));
    assert_eq!(download.to_json(), wire);
    Ok(())
}

#[test]
fn rejects_invalid_requests_at_the_boundary() {
    let reject = |value: Value| Request::from_json(&value).err().map(|error| error.code);
    assert_eq!(
        reject(json!({"schema": 2, "command": "proxy.status"})),
        Some(ErrorCode::Usage)
    );
    assert_eq!(
        reject(json!({"schema": 1, "command": "log.save", "args": {"path": "relative.log"}})),
        Some(ErrorCode::Usage)
    );
    assert_eq!(
        reject(json!({"schema": 1, "command": "proxy.start", "args": {"port": 70000}})),
        Some(ErrorCode::Usage)
    );
    assert_eq!(
        reject(json!({"schema": 1, "command": "records.wait", "args": {"timeout_ms": 7_200_000}})),
        Some(ErrorCode::Usage)
    );
    assert_eq!(
        reject(
            json!({"schema": 1, "command": "records.list", "args": {"filter": {"kind": "other"}}})
        ),
        Some(ErrorCode::Usage)
    );
}
