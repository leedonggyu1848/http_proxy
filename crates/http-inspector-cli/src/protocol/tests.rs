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

#[test]
fn requests_survive_the_wire() -> Result<(), CliError> {
    let filter = sample_filter();
    for request in [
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
        Request::Watch {
            filter: filter.clone(),
            since: None,
            full: false,
        },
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
        Request::Hls(HlsRequest {
            id: RecordRef::new(9),
            variant: Some(1),
            output: Some(PathBuf::from("/tmp/video.ts")),
        }),
        Request::Stop,
    ] {
        assert_eq!(Request::from_json(&request.to_json())?, request);
    }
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
