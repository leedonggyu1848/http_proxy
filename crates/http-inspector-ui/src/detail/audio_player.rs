//! Plays one decoded audio file on the default output device.

use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use http_inspector_app::content::audio::AudioFormat;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player};

/// Why playback could not start.
#[derive(Debug, thiserror::Error)]
pub(super) enum PlaybackError {
    #[error("no audio output device: {0}")]
    Device(#[from] rodio::DeviceSinkError),
    #[error("the audio could not be decoded: {0}")]
    Decode(#[from] rodio::decoder::DecoderError),
}

/// A file being played. Dropping it stops playback and closes the device.
pub(super) struct Playback {
    // Declared first so it is dropped before the device it plays on.
    player: Player,
    _device: MixerDeviceSink,
}

impl Playback {
    /// Opens the default output device and plays `bytes` from `start`.
    pub(super) fn start(
        bytes: Arc<[u8]>,
        format: AudioFormat,
        start: Duration,
    ) -> Result<Self, PlaybackError> {
        let byte_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let decoder = Decoder::builder()
            .with_data(Cursor::new(bytes))
            .with_byte_len(byte_len)
            .with_hint(format.extension())
            .with_seekable(true)
            .build()?;
        let mut device = DeviceSinkBuilder::open_default_sink()?;
        device.log_on_drop(false);
        let player = Player::connect_new(device.mixer());
        player.append(decoder);
        if !start.is_zero() {
            // A failed seek plays from the start, which the position shows.
            let _ = player.try_seek(start);
        }
        Ok(Self {
            player,
            _device: device,
        })
    }

    pub(super) fn pause(&self) {
        self.player.pause();
    }

    pub(super) fn resume(&self) {
        self.player.play();
    }

    pub(super) fn is_paused(&self) -> bool {
        self.player.is_paused()
    }

    /// Whether the file played to its end.
    pub(super) fn finished(&self) -> bool {
        self.player.empty()
    }

    pub(super) fn position(&self) -> Duration {
        self.player.get_pos()
    }

    /// Moves to `position`; returns `false` when the decoder cannot seek.
    pub(super) fn seek(&self, position: Duration) -> bool {
        self.player.try_seek(position).is_ok()
    }
}
