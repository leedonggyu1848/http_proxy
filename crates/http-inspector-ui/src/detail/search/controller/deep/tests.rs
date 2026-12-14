use std::error::Error;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use http::{Method, StatusCode};
use http_inspector_app::analysis::search::MatchOptions;
use http_inspector_app::exchange::{
    BodyLifecycle, ExchangeBuilder, FailureStage, MemoryBodySource, ReadBodyOutcome,
    ResponseFixture,
};

use super::super::{BodyCache, RecordList, RequestSearch, SearchBackend, SearchSettings, Storage};
use super::{Arc, BodySide, BodySource, Counts, Exchange, SearchScope, egui};
use crate::i18n::{Language, toolbar};

type TestResult = Result<(), Box<dyn Error>>;
const TIMEOUT: Duration = Duration::from_secs(5);

fn tail() -> String {
    format!(
        r#"{{"padding":"{}","marker":"needle"}}"#,
        "x".repeat(20 * 1024)
    )
}

fn response(method: Method, lifecycle: BodyLifecycle) -> Result<Exchange, Box<dyn Error>> {
    Ok(ExchangeBuilder::http(method, "http://localhost/api")?
        .respond(ResponseFixture::new(StatusCode::OK).body(tail(), lifecycle))?)
}

fn preview(search: &mut RequestSearch, records: &RecordList<Exchange>, context: &egui::Context) {
    search.search_now(
        (
            "method:GET needle",
            SearchScope::All,
            MatchOptions::default(),
        ),
        records,
        context,
    );
}

fn update_until(
    search: &mut RequestSearch,
    records: &RecordList<Exchange>,
    context: &egui::Context,
    condition: impl Fn(&RequestSearch) -> bool,
) {
    let deadline = Instant::now() + TIMEOUT;
    while !condition(search) && Instant::now() < deadline {
        search.update(records, context);
        std::thread::yield_now();
    }
    assert!(condition(search));
}

fn assert_status_drawn(search: &RequestSearch, lang: Language, expected: &str) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 80.0),
        )),
        ..Default::default()
    };
    let context = egui::Context::default();
    let items = search.status_items(lang);
    let mut output = context.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            crate::workbench::status::show(ui, &items, ui.available_width());
        });
    });
    output.textures_delta.clear();
    assert!(
        output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == expected)
        }),
        "status text was not drawn: {expected}"
    );
}

#[test]
fn deep_search_click_during_short_check_starts_when_check_finishes() -> TestResult {
    let record = response(Method::GET, BodyLifecycle::Complete)?;
    let id = record.id();
    let mut records = RecordList::new(1);
    let _ = records.push(record);
    let source = Arc::new(MemoryBodySource::new().with_body(id, BodySide::Response, tail()));
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    preview(&mut search, &records, &context);
    assert!(search.deep_search_control(&records).is_some());

    let now = Instant::now();
    search.queued.insert(id);
    search.update_at(&records, &context, now);
    assert!(search.start_deep_search_with(&records, source, &context));
    assert!(search.deep_start_pending.is_some());
    assert_eq!(search.deep.progress(), None);

    search.queued.clear();
    search.update_at(&records, &context, now + Duration::from_millis(10));
    assert!(search.deep_start_pending.is_none());
    assert!(search.deep.progress().is_some());
    Ok(())
}

#[test]
fn searches_only_eligible_misses_and_keeps_matches_until_query_changes() -> TestResult {
    let hit = response(Method::GET, BodyLifecycle::Complete)?;
    let post = response(Method::POST, BodyLifecycle::Complete)?;
    let streaming = response(Method::GET, BodyLifecycle::Streaming)?;
    let preview_hit = ExchangeBuilder::http(Method::GET, "http://localhost/needle")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let (id, post_id, streaming_id, preview_id) =
        (hit.id(), post.id(), streaming.id(), preview_hit.id());
    let mut records = RecordList::new(4);
    for record in [hit, post, streaming, preview_hit] {
        let _ = records.push(record);
    }
    let source = Arc::new(
        MemoryBodySource::new()
            .with_body(id, BodySide::Response, tail())
            .with_body(post_id, BodySide::Response, tail())
            .with_body(streaming_id, BodySide::Response, tail()),
    );
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    search.set_settings(SearchSettings {
        text: "method:GET needle".into(),
        ..SearchSettings::default()
    });
    assert!(!search.start_deep_search_with(&records, source.clone(), &context));
    preview(&mut search, &records, &context);
    assert!(!search.shows(id));
    assert!(search.shows(preview_id));
    assert!(!search.start_deep_search(&records, &Storage::unavailable(), &context));
    assert!(search.start_deep_search_with(&records, source, &context));
    assert_eq!(search.deep.progress(), Some((0, 1)));
    for lang in [Language::English, Language::Korean] {
        assert!(search.status_items(lang).iter().any(|item| {
            item.spinner && item.text == toolbar::deep_search_progress(lang, 0, 1)
        }));
        assert_status_drawn(&search, lang, &toolbar::deep_search_progress(lang, 0, 1));
    }
    update_until(&mut search, &records, &context, |search| {
        search.deep.summary().is_some()
    });
    assert_eq!(
        search.deep.summary(),
        Some(Counts {
            extra_matches: 1,
            ..Counts::default()
        })
    );
    assert!(search.shows(id));
    for lang in [Language::English, Language::Korean] {
        assert!(search.status_items(lang).iter().any(|item| {
            !item.spinner && item.text == toolbar::deep_search_summary(lang, 1, 0)
        }));
        assert_status_drawn(&search, lang, &toolbar::deep_search_summary(lang, 1, 0));
    }
    assert!(!search.shows(post_id));
    assert!(!search.shows(streaming_id));
    search.set_settings(search.settings.clone());
    assert!(search.shows(id));
    search.set_settings(SearchSettings {
        text: "method:GET needles".into(),
        ..SearchSettings::default()
    });
    assert!(!search.shows(id));
    search.apply();
    assert!(!search.shows(id));
    Ok(())
}

#[test]
fn distinguishes_an_absent_response_from_a_missing_stored_body() -> TestResult {
    let failed = ExchangeBuilder::http(Method::GET, "http://localhost/fail")?
        .request_body(tail(), BodyLifecycle::Complete)
        .fail(FailureStage::Response, "upstream closed")?;
    let missing = response(Method::GET, BodyLifecycle::Complete)?;
    let incomplete = response(Method::GET, BodyLifecycle::Complete)?;
    let source = Arc::new(
        MemoryBodySource::new()
            .with_body(failed.id(), BodySide::Request, tail())
            .with_outcome(
                incomplete.id(),
                BodySide::Response,
                ReadBodyOutcome::Incomplete,
            ),
    );
    let mut records = RecordList::new(3);
    for record in [failed, missing, incomplete] {
        let _ = records.push(record);
    }
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    preview(&mut search, &records, &context);
    assert!(search.start_deep_search_with(&records, source, &context));
    update_until(&mut search, &records, &context, |search| {
        search.deep.summary().is_some()
    });
    assert_eq!(
        search.deep.summary(),
        Some(Counts {
            extra_matches: 1,
            partly_stored: 1,
            missing: 1
        })
    );
    Ok(())
}

struct DelayedRead {
    entered: Sender<()>,
    release: Mutex<Receiver<()>>,
    crash: bool,
}

impl BodySource for DelayedRead {
    fn read(&self, _: &Exchange, side: BodySide, _: usize) -> ReadBodyOutcome {
        if side == BodySide::Request {
            let _ = self.entered.send(());
            let released = self
                .release
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .recv_timeout(TIMEOUT);
            if released.is_err() {
                return ReadBodyOutcome::Unavailable;
            }
            if self.crash {
                std::panic::resume_unwind(Box::new("injected body reader panic"));
            }
        }
        ReadBodyOutcome::Complete(tail().into_bytes())
    }
}

fn delayed(crash: bool) -> (Arc<DelayedRead>, Receiver<()>, Sender<()>) {
    let (entered, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    (
        Arc::new(DelayedRead {
            entered,
            release: Mutex::new(released),
            crash,
        }),
        waiting,
        release,
    )
}

#[test]
fn exits_running_or_pending_when_the_worker_panics() -> TestResult {
    let context = egui::Context::default();
    let mut records = RecordList::new(1);
    let _ = records.push(response(Method::GET, BodyLifecycle::Complete)?);
    for restart in [false, true] {
        let mut search = RequestSearch::new(&context);
        preview(&mut search, &records, &context);
        let (source, waiting, release) = delayed(true);
        assert!(search.start_deep_search_with(&records, source, &context));
        search.update(&records, &context);
        waiting.recv_timeout(TIMEOUT)?;
        if restart {
            for _ in 0..2 {
                search.cancel_deep_search();
                assert!(search.start_deep_search_with(
                    &records,
                    Arc::new(MemoryBodySource::new()),
                    &context
                ));
                search.update(&records, &context);
            }
            assert!(matches!(search.deep.phase, super::Phase::Pending(..)));
        }
        assert_eq!(search.deep.progress(), Some((0, 1)));
        release.send(())?;
        update_until(&mut search, &records, &context, |search| {
            search.deep.progress().is_none()
        });
        assert!(!search.deep.can_start());
        assert_eq!(
            search.deep_search_control(&records),
            Some(super::super::DeepSearchControl::Unavailable)
        );
        search.cancel_deep_search();
        assert_eq!(
            search.deep_search_control(&records),
            Some(super::super::DeepSearchControl::Unavailable)
        );
        assert!(!search.start_deep_search_with(
            &records,
            Arc::new(MemoryBodySource::new()),
            &context
        ));
        assert!(search.deep.summary().is_none());
    }
    Ok(())
}

#[test]
fn drops_late_results_after_cancellation_or_eviction() -> TestResult {
    let context = egui::Context::default();
    let record = response(Method::GET, BodyLifecycle::Complete)?;
    let id = record.id();
    for evict in [false, true] {
        let mut records = RecordList::new(1);
        let _ = records.push(record.clone());
        let mut search = RequestSearch::new(&context);
        preview(&mut search, &records, &context);
        let (source, waiting, release) = delayed(false);
        assert!(search.start_deep_search_with(&records, source, &context));
        search.update(&records, &context);
        waiting.recv_timeout(TIMEOUT)?;
        if evict {
            let _ = records.push(response(Method::GET, BodyLifecycle::Complete)?);
        } else {
            let mut settings = search.settings.clone();
            settings.scope = SearchScope::ResponseBody;
            search.set_settings(settings);
            assert!(search.deep.progress().is_none());
        }
        release.send(())?;
        if evict {
            update_until(&mut search, &records, &context, |search| {
                search.deep.summary().is_some()
            });
            assert_eq!(search.deep.summary(), Some(Counts::default()));
        } else {
            search.apply();
            search.update(&records, &context);
            assert!(search.deep.summary().is_none());
        }
        assert!(!search.shows(id));
    }
    Ok(())
}

#[test]
fn preview_inline_fallback_cannot_start_full_body_reads() -> TestResult {
    let context = egui::Context::default();
    let mut records = RecordList::new(1);
    let _ = records.push(response(Method::GET, BodyLifecycle::Complete)?);
    let mut search = RequestSearch::new(&context);
    search.backend = SearchBackend::Inline {
        reason: String::new(),
        cache: BodyCache::default(),
    };
    preview(&mut search, &records, &context);
    assert!(!search.start_deep_search_with(&records, Arc::new(MemoryBodySource::new()), &context));
    Ok(())
}

#[test]
fn cancellation_clears_received_matches_and_restores_the_start_action() -> TestResult {
    let context = egui::Context::default();
    let first = response(Method::GET, BodyLifecycle::Complete)?;
    let id = first.id();
    let mut records = RecordList::new(2);
    let _ = records.push(first);
    let _ = records.push(response(Method::GET, BodyLifecycle::Complete)?);
    let mut search = RequestSearch::new(&context);
    preview(&mut search, &records, &context);
    assert_eq!(
        search.deep_search_control(&records),
        Some(super::super::DeepSearchControl::Start)
    );
    let (source, waiting, release) = delayed(false);
    assert!(search.start_deep_search_with(&records, source, &context));
    assert_eq!(
        search.deep_search_control(&records),
        Some(super::super::DeepSearchControl::Cancel)
    );
    search.update(&records, &context);
    waiting.recv_timeout(TIMEOUT)?;
    release.send(())?;
    waiting.recv_timeout(TIMEOUT)?;
    update_until(&mut search, &records, &context, |search| search.shows(id));
    search.cancel_deep_search();
    assert!(!search.shows(id));
    assert!(search.deep.summary().is_none());
    assert_eq!(
        search.deep_search_control(&records),
        Some(super::super::DeepSearchControl::Start)
    );
    release.send(())?;
    assert!(search.start_deep_search_with(&records, Arc::new(MemoryBodySource::new()), &context));
    update_until(&mut search, &records, &context, |search| {
        search.deep.summary().is_some()
    });
    assert!(!search.shows(id));
    assert_eq!(
        search.deep.summary(),
        Some(Counts {
            missing: 2,
            ..Counts::default()
        })
    );
    Ok(())
}
