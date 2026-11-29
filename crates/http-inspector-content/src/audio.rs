//! The audio file an audio body holds: its format, length, and whether it
//! can be played.

use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use http_inspector_exchange::MediaType;
use symphonia::core::audio::Channels;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Most decoded bytes an audio body may have to be played in the inspector.
pub const AUDIO_PLAYBACK_BYTES: usize = 64 * 1024 * 1024;

/// Decode errors after which a file is reported damaged without reading on.
const MAX_DECODE_ERRORS: u32 = 1;

/// An audio format the inspector can play.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AudioFormat {
    /// MPEG audio layer III.
    Mp3,
    /// RIFF WAVE with PCM samples.
    Wav,
}

impl AudioFormat {
    /// Every format, in the order they are documented.
    pub const ALL: [Self; 2] = [Self::Mp3, Self::Wav];

    /// Names the format of a media type, or `None` when it cannot be played.
    #[must_use]
    pub fn from_media_type(media_type: &MediaType) -> Option<Self> {
        let essence = media_type.essence();
        Self::ALL
            .into_iter()
            .find(|format| format.media_types().contains(&essence))
    }

    /// Recognizes the format from the leading bytes of a decoded body: an
    /// `ID3v2` tag or an MPEG layer III frame header, or a RIFF WAVE header.
    #[must_use]
    pub fn from_signature(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"ID3") {
            return Some(Self::Mp3);
        }
        if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE".as_slice()) {
            return Some(Self::Wav);
        }
        match bytes {
            // 11 sync bits, then any MPEG version and layer III.
            [0xff, second, ..] if second & 0xe0 == 0xe0 && second & 0x06 == 0x02 => Some(Self::Mp3),
            _ => None,
        }
    }

    /// Short display name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mp3 => "MP3",
            Self::Wav => "WAV",
        }
    }

    /// The media types that name this format.
    #[must_use]
    pub const fn media_types(self) -> &'static [&'static str] {
        match self {
            Self::Mp3 => &["audio/mpeg", "audio/mp3", "audio/mpeg3", "audio/x-mpeg"],
            Self::Wav => &["audio/wav", "audio/wave", "audio/x-wav", "audio/vnd.wave"],
        }
    }

    /// The file extension decoders take as a format hint.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
        }
    }
}

/// Whether a body of `media_type` is audio, shown as a player rather than as
/// text even when its format cannot be played.
#[must_use]
pub fn is_audio(media_type: &MediaType) -> bool {
    media_type.kind() == "audio" || AudioFormat::from_media_type(media_type).is_some()
}

/// What a whole decode of an audio file found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioInfo {
    pub format: AudioFormat,
    /// Length of the decoded samples.
    pub duration: Duration,
    /// Samples per second per channel.
    pub sample_rate: u32,
    pub channels: usize,
}

/// Why an audio file cannot be played.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AudioError {
    /// Neither the bytes nor `Content-Type` name a playable format, or the
    /// file uses a codec the decoder does not have.
    #[error("This audio format cannot be played.")]
    Unsupported,
    /// The file starts like `format` but its frames cannot be decoded.
    #[error("The {} data is damaged and cannot be played.", .0.name())]
    Damaged(AudioFormat),
}

/// Why an audio body is not played, in the order the checks run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioUnavailable {
    /// The body is still arriving.
    Receiving { observed_bytes: u64 },
    /// The body was interrupted or cancelled.
    EndedEarly,
    /// The body finished, but the capture kept only part of it.
    PartlyStored,
    /// The decoded body is larger than [`AUDIO_PLAYBACK_BYTES`].
    TooLarge,
    /// `Content-Encoding` could not be removed.
    Encoding,
    /// The stored body could not be read.
    Unreadable,
    /// The file itself cannot be played.
    Audio(AudioError),
}

/// Decodes every frame of `bytes` to find its length, and fails when the
/// format cannot be played or any frame cannot be decoded.
///
/// The format comes from the leading bytes, or from `declared` when they have
/// no known signature. Reads the whole file, so call it off the UI thread.
pub fn analyze(bytes: Arc<[u8]>, declared: Option<AudioFormat>) -> Result<AudioInfo, AudioError> {
    let format = AudioFormat::from_signature(&bytes)
        .or(declared)
        .ok_or(AudioError::Unsupported)?;
    let damaged = AudioError::Damaged(format);
    let source = MediaSourceStream::new(
        Box::new(Cursor::new(bytes)),
        MediaSourceStreamOptions::default(),
    );
    let mut hint = Hint::new();
    hint.with_extension(format.extension());
    let mut probed = symphonia::default::get_probe()
        .format(
            &hint,
            source,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| damaged)?;
    let track = probed.format.default_track().ok_or(damaged)?;
    let track_id = track.id;
    let mut sample_rate = track.codec_params.sample_rate;
    let mut channels = track.codec_params.channels.map(Channels::count);
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| AudioError::Unsupported)?;

    let mut frames: u64 = 0;
    let mut errors = 0;
    loop {
        let packet = match probed.format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(_) => return Err(damaged),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buffer) => {
                let spec = buffer.spec();
                sample_rate = Some(spec.rate);
                channels = Some(spec.channels.count());
                frames += u64::try_from(buffer.frames()).unwrap_or(u64::MAX);
            }
            Err(SymphoniaError::DecodeError(_)) => {
                errors += 1;
                if errors >= MAX_DECODE_ERRORS {
                    return Err(damaged);
                }
            }
            Err(_) => return Err(damaged),
        }
    }
    let sample_rate = sample_rate.filter(|&rate| rate > 0).ok_or(damaged)?;
    if frames == 0 {
        return Err(damaged);
    }
    Ok(AudioInfo {
        format,
        duration: frames_duration(frames, sample_rate),
        sample_rate,
        channels: channels.unwrap_or(1),
    })
}

/// The time `frames` samples per channel take at `sample_rate`.
fn frames_duration(frames: u64, sample_rate: u32) -> Duration {
    let nanos = u128::from(frames) * 1_000_000_000 / u128::from(sample_rate);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use http_inspector_exchange::MediaType;

    use super::{AudioError, AudioFormat, analyze, is_audio};

    const MP3: &[u8] = include_bytes!("../../../tests/fixtures/audio/tone.mp3");
    const WAV: &[u8] = include_bytes!("../../../tests/fixtures/audio/tone.wav");
    const OGG: &[u8] = include_bytes!("../../../tests/fixtures/audio/tone.ogg");

    fn media(value: &str) -> Option<MediaType> {
        MediaType::parse(value)
    }

    #[test]
    fn names_formats_from_media_types_and_signatures() {
        let mpeg = media("audio/mpeg").map(|media| AudioFormat::from_media_type(&media));
        assert_eq!(mpeg, Some(Some(AudioFormat::Mp3)));
        let wav = media("Audio/X-WAV; codecs=1").map(|media| AudioFormat::from_media_type(&media));
        assert_eq!(wav, Some(Some(AudioFormat::Wav)));
        let ogg = media("audio/ogg").map(|media| AudioFormat::from_media_type(&media));
        assert_eq!(ogg, Some(None));
        assert!(media("audio/ogg").is_some_and(|media| is_audio(&media)));
        assert!(!media("video/mp4").is_some_and(|media| is_audio(&media)));

        assert_eq!(AudioFormat::from_signature(MP3), Some(AudioFormat::Mp3));
        assert_eq!(AudioFormat::from_signature(WAV), Some(AudioFormat::Wav));
        assert_eq!(
            AudioFormat::from_signature(&[0xff, 0xfb, 0x90, 0x00]),
            Some(AudioFormat::Mp3)
        );
        // ADTS AAC shares the sync bits but names layer 0.
        assert_eq!(AudioFormat::from_signature(&[0xff, 0xf1, 0x50, 0x80]), None);
        assert_eq!(AudioFormat::from_signature(OGG), None);
    }

    #[test]
    fn measures_mp3_and_wav_by_decoding_every_frame() -> Result<(), AudioError> {
        let mp3 = analyze(Arc::from(MP3), None)?;
        assert_eq!(mp3.format, AudioFormat::Mp3);
        assert_eq!(mp3.sample_rate, 16_000);
        assert_eq!(mp3.channels, 1);
        // The encoder pads the last frame.
        assert!(
            (Duration::from_millis(1000)..Duration::from_millis(1200)).contains(&mp3.duration),
            "{:?}",
            mp3.duration
        );

        let wav = analyze(Arc::from(WAV), Some(AudioFormat::Mp3));
        assert!(
            wav.is_ok_and(
                |wav| wav.format == AudioFormat::Wav && wav.duration == Duration::from_millis(250)
            ),
            "the signature wins over Content-Type"
        );
        Ok(())
    }

    #[test]
    fn rejects_unsupported_and_damaged_files() {
        assert_eq!(analyze(Arc::from(OGG), None), Err(AudioError::Unsupported));
        assert_eq!(
            analyze(Arc::from(b"not audio".as_slice()), None),
            Err(AudioError::Unsupported)
        );
        assert_eq!(
            analyze(Arc::from(b"not audio".as_slice()), Some(AudioFormat::Mp3)),
            Err(AudioError::Damaged(AudioFormat::Mp3))
        );
        let (head, _) = MP3.split_at(40);
        let mut damaged = head.to_vec();
        damaged.extend(
            (0..4096_u32).flat_map(|index| index.wrapping_mul(2_654_435_761).to_le_bytes()),
        );
        assert_eq!(
            analyze(Arc::from(damaged), None),
            Err(AudioError::Damaged(AudioFormat::Mp3))
        );
        let (wav_header, _) = WAV.split_at(44);
        assert_eq!(
            analyze(Arc::from(wav_header), None),
            Err(AudioError::Damaged(AudioFormat::Wav))
        );
    }
}
