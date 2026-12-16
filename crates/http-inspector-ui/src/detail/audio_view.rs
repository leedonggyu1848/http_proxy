//! Audio response bodies played in the Body tab, with a hexadecimal view of
//! the kept bytes.
//!
//! The in-memory preview keeps only a prefix of most bodies, so the whole file
//! is read from the body store on a background thread and decoded once to
//! check it and measure its length. Nothing plays until Play is pressed, and
//! playback stops as soon as the body is no longer shown.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use http_inspector_app::content::audio::{
    self, AUDIO_PLAYBACK_BYTES, AudioFormat, AudioInfo, AudioUnavailable,
};
use http_inspector_app::exchange::{
    BodyLifecycle, BodySide, BodySnapshot, Exchange, ReadBodyOutcome, RecordId,
};
use http_inspector_app::storage::Storage;

use crate::detail::audio_player::{Playback, PlaybackError};
use crate::detail::hex_view;
use crate::dialogs::background_task::{BackgroundTask, TaskPoll};
use crate::i18n::{self, Language};
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space};
use crate::workbench::controls;

/// How often the position is redrawn while playing.
const PLAYING_REPAINT: Duration = Duration::from_millis(200);

/// Which body the loaded clip belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ClipKey {
    record: RecordId,
    observed_bytes: u64,
    lifecycle: BodyLifecycle,
}

impl ClipKey {
    const fn of(record: RecordId, snapshot: &BodySnapshot) -> Self {
        Self {
            record,
            observed_bytes: snapshot.observed_bytes(),
            lifecycle: snapshot.lifecycle(),
        }
    }
}

/// A complete audio file that decoded without errors.
struct Clip {
    bytes: Arc<[u8]>,
    info: AudioInfo,
}

enum ClipState {
    Loading(BackgroundTask<Result<Clip, AudioUnavailable>>),
    Ready(Clip),
    Unavailable(AudioUnavailable),
}

/// How the selected audio body is shown.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum View {
    #[default]
    Player,
    Hex,
}

/// The player of the selected audio response body.
#[derive(Default)]
pub(crate) struct AudioPanel {
    clip: Option<(ClipKey, ClipState)>,
    playback: Option<Playback>,
    /// Where playback starts or resumes; follows the player while it plays.
    position: Duration,
    /// The position under the seek bar while it is dragged.
    scrub: Option<Duration>,
    /// Why the last Play did not start.
    play_error: Option<PlaybackError>,
    /// Virtualized Hex view loader for when the user switches to Hex.
    hex: hex_view::HexLoader,
    /// Whether the body was shown this frame.
    shown: bool,
}

/// Audio body inputs for [`AudioPanel::show`].
pub(super) struct AudioBody<'a> {
    pub(super) record: &'a Exchange,
    pub(super) snapshot: &'a BodySnapshot,
    /// The format `Content-Type` names, if it is playable.
    pub(super) declared: Option<AudioFormat>,
    pub(super) storage: &'a Storage,
    /// Whether the kept bytes still carry `Content-Encoding`.
    pub(super) encoded: bool,
}

impl AudioPanel {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        body: &AudioBody<'_>,
        file_hex: &mut bool,
        lang: Language,
    ) {
        self.shown = true;
        let key = ClipKey::of(body.record.id(), body.snapshot);
        if self.clip.as_ref().is_none_or(|(cached, _)| *cached != key) {
            self.stop();
            self.clip = Some((key, load(ui.ctx(), body)));
        }
        self.poll();

        let mut view = if *file_hex { View::Hex } else { View::Player };
        let detail = lang.detail();
        ui.horizontal(|ui| {
            controls::ghost_style(ui);
            ui.spacing_mut().item_spacing.x = Space::XS;
            for (option, label) in [(View::Player, detail.audio), (View::Hex, "Hex")] {
                if controls::ghost_toggle(ui, view == option, label, Layout::PANE_BUTTON_HEIGHT)
                    .clicked()
                {
                    view = option;
                }
            }
        });
        ui.add_space(Space::XS);
        match view {
            View::Hex => self.hex.show(
                ui,
                &hex_view::HexBody {
                    record: body.record,
                    side: BodySide::Response,
                    snapshot: body.snapshot,
                    storage: body.storage,
                    encoded: body.encoded,
                },
                "audio-body-hex",
                lang,
            ),
            View::Player => {
                self.hex.clear();
                self.show_player(ui, lang);
            }
        }
        *file_hex = view == View::Hex;
    }

    /// Stops playback unless the body was shown since the last call, so it
    /// ends when another request, tab, or view is picked. Call once a frame.
    pub(crate) fn finish_frame(&mut self) {
        self.hex.finish_frame();
        if !std::mem::take(&mut self.shown) {
            self.stop();
            // The decoded file can be large; load it again when shown.
            self.clip = None;
        }
    }

    /// Stops playback and rewinds.
    pub(crate) fn stop(&mut self) {
        self.playback = None;
        self.position = Duration::ZERO;
        self.scrub = None;
        self.play_error = None;
    }

    #[cfg(test)]
    pub(crate) const fn holds_clip(&self) -> bool {
        self.clip.is_some()
    }

    /// Stops playback and drops cached audio state owned by any deleted record.
    pub(crate) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        if self
            .clip
            .as_ref()
            .is_some_and(|(key, _)| removed.contains(&key.record))
        {
            self.stop();
            self.clip = None;
            self.position = Duration::ZERO;
            self.scrub = None;
            self.play_error = None;
            self.shown = false;
        }
        self.hex.records_removed(removed);
    }

    fn poll(&mut self) {
        if let Some((_, state)) = &mut self.clip
            && let ClipState::Loading(task) = state
        {
            let next = match task.poll() {
                TaskPoll::Pending => return,
                TaskPoll::Ready(Ok(Ok(clip))) => ClipState::Ready(clip),
                TaskPoll::Ready(Ok(Err(reason))) => ClipState::Unavailable(reason),
                TaskPoll::Ready(Err(_)) | TaskPoll::Disconnected => {
                    ClipState::Unavailable(AudioUnavailable::Unreadable)
                }
            };
            *state = next;
        }
        if self.playback.as_ref().is_some_and(Playback::finished) {
            self.stop();
        }
    }

    /// Draws the player, or one line on why there is none; the Hex toggle
    /// above shows the kept bytes either way.
    fn show_player(&mut self, ui: &mut egui::Ui, lang: Language) {
        let detail = lang.detail();
        let (clip, info) = match self.clip.as_ref().map(|(_, state)| state) {
            Some(ClipState::Ready(clip)) => (Arc::clone(&clip.bytes), clip.info),
            Some(ClipState::Loading(_)) | None => {
                ui.weak(detail.audio_loading);
                return;
            }
            Some(ClipState::Unavailable(reason)) => {
                let reason = *reason;
                let palette = Palette::of(ui);
                // Like the image view: a body that cannot be played yet or
                // here is a warning; bytes that fail to decode or read are an
                // error (S8, D2).
                let color = match reason {
                    AudioUnavailable::Receiving { .. }
                    | AudioUnavailable::EndedEarly
                    | AudioUnavailable::PartlyStored
                    | AudioUnavailable::TooLarge
                    | AudioUnavailable::Audio(audio::AudioError::Unsupported) => palette.warning,
                    AudioUnavailable::Encoding
                    | AudioUnavailable::Unreadable
                    | AudioUnavailable::Audio(audio::AudioError::Damaged(_)) => palette.error,
                };
                ui.colored_label(color, i18n::detail::audio_unavailable(lang, reason));
                return;
            }
        };
        if let Some(playback) = &self.playback {
            self.position = playback.position().min(info.duration);
            if !playback.is_paused() {
                ui.ctx().request_repaint_after(PLAYING_REPAINT);
            }
        }
        let playing = self
            .playback
            .as_ref()
            .is_some_and(|playback| !playback.is_paused());
        ui.horizontal(|ui| {
            let label = if playing { detail.pause } else { detail.play };
            // As wide as the wider label, so the seek bar does not move.
            let width = controls::button_width(ui, detail.play)
                .max(controls::button_width(ui, detail.pause));
            let button =
                egui::Button::new(label).min_size(egui::vec2(width, Layout::PANE_BUTTON_HEIGHT));
            if ui.add(button).clicked() {
                self.toggle(clip, info.format);
            }
            self.seek_bar(ui, &info, lang);
            let shown = self.scrub.unwrap_or(self.position);
            ui.label(
                egui::RichText::new(format!("{} / {}", clock(shown), clock(info.duration)))
                    .font(fonts::data())
                    .color(Palette::of(ui).text),
            );
            ui.label(
                egui::RichText::new(i18n::detail::audio_meta(lang, &info))
                    .font(fonts::status())
                    .color(Palette::of(ui).secondary),
            );
        });
        if let Some(error) = &self.play_error {
            let text = match error {
                PlaybackError::Device(_) => detail.audio_no_device.to_owned(),
                PlaybackError::Decode(_) => i18n::detail::audio_unavailable(
                    lang,
                    AudioUnavailable::Audio(audio::AudioError::Damaged(info.format)),
                ),
            };
            ui.colored_label(Palette::of(ui).error, text);
        }
    }

    /// Plays, pauses, or resumes.
    fn toggle(&mut self, bytes: Arc<[u8]>, format: AudioFormat) {
        if let Some(playback) = &self.playback {
            if playback.is_paused() {
                playback.resume();
            } else {
                playback.pause();
            }
            return;
        }
        match Playback::start(bytes, format, self.position) {
            Ok(playback) => {
                self.playback = Some(playback);
                self.play_error = None;
            }
            Err(error) => {
                tracing::warn!(%error, "audio playback did not start");
                self.play_error = Some(error);
            }
        }
    }

    fn seek_bar(&mut self, ui: &mut egui::Ui, info: &AudioInfo, lang: Language) {
        let total = info.duration.as_secs_f32();
        let mut seconds = self.scrub.unwrap_or(self.position).as_secs_f32();
        ui.spacing_mut().slider_width = (ui.available_width() - Layout::AUDIO_SEEK_RESERVED_WIDTH)
            .max(Layout::AUDIO_SEEK_MIN_WIDTH);
        let response = ui
            .add(egui::Slider::new(&mut seconds, 0.0..=total).show_value(false))
            .on_hover_text(lang.detail().audio_position);
        if !response.changed() && !response.drag_stopped() {
            return;
        }
        let target = Duration::try_from_secs_f32(seconds.max(0.0))
            .unwrap_or_default()
            .min(info.duration);
        if response.dragged() && !response.drag_stopped() {
            self.scrub = Some(target);
            return;
        }
        self.scrub = None;
        self.position = target;
        if let Some(playback) = &self.playback
            && !playback.seek(target)
        {
            tracing::warn!(?target, "audio seek failed");
        }
    }
}

/// Starts reading and checking the whole body, or says why it is not played.
fn load(context: &egui::Context, body: &AudioBody<'_>) -> ClipState {
    match body.snapshot.lifecycle() {
        BodyLifecycle::Streaming => {
            return ClipState::Unavailable(AudioUnavailable::Receiving {
                observed_bytes: body.snapshot.observed_bytes(),
            });
        }
        BodyLifecycle::Interrupted | BodyLifecycle::Cancelled => {
            return ClipState::Unavailable(AudioUnavailable::EndedEarly);
        }
        BodyLifecycle::Complete => {}
    }
    let exchange = body.record.clone();
    let storage = body.storage.clone();
    let declared = body.declared;
    ClipState::Loading(BackgroundTask::start("audio-body", context, move || {
        Ok(read_clip(&exchange, &storage, declared))
    }))
}

/// Reads the whole response body and decodes it once.
fn read_clip(
    exchange: &Exchange,
    storage: &Storage,
    declared: Option<AudioFormat>,
) -> Result<Clip, AudioUnavailable> {
    let outcome = storage.read(exchange, BodySide::Response, AUDIO_PLAYBACK_BYTES);
    let bytes: Arc<[u8]> = match outcome {
        ReadBodyOutcome::Complete(bytes) => Arc::from(bytes),
        ReadBodyOutcome::Incomplete => return Err(AudioUnavailable::PartlyStored),
        ReadBodyOutcome::TooLarge => return Err(AudioUnavailable::TooLarge),
        ReadBodyOutcome::DecodeFailed => return Err(AudioUnavailable::Encoding),
        ReadBodyOutcome::Unavailable | ReadBodyOutcome::NotFound => {
            return Err(AudioUnavailable::Unreadable);
        }
    };
    let info = audio::analyze(Arc::clone(&bytes), declared).map_err(AudioUnavailable::Audio)?;
    Ok(Clip { bytes, info })
}

/// `m:ss`, or `h:mm:ss` from one hour.
fn clock(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use http_inspector_app::content::audio::{AudioError, AudioFormat, AudioUnavailable};

    use super::clock;
    use crate::i18n::{Language, detail::audio_unavailable};

    #[test]
    fn formats_positions_as_a_clock() {
        assert_eq!(clock(Duration::ZERO), "0:00");
        assert_eq!(clock(Duration::from_millis(61_900)), "1:01");
        assert_eq!(clock(Duration::from_secs(3_725)), "1:02:05");
    }

    #[test]
    fn localizes_why_audio_is_not_played() {
        let damaged = AudioUnavailable::Audio(AudioError::Damaged(AudioFormat::Mp3));
        assert_eq!(
            audio_unavailable(Language::English, damaged),
            "The MP3 data is damaged and cannot be played."
        );
        assert_eq!(
            audio_unavailable(Language::Korean, damaged),
            "MP3 데이터가 손상되어 재생할 수 없습니다."
        );
        let receiving = AudioUnavailable::Receiving {
            observed_bytes: 4096,
        };
        assert_eq!(
            audio_unavailable(Language::English, receiving),
            "Playable when the body finishes (4096 bytes so far)."
        );
    }
}
