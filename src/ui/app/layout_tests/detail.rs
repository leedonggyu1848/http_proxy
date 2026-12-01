//! Detail panel tests: inspector rows and the audio player.

use super::support::{
    DrawnText, capture_sample_exchanges, render_frame, render_settled, test_app, text_left,
    text_top,
};
use crate::ui::app::{InspectorApp, Layout};
use crate::ui::detail::detail_tabs::DetailTab;
use eframe::egui;
use std::time::Duration;
use tokio::time::timeout;

#[tokio::test]
async fn inspector_rows_follow_the_tree_grid_in_every_tab() -> Result<(), Box<dyn std::error::Error>>
{
    let exchanges = timeout(Duration::from_secs(5), capture_sample_exchanges()).await??;
    let mut app = test_app(egui::Context::default());
    for exchange in exchanges {
        app.requests.selected = Some(exchange.id());
        let _evicted = app.session.service.records_mut().push(exchange);
    }

    app.detail.tab = DetailTab::Headers;
    let drawn = render_settled(&mut app, Layout::WINDOW);
    for group in ["Query", "Request", "Response"] {
        text_top(&drawn, group)?;
    }
    // The result line names the status and HTTP version the server sent.
    text_top(&drawn, "200 OK · HTTP/1.1")?;
    // Query parameters are one-line key-value rows, one tree row apart.
    // One-line key-value rows are one tree row apart, and their colons
    // line up in one column after the keys.
    let colons: Vec<egui::Rect> = drawn
        .iter()
        .filter(|item| item.text == ":")
        .map(|item| item.rect)
        .take(4)
        .collect();
    assert_eq!(colons.len(), 4, "query parameter rows");
    for pair in colons.windows(2) {
        if let [a, b] = pair {
            assert!(
                (b.top() - a.top() - Layout::TREE_ROW_HEIGHT).abs() < 0.5,
                "rows {a:?} and {b:?} are not {} apart",
                Layout::TREE_ROW_HEIGHT
            );
            assert!((a.left() - b.left()).abs() < 0.5);
        }
    }

    app.detail.tab = DetailTab::Timing;
    let drawn = render_settled(&mut app, Layout::WINDOW);
    let connect = text_top(&drawn, "Connect")?;
    let total = text_top(&drawn, "Total")?;
    assert!(
        5.0f32
            .mul_add(-Layout::TREE_ROW_HEIGHT, total - connect)
            .abs()
            < 1.5,
        "six timing rows: {connect} to {total}"
    );
    // Times are right-aligned in one column of the inspector (the request
    // list left of it has its own Duration column).
    let connect_left = text_left(&drawn, "Connect")?;
    let rights: Vec<f32> = drawn
        .iter()
        .filter(|item| item.text.ends_with(" ms") && item.rect.left() > connect_left)
        .map(|item| item.rect.right())
        .collect();
    assert_eq!(rights.len(), 6, "times: {rights:?}");
    assert!(
        rights.windows(2).all(|pair| match pair {
            [a, b] => (a - b).abs() < 0.5,
            _ => true,
        }),
        "times are not right-aligned: {rights:?}"
    );

    app.detail.tab = DetailTab::Body;
    let drawn = render_settled(&mut app, Layout::WINDOW);
    for label in ["Request body", "Response body", "Pretty", "Raw", "Tree"] {
        text_top(&drawn, label)?;
    }
    // The raw viewer numbers its lines.
    assert!(drawn.iter().any(|item| item.text == "1"));
    Ok(())
}

/// Renders frames until `label` is drawn, letting background work finish.
fn render_until(app: &mut InspectorApp, label: &str) -> Result<Vec<DrawnText>, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        let (drawn, _) = render_frame(app, Layout::WINDOW, Vec::new());
        if drawn.iter().any(|item| item.text == label) {
            return Ok(drawn);
        }
        std::thread::yield_now();
    }
    Err(format!("{label:?} was never drawn"))
}

#[test]
fn audio_responses_show_a_player_or_why_they_cannot_play() -> Result<(), Box<dyn std::error::Error>>
{
    use http::header::CONTENT_TYPE;
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

    const MP3: &[u8] = include_bytes!("../../../../tests/fixtures/audio/tone.mp3");
    const OGG: &[u8] = include_bytes!("../../../../tests/fixtures/audio/tone.ogg");
    let respond = |path: &str, media: &'static str, body: &[u8], end: BodyLifecycle| {
        ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{path}"))?.respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, HeaderValue::from_static(media))
                .body(body, end),
        )
    };
    let (head, _) = MP3.split_at(40);
    let mut damaged = head.to_vec();
    damaged.extend(std::iter::repeat_n(0x5a, 2048));
    let (partial, _) = MP3.split_at(MP3.len() / 2);
    // Without a body store only the 8 KiB preview is kept.
    let mut long = MP3.to_vec();
    long.resize(16 * 1024, 0);
    let cases = [
        (
            respond("tone.mp3", "audio/mpeg", MP3, BodyLifecycle::Complete)?,
            "0:00 / 0:01",
        ),
        (
            respond("tone.ogg", "audio/ogg", OGG, BodyLifecycle::Complete)?,
            "This audio format cannot be played; only MP3 and WAV can.",
        ),
        (
            respond(
                "broken.mp3",
                "audio/mpeg",
                &damaged,
                BodyLifecycle::Complete,
            )?,
            "The MP3 data is damaged and cannot be played.",
        ),
        (
            respond("live.mp3", "audio/mpeg", partial, BodyLifecycle::Streaming)?,
            "Playable when the body finishes (1180 bytes so far).",
        ),
        (
            respond("cut.mp3", "audio/mpeg", partial, BodyLifecycle::Interrupted)?,
            "The audio body ended early, so it is not a complete file.",
        ),
        (
            respond("long.mp3", "audio/mpeg", &long, BodyLifecycle::Complete)?,
            "Only part of the audio body was kept, so it cannot be played.",
        ),
    ];
    let text = respond("notes.txt", "text/plain", b"plain", BodyLifecycle::Complete)?;
    let text_id = text.id();

    let mut app = test_app(egui::Context::default());
    app.detail.tab = DetailTab::Body;
    for (record, _) in &cases {
        let _evicted = app.session.service.records_mut().push(record.clone());
    }
    let _evicted = app.session.service.records_mut().push(text);
    for (record, expected) in &cases {
        app.requests.selected = Some(record.id());
        let drawn = render_until(&mut app, expected)?;
        text_top(&drawn, "Audio")?;
        text_top(&drawn, "Hex")?;
        assert!(
            text_top(&drawn, "Pretty").is_err(),
            "audio has no text view modes"
        );
        let playable = *expected == "0:00 / 0:01";
        assert_eq!(text_top(&drawn, "Play").is_ok(), playable, "{expected}");
        assert!(
            text_top(&drawn, "Show bytes as hex").is_err(),
            "Hex is the one raw view"
        );
        assert!(app.detail.widgets.holds_audio());
    }

    // Another request releases the player and the decoded file.
    app.requests.selected = Some(text_id);
    render_until(&mut app, "Pretty")?;
    assert!(!app.detail.widgets.holds_audio());
    Ok(())
}
