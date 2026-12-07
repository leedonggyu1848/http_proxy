//! Background body loader tests: loading state, selection changes, lifecycle
//! transitions, display limits, and decode errors.

use std::error::Error;
use std::io::Write;
use std::time::{Duration, Instant};

use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
use http::{HeaderValue, Method, StatusCode};
use http_inspector_app::exchange::{
    BodyLifecycle, Exchange, ExchangeBuilder, Outcome, ResponseFixture,
};
use http_inspector_app::storage::Storage;

use super::super::*;

fn gzip(bytes: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
}

fn response_exchange(
    path: &str,
    content_type: &'static str,
    encoding: Option<&'static str>,
    body: Vec<u8>,
    lifecycle: BodyLifecycle,
) -> Result<Exchange, Box<dyn Error>> {
    let mut fixture = ResponseFixture::new(StatusCode::OK)
        .header(CONTENT_TYPE, HeaderValue::from_static(content_type))
        .body(body, lifecycle);
    if let Some(enc) = encoding {
        fixture = fixture.header(CONTENT_ENCODING, HeaderValue::from_static(enc));
    }
    Ok(
        ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{path}"))?
            .respond(fixture)?,
    )
}

fn step(
    cache: &mut BodyViewCache,
    ctx: &egui::Context,
    exchange: &Exchange,
    storage: &Storage,
    mode: ViewMode,
    lang: Language,
) -> Result<(), String> {
    let Outcome::Response(response) = exchange.outcome() else {
        return Err("expected response exchange".to_owned());
    };
    let snapshot = response
        .body()
        .snapshot()
        .ok_or_else(|| "missing response snapshot".to_owned())?;
    let encodings: Vec<&str> = response.headers().get("content-encoding").collect();
    let body = ExchangeBody {
        record: exchange,
        side: BodySide::Response,
        snapshot: &snapshot,
        encodings: &encodings,
        media_type: response.media_type(),
        storage,
        search: None,
    };
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let _ = cache.prepare_exchange(ui, &body, mode, lang);
        let _ = cache.render(ui, BodySide::Response, mode, lang);
    });
    output.textures_delta.clear();
    Ok(())
}

/// The text and notices of a settled text view, drawn inline or row by row.
fn shown(cache: &BodyViewCache) -> Option<(&str, &[Notice])> {
    match &cache.response.shown {
        Some(Content::Ready { job, notices, .. }) => Some((job.text.as_str(), notices.as_slice())),
        Some(Content::Rows(rows)) => Some((rows.text.text(), rows.notices.as_slice())),
        _ => None,
    }
}

fn settle(
    cache: &mut BodyViewCache,
    ctx: &egui::Context,
    exchange: &Exchange,
    storage: &Storage,
    mode: ViewMode,
    lang: Language,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        step(cache, ctx, exchange, storage, mode, lang)?;
        if !cache.response.is_loading && !cache.response.loader.is_pending() {
            return Ok(());
        }
        std::thread::yield_now();
    }
    Err("background body load did not finish in time".to_owned())
}

#[test]
fn compressed_body_larger_than_8kib_shows_loading_then_decodes_full_text()
-> Result<(), Box<dyn Error>> {
    let tail = "UNIQUE_GZIP_TAIL_MARKER";
    let payload = format!(r#"{{"pad":"{}","tail":"{tail}"}}"#, "a".repeat(16 * 1024));
    let compressed = gzip(payload.as_bytes())?;
    let exchange = response_exchange(
        "big-gzip",
        "application/json",
        Some("gzip"),
        compressed,
        BodyLifecycle::Complete,
    )?;
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();

    // First frame starts the background worker and reports loading state.
    step(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Pretty,
        Language::English,
    )?;
    assert!(cache.response.is_loading);

    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Pretty,
        Language::English,
    )?;
    assert!(!cache.response.is_loading);
    match shown(&cache) {
        Some((text, notices)) => {
            assert!(text.contains(tail), "tail missing from full body");
            assert!(notices.is_empty(), "{notices:?}");
        }
        _ => return Err("expected Ready content after background load".into()),
    }
    assert_eq!(cache.response.loader.loads_started, 1);

    // Switching Pretty -> Raw -> Tree reuses LoadedRead without re-reading storage.
    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Raw,
        Language::English,
    )?;
    assert_eq!(cache.response.loader.loads_started, 1);
    match shown(&cache) {
        Some((text, _)) => assert!(text.contains(tail)),
        _ => return Err("expected Raw Ready content".into()),
    }

    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Tree,
        Language::English,
    )?;
    assert_eq!(cache.response.loader.loads_started, 1);
    assert!(matches!(&cache.response.shown, Some(Content::Tree { .. })));
    Ok(())
}

#[test]
fn switching_selection_while_loading_ignores_stale_background_result() -> Result<(), Box<dyn Error>>
{
    let first_payload = format!(r#"{{"which":"FIRST","pad":"{}"}}"#, "1".repeat(16 * 1024));
    let second_payload = format!(r#"{{"which":"SECOND","pad":"{}"}}"#, "2".repeat(16 * 1024));
    let first = response_exchange(
        "first",
        "application/json",
        Some("gzip"),
        gzip(first_payload.as_bytes())?,
        BodyLifecycle::Complete,
    )?;
    let second = response_exchange(
        "second",
        "application/json",
        Some("gzip"),
        gzip(second_payload.as_bytes())?,
        BodyLifecycle::Complete,
    )?;
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();

    // Start loading `first`, then immediately switch to `second` before polling `first`.
    step(
        &mut cache,
        &ctx,
        &first,
        &storage,
        ViewMode::Raw,
        Language::English,
    )?;
    assert!(cache.response.is_loading);

    settle(
        &mut cache,
        &ctx,
        &second,
        &storage,
        ViewMode::Raw,
        Language::English,
    )?;
    match shown(&cache) {
        Some((text, _)) => {
            assert!(text.contains("SECOND"));
            assert!(!text.contains("FIRST"));
        }
        _ => return Err("expected Ready content for second exchange".into()),
    }
    Ok(())
}

#[test]
fn lifecycle_change_from_streaming_to_complete_and_interrupted_reloads()
-> Result<(), Box<dyn Error>> {
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();

    let streaming_exchange = ExchangeBuilder::http(Method::GET, "http://fixture.test/stream")?
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
                .body(b"streaming-chunk".to_vec(), BodyLifecycle::Streaming),
        )?;

    step(
        &mut cache,
        &ctx,
        &streaming_exchange,
        &storage,
        ViewMode::Raw,
        Language::English,
    )?;
    // Streaming stays on the synchronous preview without launching a background load.
    assert!(!cache.response.is_loading);
    assert_eq!(cache.response.loader.loads_started, 0);
    match shown(&cache) {
        Some((_, notices)) => {
            assert_eq!(
                notices,
                &[Notice::warning("Still receiving; showing what arrived")]
            );
        }
        _ => return Err("expected streaming preview content".into()),
    }

    // An interrupted body triggers a background load and displays the Ended warning.
    let interrupted = response_exchange(
        "interrupted",
        "text/plain",
        None,
        b"interrupted-prefix".to_vec(),
        BodyLifecycle::Interrupted,
    )?;
    step(
        &mut cache,
        &ctx,
        &interrupted,
        &storage,
        ViewMode::Raw,
        Language::English,
    )?;
    assert!(cache.response.is_loading);
    assert_eq!(cache.response.loader.loads_started, 1);

    settle(
        &mut cache,
        &ctx,
        &interrupted,
        &storage,
        ViewMode::Raw,
        Language::English,
    )?;
    match shown(&cache) {
        Some((text, notices)) => {
            assert_eq!(text, "interrupted-prefix");
            assert_eq!(
                notices,
                &[Notice::warning("Ended early; showing what arrived")]
            );
        }
        _ => return Err("expected interrupted body content".into()),
    }
    Ok(())
}

#[test]
fn unavailable_store_truncated_preview_respects_view_limit() -> Result<(), Box<dyn Error>> {
    let exchange = response_exchange(
        "cut-preview",
        "text/plain",
        None,
        vec![b'x'; 12 * 1024],
        BodyLifecycle::Interrupted,
    )?;
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    cache.response.loader.limit_override = Some(4 * 1024);

    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Raw,
        Language::English,
    )?;
    match shown(&cache) {
        Some((text, notices)) => {
            assert_eq!(text.len(), 4 * 1024);
            assert_eq!(
                notices,
                &[
                    Notice::warning("Showing the first 8 KiB captured"),
                    Notice::warning("Showing the first 4 KiB; the body is larger"),
                ]
            );
        }
        _ => return Err("expected bounded preview fallback".into()),
    }
    Ok(())
}

#[test]
fn unavailable_store_decodes_truncated_gzip_preview() -> Result<(), Box<dyn Error>> {
    let mut state = 0x1234_5678_u32;
    let payload: Vec<u8> = (0..32 * 1024)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            32 + u8::try_from((state >> 24) % 95).unwrap_or_default()
        })
        .collect();
    let compressed = gzip(&payload)?;
    assert!(compressed.len() > 8 * 1024);
    let storage = Storage::unavailable();

    for lifecycle in [BodyLifecycle::Interrupted, BodyLifecycle::Cancelled] {
        let exchange = response_exchange(
            "cut-gzip-preview",
            "text/plain",
            Some("gzip"),
            compressed.clone(),
            lifecycle,
        )?;
        let ctx = egui::Context::default();
        let mut cache = BodyViewCache::default();
        settle(
            &mut cache,
            &ctx,
            &exchange,
            &storage,
            ViewMode::Raw,
            Language::English,
        )?;
        match shown(&cache) {
            Some((text, notices)) => {
                assert!(text.len() > 1024);
                assert!(
                    text.as_bytes()
                        .get(..1024)
                        .is_some_and(|prefix| payload.starts_with(prefix))
                );
                assert!(notices.iter().any(|notice| {
                    *notice == Notice::warning("Showing the first 8 KiB captured")
                }));
            }
            _ => return Err("expected decoded gzip preview fallback".into()),
        }
    }
    Ok(())
}

#[test]
fn too_large_from_storage_maps_to_display_limit_notice_in_en_and_ko() -> Result<(), Box<dyn Error>>
{
    let payload = "x".repeat(12 * 1024);
    let exchange = response_exchange(
        "over-limit",
        "text/plain",
        Some("gzip"),
        gzip(payload.as_bytes())?,
        BodyLifecycle::Complete,
    )?;
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    cache.response.loader.limit_override = Some(4 * 1024);

    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Raw,
        Language::English,
    )?;
    match shown(&cache) {
        Some((text, notices)) => {
            assert_eq!(text.len(), 4 * 1024);
            assert_eq!(
                notices,
                &[Notice::warning(
                    "Showing the first 4 KiB; the body is larger"
                )]
            );
        }
        _ => return Err("expected DisplayLimit English content".into()),
    }

    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Raw,
        Language::Korean,
    )?;
    match shown(&cache) {
        Some((_, notices)) => {
            assert_eq!(
                notices,
                &[Notice::warning("표시 상한으로 처음 4 KiB만 표시")]
            );
        }
        _ => return Err("expected DisplayLimit Korean content".into()),
    }
    Ok(())
}

#[test]
fn decode_failed_shows_localized_unavailable_message() -> Result<(), Box<dyn Error>> {
    let exchange = response_exchange(
        "unsupported-enc",
        "text/plain",
        Some("compress"),
        b"raw-bytes".to_vec(),
        BodyLifecycle::Complete,
    )?;
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();

    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Raw,
        Language::English,
    )?;
    assert!(matches!(
        &cache.response.shown,
        Some(Content::Unavailable(msg)) if msg.contains("Unsupported Content-Encoding")
    ));

    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Raw,
        Language::Korean,
    )?;
    assert!(matches!(
        &cache.response.shown,
        Some(Content::Unavailable(msg)) if msg.contains("지원하지 않는 Content-Encoding")
    ));
    Ok(())
}

#[test]
fn multi_megabyte_body_shows_every_row_and_lays_out_only_visible_rows() -> Result<(), Box<dyn Error>>
{
    let tail = "LAST_LINE_OF_TWO_MIB";
    let big_text = format!(
        "{}{tail}\n",
        "huge line sample data 0123456789\n".repeat(64 * 1024)
    );
    assert!(big_text.len() > 2 * 1024 * 1024);
    let text_exchange = response_exchange(
        "huge-text",
        "text/plain",
        Some("gzip"),
        gzip(big_text.as_bytes())?,
        BodyLifecycle::Complete,
    )?;
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut cache = BodyViewCache::default();

    settle(
        &mut cache,
        &ctx,
        &text_exchange,
        &storage,
        ViewMode::Pretty,
        Language::English,
    )?;
    match &cache.response.shown {
        Some(Content::Rows(rows)) => {
            assert_eq!(rows.text.text().len(), big_text.len());
            assert!(rows.notices.is_empty(), "{:?}", rows.notices);
            let last = rows.text.row_count() - 2;
            assert_eq!(rows.text.row_text(last), tail);
            let laid_out = rows.laid_out_rows.len();
            assert!(
                laid_out > 0 && laid_out < 64,
                "one frame laid out {laid_out} rows"
            );
        }
        _ => return Err("expected a row view for the 2 MiB body".into()),
    }

    let big_json = format!(
        r#"{{"pad":"{}"}}"#,
        "x".repeat(crate::detail::body_cache::FORMAT_BODY_LIMIT_BYTES + 4096)
    );
    let json_exchange = response_exchange(
        "huge-json",
        "application/json",
        Some("gzip"),
        gzip(big_json.as_bytes())?,
        BodyLifecycle::Complete,
    )?;
    settle(
        &mut cache,
        &ctx,
        &json_exchange,
        &storage,
        ViewMode::Pretty,
        Language::English,
    )?;
    match &cache.response.shown {
        Some(Content::Rows(rows)) => {
            assert_eq!(rows.text.text(), big_json);
            assert_eq!(rows.text.source_lines(), 1);
            assert!(rows.text.row_count() > 1, "a long line wraps into rows");
            assert_eq!(rows.notices.len(), 1);
            assert!(
                rows.notices
                    .first()
                    .is_some_and(|notice| notice.text.starts_with("Showing raw text"))
            );
        }
        _ => return Err("expected a Raw-fallback row view for huge JSON".into()),
    }
    Ok(())
}

#[test]
fn switching_mode_or_language_keeps_the_loaded_view_until_the_new_one_is_ready()
-> Result<(), Box<dyn Error>> {
    let payload = format!(r#"{{"pad":"{}","tail":"END"}}"#, "a".repeat(16 * 1024));
    let exchange = response_exchange(
        "switch",
        "application/json",
        Some("gzip"),
        gzip(payload.as_bytes())?,
        BodyLifecycle::Complete,
    )?;
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Pretty,
        Language::English,
    )?;
    for (mode, lang) in [
        (ViewMode::Raw, Language::English),
        (ViewMode::Raw, Language::Korean),
    ] {
        step(&mut cache, &ctx, &exchange, &storage, mode, lang)?;
        assert!(
            !cache.response.is_loading,
            "no loading line for {mode:?}/{lang:?}"
        );
        assert!(
            shown(&cache).is_some_and(|(text, _)| text.contains("END")),
            "the full body stays shown for {mode:?}/{lang:?}"
        );
        settle(&mut cache, &ctx, &exchange, &storage, mode, lang)?;
    }
    assert_eq!(cache.response.loader.loads_started, 1);
    Ok(())
}

#[test]
fn streaming_compressed_body_shows_one_receiving_notice() -> Result<(), Box<dyn Error>> {
    let payload = "streamed text 0123456789\n".repeat(2048);
    assert!(payload.len() > 8 * 1024);
    let exchange = response_exchange(
        "streaming-gzip",
        "text/plain",
        Some("gzip"),
        gzip(payload.as_bytes())?,
        BodyLifecycle::Streaming,
    )?;
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    for lang in [Language::English, Language::Korean] {
        step(&mut cache, &ctx, &exchange, &storage, ViewMode::Raw, lang)?;
        let notices = shown(&cache).map(|(_, notices)| notices.to_vec());
        let expected = match lang {
            Language::English => "Still receiving; showing what arrived",
            Language::Korean => "수신 중이며 지금까지 도착한 내용 표시",
        };
        assert_eq!(notices, Some(vec![Notice::warning(expected)]));
    }
    Ok(())
}

#[test]
fn settled_one_line_body_builds_nothing_on_later_frames() -> Result<(), Box<dyn Error>> {
    let payload = format!(
        r#"{{"pad":[{}0]}}"#,
        r#"{"id":12345,"name":"abc"},"#.repeat(100_000)
    );
    let exchange = response_exchange(
        "one-line",
        "application/json",
        Some("gzip"),
        gzip(payload.as_bytes())?,
        BodyLifecycle::Complete,
    )?;
    let storage = Storage::unavailable();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut cache = BodyViewCache::default();
    settle(
        &mut cache,
        &ctx,
        &exchange,
        &storage,
        ViewMode::Pretty,
        Language::English,
    )?;
    let Some(Content::Rows(rows)) = &cache.response.shown else {
        return Err("expected a row view".into());
    };
    let text = Arc::clone(&rows.text);
    let builds = cache.response.content_builds;
    for _ in 0..5 {
        step(
            &mut cache,
            &ctx,
            &exchange,
            &storage,
            ViewMode::Pretty,
            Language::English,
        )?;
    }
    assert_eq!(cache.response.content_builds, builds);
    assert_eq!(cache.response.loader.loads_started, 1);
    let Some(Content::Rows(rows)) = &cache.response.shown else {
        return Err("expected a row view".into());
    };
    assert!(
        Arc::ptr_eq(&rows.text, &text),
        "the row index is not rebuilt"
    );
    Ok(())
}
