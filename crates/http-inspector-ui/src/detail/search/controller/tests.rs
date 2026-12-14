use super::*;

fn settings(text: &str, case_sensitive: bool, regex: bool) -> SearchSettings {
    SearchSettings {
        text: text.to_owned(),
        scope: SearchScope::All,
        options: MatchOptions {
            case_sensitive,
            regex,
        },
    }
}

#[test]
fn adding_letters_narrows_but_removing_them_does_not() -> Result<(), Box<dyn std::error::Error>> {
    let previous_settings = settings("Ord", false, false);
    let previous_terms = FilterQuery::parse(&previous_settings.text).text;
    let terms = TextTerms::compile(&previous_terms, previous_settings.options)?;
    let previous = Active {
        settings: previous_settings,
        terms: previous_terms,
        query: Arc::new(Query {
            generation: 0,
            terms,
            scope: SearchScope::All,
        }),
    };
    let narrows =
        |next: &SearchSettings| next.narrows(&FilterQuery::parse(&next.text).text, &previous);
    assert!(narrows(&settings("xorder", false, false)));
    assert!(!narrows(&settings("Or", false, false)));
    assert!(!narrows(&settings("order", true, false)));
    assert!(!narrows(&settings("Order", false, true)));
    assert!(!narrows(&settings("-Order", false, false)));
    assert!(!narrows(&settings("Or der", false, false)));
    let mut other_scope = settings("Order", false, false);
    other_scope.scope = SearchScope::Url;
    assert!(!narrows(&other_scope));
    Ok(())
}

#[test]
fn adds_cell_filters_before_an_unclosed_term() -> Result<(), Box<dyn std::error::Error>> {
    use http::{Method, StatusCode};
    use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};

    let captured = |status| {
        ExchangeBuilder::http(Method::POST, "http://localhost:8080/api")?
            .respond(ResponseFixture::new(status))
    };
    let forbidden = captured(StatusCode::FORBIDDEN)?;
    let not_found = captured(StatusCode::NOT_FOUND)?;
    // Start after a multi-byte separator so the insertion offset is a byte index.
    let original = "method:POST\u{2003}\"unfinished text";
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    for (term, keeps_forbidden) in [("status:403", true), ("-status:403", false)] {
        search.set_settings(settings(original, false, false));
        search.append_filter(term);
        assert_eq!(
            (search.matches(&forbidden), search.matches(&not_found)),
            (keeps_forbidden, !keeps_forbidden),
            "{term}"
        );
        let input = &search.settings().text;
        assert_eq!(
            input,
            &format!("method:POST\u{2003}{term} \"unfinished text")
        );
        let warnings: Vec<_> = search
            .parsed()
            .diagnostics
            .iter()
            .filter_map(|warning| input.get(warning.span.clone()))
            .collect();
        assert_eq!(warnings, ["\"unfinished text"]);
    }
    for text in [
        "method:POST",
        "method:POST \"finished text\"",
        "status:abc ",
    ] {
        search.set_settings(settings(text, false, false));
        search.append_filter("status:403");
        assert_eq!(
            search.settings().text,
            format!("{} status:403", text.trim_end())
        );
    }
    Ok(())
}

#[test]
fn coverage_lists_only_what_was_not_fully_searched() {
    assert!(coverage_text(Summary::default(), Language::English).is_none());
    let text = coverage_text(
        Summary {
            partial: 2,
            binary: 1,
            ..Summary::default()
        },
        Language::English,
    )
    .map_or_default(|text| text.detail);
    assert!(
        text.contains("2 only in their first 8 KiB, 1 binary, skipped"),
        "{text}"
    );
}

#[test]
fn a_locked_request_preview_is_rechecked_while_the_response_streams()
-> Result<(), Box<dyn std::error::Error>> {
    use http::{Method, StatusCode};
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

    let record = ExchangeBuilder::http(Method::POST, "http://api.example.test/")?
        .request_body("search needle", BodyLifecycle::Complete)
        .respond(ResponseFixture::new(StatusCode::OK).body(Vec::new(), BodyLifecycle::Streaming))?;
    assert!(!document::is_settled(&record));
    let id = record.id();
    let preview = record
        .request()
        .body()
        .ok_or("missing request body")?
        .clone();
    let mut records = RecordList::new(1);
    let _evicted = records.push(record);
    let mut search = RequestSearch::new(&egui::Context::default());
    search.backend = SearchBackend::Inline {
        reason: String::new(),
        cache: BodyCache::default(),
    };
    let mut query = settings("needle", false, false);
    query.scope = SearchScope::RequestBody;
    search.set_settings(query);
    search.apply();
    let active_query = search.active_query().ok_or("missing active query")?.clone();
    let now = Instant::now();

    preview.with_locked_prefix_for_test(|| {
        assert!(!search.submit(&records, now));
    });
    let deadline = search
        .results
        .get(&id)
        .and_then(|result| result.retry_at)
        .ok_or("missing retry deadline")?;
    assert!(!search.shows(id));
    assert!(deadline >= now + RETRY);
    assert!(!search.submit(&records, now + RETRY / 2));
    assert!(!search.shows(id));
    assert!(search.submit(&records, deadline));
    assert!(search.shows(id));
    assert!(
        search
            .results
            .get(&id)
            .is_some_and(|result| result.retry_at.is_none() && !result.checked.settled)
    );
    assert!(
        search
            .active_query()
            .is_some_and(|query| Arc::ptr_eq(query, &active_query))
    );
    Ok(())
}

#[test]
fn coverage_tooltip_is_single_sentence_in_both_languages() {
    let summary = Summary {
        partial: 2,
        binary: 1,
        undecodable: 1,
        ..Summary::default()
    };
    for lang in [Language::English, Language::Korean] {
        let coverage = coverage_text(summary, lang);
        assert!(coverage.is_some());
        if let Some(coverage) = coverage {
            assert!(
                !coverage.detail.contains(". "),
                "tooltip must stay one sentence (S1): {}",
                coverage.detail
            );
        }
    }
}

/// The list filter and the shared [`filter::RequestQuery`] used by the
/// command line select the same records for the same text.
#[test]
fn list_filter_matches_the_shared_request_query() -> Result<(), Box<dyn std::error::Error>> {
    use http::header::CONTENT_TYPE;
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_app::analysis::filter::RequestQuery;
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

    let json = HeaderValue::from_static("application/json");
    let fixtures = [
        ExchangeBuilder::http(Method::GET, "http://api.example.test/api/users?page=2")?.respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, json.clone())
                .body("{\"name\":\"alice\"}", BodyLifecycle::Complete),
        )?,
        ExchangeBuilder::http(Method::POST, "http://api.example.test/api/users")?
            .request_body("name=bob", BodyLifecycle::Complete)
            .respond(ResponseFixture::new(StatusCode::CREATED).header(CONTENT_TYPE, json))?,
        ExchangeBuilder::http(Method::DELETE, "http://cdn.example.test/img/logo.png")?
            .respond(ResponseFixture::new(StatusCode::NOT_FOUND))?,
        ExchangeBuilder::http(Method::GET, "http://cdn.example.test/down")?.fail(
            http_inspector_app::exchange::FailureStage::Connect,
            "refused",
        )?,
        ExchangeBuilder::connect("secure.example.test:443").inspection_established()?,
    ];
    let mut records = RecordList::new(fixtures.len());
    for record in fixtures {
        let _evicted = records.push(record);
    }
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    let plain = MatchOptions::default();
    let regex = MatchOptions {
        case_sensitive: false,
        regex: true,
    };
    for (text, scope, options) in [
        ("", SearchScope::All, plain),
        ("method:POST", SearchScope::All, plain),
        ("status:4xx", SearchScope::All, plain),
        ("-status:2xx", SearchScope::All, plain),
        ("host:api.example.test alice", SearchScope::All, plain),
        ("bob", SearchScope::RequestBody, plain),
        ("bob", SearchScope::ResponseBody, plain),
        ("type:json -method:GET", SearchScope::All, plain),
        ("is:tunnel", SearchScope::All, plain),
        ("refused", SearchScope::All, plain),
        (
            "ALICE",
            SearchScope::All,
            MatchOptions {
                case_sensitive: true,
                regex: false,
            },
        ),
        ("users/?$", SearchScope::Url, regex),
    ] {
        search.search_now((text, scope, options), &records, &context);
        let shown: Vec<_> = records
            .iter()
            .filter(|record| search.matches(record))
            .map(Exchange::id)
            .collect();
        let query = RequestQuery::compile(text, scope, options)?;
        let mut cache = BodyCache::default();
        let shared: Vec<_> = records
            .iter()
            .filter(|record| query.check(record, &mut cache).matched)
            .map(Exchange::id)
            .collect();
        assert_eq!(shown, shared, "{text:?} in {scope:?}");
    }
    Ok(())
}

#[test]
fn search_coverage_requires_finished_body_covering_search() -> Result<(), Box<dyn std::error::Error>>
{
    use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES;
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

    let partial_body = format!("{}tail-word", "a".repeat(BODY_PREVIEW_BYTES + 100));
    let partial_record = ExchangeBuilder::http(Method::GET, "http://api.example.test/large")?
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
                .body(partial_body, BodyLifecycle::Complete),
        )?;
    let binary_record = ExchangeBuilder::http(Method::GET, "http://api.example.test/bin")?
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(
                    CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                )
                .body(vec![0_u8, 1, 2, 3], BodyLifecycle::Complete),
        )?;
    let undecodable_record = ExchangeBuilder::http(Method::GET, "http://api.example.test/bad")?
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
                .header(CONTENT_ENCODING, HeaderValue::from_static("gzip"))
                .body(b"not-valid-gzip".to_vec(), BodyLifecycle::Complete),
        )?;
    let small_record = ExchangeBuilder::http(Method::GET, "http://api.example.test/small")?
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
                .body("short body", BodyLifecycle::Complete),
        )?;

    let mut records = RecordList::new(4);
    for record in [partial_record, binary_record, undecodable_record] {
        let _evicted = records.push(record);
    }
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    let plain = MatchOptions::default();

    // No active search.
    assert_eq!(search.search_coverage(), None);

    // Field-only filter does not activate a text search.
    search.search_now(("status:5xx", SearchScope::All, plain), &records, &context);
    assert_eq!(search.search_coverage(), None);

    // Scopes that do not search bodies never report body coverage.
    for scope in [SearchScope::Url, SearchScope::Headers] {
        search.search_now(("tail-word", scope, plain), &records, &context);
        assert_eq!(search.search_coverage(), None, "{scope:?}");
    }

    // Finished body-covering search reports exact unsearched counts.
    search.search_now(("tail-word", SearchScope::All, plain), &records, &context);
    assert_eq!(
        search.search_coverage(),
        Some(SearchCoverage {
            partial: 1,
            binary: 1,
            undecodable: 1,
        })
    );

    // Short incremental checks retain coverage; visible progress hides it.
    search.summary.checked = search.summary.total.saturating_sub(1);
    assert!(search.search_coverage().is_some());
    search.progress_visible = true;
    assert_eq!(search.search_coverage(), None);
    search.summary.checked = search.summary.total;
    search.progress_visible = false;
    if let Some(first) = records.iter().next() {
        search.queued.insert(first.id());
        assert!(search.search_coverage().is_some());
        search.progress_visible = true;
        assert_eq!(search.search_coverage(), None);
        search.progress_visible = false;
        search.queued.clear();
    }

    // Fully searched records yield None even when nothing matches.
    let mut small_only = RecordList::new(1);
    let _evicted = small_only.push(small_record);
    search.search_now(("missing", SearchScope::All, plain), &small_only, &context);
    assert_eq!(search.search_coverage(), None);
    Ok(())
}

#[test]
fn short_incremental_checks_keep_status_and_deep_control_stable()
-> Result<(), Box<dyn std::error::Error>> {
    use http::{Method, StatusCode};
    use http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES;
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

    let record = ExchangeBuilder::http(Method::GET, "http://api.example.test/large")?.respond(
        ResponseFixture::new(StatusCode::OK).body(
            format!("{}needle", "x".repeat(BODY_PREVIEW_BYTES + 1)),
            BodyLifecycle::Complete,
        ),
    )?;
    let id = record.id();
    let mut records = RecordList::new(1);
    let _ = records.push(record);
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    search.backend = SearchBackend::Inline {
        reason: String::new(),
        cache: BodyCache::default(),
    };
    search.search_now(
        ("needle", SearchScope::All, MatchOptions::default()),
        &records,
        &context,
    );
    let coverage = search.search_coverage();
    let control = search.deep_search_control(&records);
    assert!(coverage.is_some());
    assert_eq!(control, Some(DeepSearchControl::Unavailable));

    let t0 = Instant::now();
    search.queued.insert(id);
    search.update_at(&records, &context, t0);
    assert!(!search.progress_visible);
    assert_eq!(search.search_coverage(), coverage);
    assert_eq!(search.deep_search_control(&records), control);
    assert!(
        !search
            .status_items(Language::English)
            .iter()
            .any(|item| item.spinner)
    );

    search.queued.clear();
    search.update_at(&records, &context, t0 + Duration::from_millis(10));
    assert!(!search.progress_visible);
    assert_eq!(search.busy_since, None);

    // Repeated checks shorter than the delay never show progress.
    for offset in [20, 40, 60] {
        search.queued.insert(id);
        search.update_at(&records, &context, t0 + Duration::from_millis(offset));
        assert!(!search.progress_visible);
        search.queued.clear();
        search.update_at(&records, &context, t0 + Duration::from_millis(offset + 10));
    }
    assert_eq!(search.search_coverage(), coverage);
    Ok(())
}

#[test]
fn long_incremental_check_shows_progress_then_holds_it() -> Result<(), Box<dyn std::error::Error>> {
    use http::{Method, StatusCode};
    use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};

    let record = ExchangeBuilder::http(Method::GET, "http://api.example.test/needle")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let id = record.id();
    let mut records = RecordList::new(1);
    let _ = records.push(record);
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    search.backend = SearchBackend::Inline {
        reason: String::new(),
        cache: BodyCache::default(),
    };
    search.search_now(
        ("needle", SearchScope::All, MatchOptions::default()),
        &records,
        &context,
    );
    let t0 = Instant::now();
    search.queued.insert(id);
    search.update_at(&records, &context, t0);
    assert!(!search.progress_visible);
    search.update_at(&records, &context, t0 + PROGRESS_DELAY);
    assert!(search.progress_visible);
    assert!(search.status_items(Language::English).iter().any(|item| {
        item.spinner && item.text == i18n::toolbar::search_progress(Language::English, 0, 1)
    }));

    search.queued.clear();
    search.update_at(&records, &context, t0 + PROGRESS_DELAY + PROGRESS_HOLD / 2);
    assert!(search.progress_visible);
    assert!(search.status_items(Language::English).iter().any(|item| {
        item.spinner && item.text == i18n::toolbar::search_progress(Language::English, 1, 1)
    }));
    search.update_at(&records, &context, t0 + PROGRESS_DELAY + PROGRESS_HOLD);
    assert!(!search.progress_visible);
    Ok(())
}
