//! Shared outcome presentation for the request list, details, and search.

use http_inspector_app::exchange::{Exchange, Outcome, TunnelState};

use crate::i18n::{Language, requests};
use crate::tone::Tone;

/// Orders responses by status code, then every other outcome after them.
#[must_use]
pub const fn status_rank(outcome: &Outcome) -> (u8, u16) {
    match outcome {
        Outcome::Response(response) => (0, response.status().as_u16()),
        Outcome::InFlight => (1, 0),
        Outcome::Tunnel(_) => (2, 0),
        Outcome::InspectionEstablished => (3, 0),
        Outcome::Failed { .. } => (4, 0),
        Outcome::Cancelled => (5, 0),
        Outcome::Incomplete => (6, 0),
    }
}

/// Short status text and the tone of an exceptional outcome.
#[must_use]
pub fn outcome_text(outcome: &Outcome, lang: Language) -> (String, Option<Tone>) {
    (
        requests::outcome_short_text(lang, outcome),
        outcome_tone(outcome),
    )
}

/// Tone of an exceptional outcome: 4xx, cancelled, and incomplete
/// exchanges need attention; 5xx and failed connections or tunnels failed.
///
/// Normal outcomes (1xx–3xx, pending, open or closed tunnels) have no tone
/// and use the default text color.
#[must_use]
pub fn outcome_tone(outcome: &Outcome) -> Option<Tone> {
    match outcome {
        Outcome::InFlight | Outcome::InspectionEstablished => None,
        Outcome::Response(response) => match response.status().as_u16() {
            400..=499 => Some(Tone::Warning),
            500..=599 => Some(Tone::Danger),
            _ => None,
        },
        Outcome::Tunnel(tunnel) => match tunnel.snapshot().state() {
            TunnelState::Open | TunnelState::Closed => None,
            TunnelState::Failed { .. } => Some(Tone::Danger),
            TunnelState::Incomplete => Some(Tone::Warning),
        },
        Outcome::Failed { .. } => Some(Tone::Danger),
        Outcome::Cancelled | Outcome::Incomplete => Some(Tone::Warning),
    }
}

/// Plain-language class of an HTTP status code, so that success and error do
/// not depend on the status color alone.
#[must_use]
pub const fn status_class(code: u16, lang: Language) -> &'static str {
    requests::outcome_status_class(lang, code)
}

/// Status text with the response class appended, for tooltips and screen
/// readers. Other outcomes already name their state in the text.
#[must_use]
pub fn outcome_summary(outcome: &Outcome, lang: Language) -> String {
    let text = requests::outcome_short_text(lang, outcome);
    match outcome {
        Outcome::Response(response) => {
            format!(
                "{text} ({})",
                status_class(response.status().as_u16(), lang)
            )
        }
        _ => text,
    }
}

/// Status text of the inspector's result line and the tone of an
/// exceptional outcome.
///
/// A response shows the reason phrase as the server sent it and the HTTP
/// version it answered with. When versions differ, it also shows the client
/// version; other outcomes show the same text as the request list.
#[must_use]
pub fn detail_status(record: &Exchange, lang: Language) -> (String, Option<Tone>) {
    (
        requests::record_detail_text(lang, record),
        outcome_tone(record.outcome()),
    )
}

#[must_use]
pub const fn timing_label(outcome: &Outcome, lang: Language) -> &'static str {
    requests::outcome_timing_label(lang, outcome)
}

/// Converts a duration to milliseconds for UI timing displays.
#[must_use]
pub fn elapsed_millis(duration: std::time::Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

#[cfg(test)]
mod tests;
