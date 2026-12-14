//! A timed result notice shared by the save flows.
//!
//! Callers keep the result in an `Option<ResultNotice<T>>` and draw it with
//! [`ResultNotice::show`] inside a toolbar notice row.

use std::time::{Duration, Instant};

use eframe::egui;

use crate::i18n::Language;
use crate::style::indicator;
use crate::style::tokens::Tone;

/// How long a plain success notice stays before it hides itself.
pub(super) const SUCCESS_NOTICE: Duration = Duration::from_secs(4);

/// A result shown until dismissed or, for a success, until it expires.
/// Failures and warnings stay until dismissed.
#[derive(Debug)]
pub(crate) struct ResultNotice<T> {
    body: T,
    sticky: bool,
    shown_at: Instant,
}

impl<T> ResultNotice<T> {
    /// A notice that hides itself after [`SUCCESS_NOTICE`] unless `sticky`.
    pub(crate) fn new(body: T, sticky: bool) -> Self {
        Self::at(body, sticky, Instant::now())
    }

    const fn at(body: T, sticky: bool, shown_at: Instant) -> Self {
        Self {
            body,
            sticky,
            shown_at,
        }
    }

    pub(crate) const fn body(&self) -> &T {
        &self.body
    }

    fn expired_at(&self, now: Instant) -> bool {
        !self.sticky && now.saturating_duration_since(self.shown_at) >= SUCCESS_NOTICE
    }

    /// Draws `text` with a close button and reports whether it was pressed.
    /// A plain success has no `tone` and so no dot; the others are marked.
    pub(crate) fn show(
        &self,
        ui: &mut egui::Ui,
        text: String,
        tone: Option<Tone>,
        lang: Language,
    ) -> bool {
        if !self.sticky {
            ui.ctx()
                .request_repaint_after(SUCCESS_NOTICE.saturating_sub(self.shown_at.elapsed()));
        }
        ui.horizontal_wrapped(|ui| {
            match tone {
                Some(tone) => {
                    indicator::dot_label(ui, tone, text);
                }
                None => {
                    ui.label(text);
                }
            }
            ui.small_button(lang.shared().dismiss).clicked()
        })
        .inner
    }
}

/// Clears `slot` once its notice has expired.
pub(crate) fn expire<T>(slot: &mut Option<ResultNotice<T>>) {
    expire_at(slot, Instant::now());
}

fn expire_at<T>(slot: &mut Option<ResultNotice<T>>, now: Instant) {
    if slot.as_ref().is_some_and(|notice| notice.expired_at(now)) {
        *slot = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_success_expires_after_the_notice_time_and_a_failure_does_not() {
        let start = Instant::now();
        let success = ResultNotice::at((), false, start);
        let failure = ResultNotice::at((), true, start);
        assert!(!success.expired_at(start + SUCCESS_NOTICE / 2));
        assert!(success.expired_at(start + SUCCESS_NOTICE));
        assert!(!failure.expired_at(start + SUCCESS_NOTICE * 100));
    }

    #[test]
    fn expire_keeps_a_fresh_notice_and_clears_a_stale_one() {
        let start = Instant::now();
        let mut slot = Some(ResultNotice::at((), false, start));
        expire_at(&mut slot, start);
        assert!(slot.is_some());
        expire_at(&mut slot, start + SUCCESS_NOTICE);
        assert!(slot.is_none());
    }
}
