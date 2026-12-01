//! Read-only text summary of the original exchange shown beside the replay
//! result.

use crate::ui::i18n::Language;
use http_inspector_app::exchange::Exchange;
use std::fmt::Write as _;

pub(super) fn summary(record: &Exchange, lang: Language) -> String {
    let mut text = format!(
        "{} {}\n",
        record.request().method(),
        record.request().target()
    );
    for field in record.request().headers().entries() {
        let _ = writeln!(text, "{}: {}", field.name(), field.value());
    }
    if let Some(body) = record.request().body() {
        append_body_preview(&mut text, body, lang);
        text.push('\n');
    }
    if let http_inspector_app::exchange::Outcome::Response(response) = record.outcome() {
        let status_label = lang.shared().status;
        let _ = writeln!(text, "{status_label} {}", response.status());
        for field in response.headers().entries() {
            let _ = writeln!(text, "{}: {}", field.name(), field.value());
        }
        append_body_preview(&mut text, response.body(), lang);
    } else {
        let _ = write!(
            text,
            "{}",
            crate::ui::requests::outcome_view::outcome_text(record.outcome(), lang).0
        );
    }
    text
}

fn append_body_preview(
    text: &mut String,
    preview: &http_inspector_app::exchange::BodyPreview,
    lang: Language,
) {
    let replay_text = lang.replay();
    if let Some(body) = preview.snapshot() {
        text.push_str(&String::from_utf8_lossy(body.bytes()));
        if !body.is_complete() {
            text.push_str(replay_text.partial_body_preview_suffix);
        }
    } else {
        text.push_str(replay_text.preview_updating);
    }
}
