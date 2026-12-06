use std::error::Error;
use std::sync::Mutex;

use http::{Method, StatusCode, header::CONTENT_TYPE};
use http_inspector_content::view::VIEW_BODY_LIMIT_BYTES;
use http_inspector_exchange::{
    BodyLifecycle, BodySide, BodySource, Exchange, ExchangeBuilder, ReadBodyOutcome,
    ResponseFixture,
};

use super::{DeepOutcome, Query, check};
use crate::filter::FilterQuery;
use crate::search::{BodyCache, MatchOptions, SearchScope, TextTerms};

type TestResult = Result<(), Box<dyn Error>>;

struct Bodies(ReadBodyOutcome, ReadBodyOutcome, Mutex<Vec<BodySide>>);

impl BodySource for Bodies {
    fn read(&self, _: &Exchange, side: BodySide, limit: usize) -> ReadBodyOutcome {
        assert_eq!(limit, VIEW_BODY_LIMIT_BYTES);
        self.2
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(side);
        match side {
            BodySide::Request => self.0.clone(),
            BodySide::Response => self.1.clone(),
        }
    }
}

fn query(text: &str, scope: SearchScope) -> Result<Query, Box<dyn Error>> {
    Ok(Query {
        generation: 1,
        terms: TextTerms::compile(&FilterQuery::parse(text).text, MatchOptions::default())?,
        scope,
    })
}

#[test]
fn finds_json_tail_missing_from_preview() -> TestResult {
    let body = format!(
        r#"{{"padding":"{}","key":"needle"}}"#,
        "x".repeat(20 * 1024)
    );
    let record = ExchangeBuilder::http(Method::GET, "http://localhost/api")?.respond(
        ResponseFixture::new(StatusCode::OK).body(body.clone(), BodyLifecycle::Complete),
    )?;
    let query = query("needle", SearchScope::ResponseBody)?;
    let preview = query
        .terms
        .check(&record, query.scope, &mut BodyCache::default());
    assert!(!preview.matched);
    assert!(preview.coverage.partial);
    let source = Bodies(
        ReadBodyOutcome::NotFound,
        ReadBodyOutcome::Complete(body.into_bytes()),
        Mutex::default(),
    );
    let result = check(&record, &query, &source, &|| true).ok_or("cancelled")?;
    assert!(result.matched);
    assert_eq!(result.response, DeepOutcome::Searched);
    assert_eq!(
        *source
            .2
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        [BodySide::Request, BodySide::Response]
    );
    Ok(())
}

#[test]
fn combines_terms_across_metadata_and_both_bodies_with_scope_and_options() -> TestResult {
    let record = ExchangeBuilder::http(Method::POST, "http://localhost/api")?
        .request_body("prefix", BodyLifecycle::Complete)
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let source = Bodies(
        ReadBodyOutcome::Complete(b"alpha".to_vec()),
        ReadBodyOutcome::Complete(b"BETA".to_vec()),
        Mutex::default(),
    );
    assert!(
        check(
            &record,
            &query("localhost alpha beta", SearchScope::All)?,
            &source,
            &|| true
        )
        .ok_or("cancelled")?
        .matched
    );
    assert!(
        !check(
            &record,
            &query("alpha", SearchScope::ResponseBody)?,
            &source,
            &|| true
        )
        .ok_or("cancelled")?
        .matched
    );
    assert!(
        !check(
            &record,
            &query("missing alpha", SearchScope::All)?,
            &source,
            &|| true
        )
        .ok_or("cancelled")?
        .matched
    );
    let mut sensitive = query("beta", SearchScope::ResponseBody)?;
    sensitive.terms = TextTerms::compile(
        &FilterQuery::parse("beta").text,
        MatchOptions {
            case_sensitive: true,
            ..MatchOptions::default()
        },
    )?;
    assert!(
        !check(&record, &sensitive, &source, &|| true)
            .ok_or("cancelled")?
            .matched
    );
    assert!(
        check(
            &record,
            &query("beta -alpha", SearchScope::All)?,
            &source,
            &|| true
        )
        .ok_or("cancelled")?
        .matched
    );
    assert!(
        !check(
            &record,
            &query("beta -prefix", SearchScope::All)?,
            &source,
            &|| true
        )
        .ok_or("cancelled")?
        .matched
    );
    for text in ["", "-alpha"] {
        assert!(!query(text, SearchScope::All)?.terms.supports_deep_search());
    }
    Ok(())
}

#[test]
fn classifies_unsearched_bodies_without_false_matches() -> TestResult {
    let record = ExchangeBuilder::http(Method::GET, "http://localhost/api")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    for (outcome, expected) in [
        (ReadBodyOutcome::TooLarge, DeepOutcome::TooLarge),
        (ReadBodyOutcome::Incomplete, DeepOutcome::Incomplete),
        (ReadBodyOutcome::DecodeFailed, DeepOutcome::DecodeFailed),
        (ReadBodyOutcome::Unavailable, DeepOutcome::Unavailable),
        (ReadBodyOutcome::NotFound, DeepOutcome::NotFound),
        (
            ReadBodyOutcome::Complete(b"\0needle".to_vec()),
            DeepOutcome::Binary,
        ),
        (ReadBodyOutcome::Complete(Vec::new()), DeepOutcome::Searched),
    ] {
        let source = Bodies(ReadBodyOutcome::NotFound, outcome, Mutex::default());
        let result = check(
            &record,
            &query("needle", SearchScope::All)?,
            &source,
            &|| true,
        )
        .ok_or("cancelled")?;
        assert!(!result.matched);
        assert_eq!(result.response, expected);
    }
    Ok(())
}

#[test]
fn keeps_preview_hits_when_the_other_body_supplies_a_missing_term() -> TestResult {
    let record = ExchangeBuilder::http(Method::POST, "http://localhost/api")?
        .request_body("alpha", BodyLifecycle::Complete)
        .respond(ResponseFixture::new(StatusCode::OK))?;
    for unavailable in [
        ReadBodyOutcome::TooLarge,
        ReadBodyOutcome::Incomplete,
        ReadBodyOutcome::Unavailable,
        ReadBodyOutcome::NotFound,
    ] {
        let source = Bodies(
            unavailable,
            ReadBodyOutcome::Complete(b"needle".to_vec()),
            Mutex::default(),
        );
        let result = check(
            &record,
            &query("alpha needle", SearchScope::All)?,
            &source,
            &|| true,
        )
        .ok_or("cancelled")?;
        assert!(result.matched);
    }
    Ok(())
}

#[test]
fn skips_declared_binary_before_reading_and_does_not_read_streaming_records() -> TestResult {
    let source = Bodies(
        ReadBodyOutcome::NotFound,
        ReadBodyOutcome::Complete(b"needle".to_vec()),
        Mutex::default(),
    );
    let record = ExchangeBuilder::http(Method::GET, "http://localhost/api")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, "application/octet-stream".parse()?),
    )?;
    let result = check(
        &record,
        &query("needle", SearchScope::All)?,
        &source,
        &|| true,
    )
    .ok_or("cancelled")?;
    assert!(!result.matched);
    assert_eq!(result.response, DeepOutcome::Binary);
    source
        .2
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    let streaming = ExchangeBuilder::http(Method::GET, "http://localhost/api")?
        .respond(ResponseFixture::new(StatusCode::OK).body("needle", BodyLifecycle::Streaming))?;
    let result = check(
        &streaming,
        &query("needle", SearchScope::All)?,
        &source,
        &|| true,
    )
    .ok_or("cancelled")?;
    assert!(!result.matched);
    assert_eq!(result.response, DeepOutcome::Incomplete);
    assert!(
        source
            .2
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
    Ok(())
}
