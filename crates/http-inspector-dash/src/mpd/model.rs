//! Parsed manifest data model and selection rules.

use std::fmt;

use http_inspector_hls::HlsUrl;
use thiserror::Error;

use super::error::DashUnsupported;

/// Media carried by a representation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DashTrackKind {
    Video,
    Audio,
    /// Video and audio in the same segments.
    Muxed,
}

impl DashTrackKind {
    /// Reports whether this kind can be the primary (picture) track of a download.
    #[must_use]
    pub const fn is_primary(self) -> bool {
        matches!(self, Self::Video | Self::Muxed)
    }
}

/// Segment container format declared by `@mimeType`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DashContainer {
    /// ISO BMFF (`video/mp4`, `audio/mp4`), normally fragmented MP4.
    Fmp4,
    /// MPEG-2 transport stream (`video/mp2t`).
    MpegTs,
}

/// One addressable resource of a representation.
#[derive(Clone, Eq, PartialEq)]
pub struct DashSegment {
    /// Position among the representation's media segments, starting at 0. The
    /// initialization segment uses 0 as well; it is kept separately. An open
    /// template preserves the offset from the first declared media position.
    pub index: usize,
    pub url: HlsUrl,
    pub duration_ms: Option<u64>,
}

impl fmt::Debug for DashSegment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DashSegment")
            .field("index", &self.index)
            .field("duration_ms", &self.duration_ms)
            .finish_non_exhaustive()
    }
}

/// A supported representation with every segment URL resolved.
#[derive(Clone, Eq, PartialEq)]
pub struct DashRepresentation {
    /// Position of the parent `AdaptationSet` in the period, starting at 0.
    pub adaptation_set_index: usize,
    /// Position of this `Representation` in its `AdaptationSet`, starting at 0.
    pub representation_index: usize,
    pub adaptation_set_id: Option<String>,
    pub id: String,
    pub kind: DashTrackKind,
    pub container: DashContainer,
    pub mime_type: String,
    pub codecs: Option<String>,
    pub bandwidth: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<String>,
    pub language: Option<String>,
    pub label: Option<String>,
    /// True when the representation is one complete media file (`BaseURL` or
    /// in-file `SegmentBase`) rather than separate init/media segments.
    pub single_file: bool,
    pub init: Option<DashSegment>,
    pub(super) live_template: Option<super::live::LiveTemplate>,
    /// Ordered media segments. Open live templates start empty and can contain gaps.
    pub segments: Vec<DashSegment>,
}

impl DashRepresentation {
    /// Resources in download order, including the optional initialization segment.
    pub fn resources(&self) -> impl Iterator<Item = &DashSegment> {
        self.init.iter().chain(&self.segments)
    }

    /// Number of resources to fetch, including the initialization segment.
    #[must_use]
    pub fn resource_count(&self) -> usize {
        self.resources().count()
    }
}

impl fmt::Debug for DashRepresentation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DashRepresentation")
            .field("adaptation_set_index", &self.adaptation_set_index)
            .field("representation_index", &self.representation_index)
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("container", &self.container)
            .field("mime_type", &self.mime_type)
            .field("codecs", &self.codecs)
            .field("bandwidth", &self.bandwidth)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("language", &self.language)
            .field("single_file", &self.single_file)
            .field("has_init", &self.init.is_some())
            .field("segments", &self.segments.len())
            .finish_non_exhaustive()
    }
}

/// A representation (or whole adaptation set) the parser skipped, and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DashExcluded {
    pub adaptation_set_index: usize,
    /// `None` when the whole adaptation set was skipped.
    pub representation_index: Option<usize>,
    pub id: Option<String>,
    pub kind: Option<DashTrackKind>,
    pub reason: DashUnsupported,
}

/// A parsed static, single-period manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DashManifest {
    /// `MPD@mediaPresentationDuration`, or the period duration, in milliseconds.
    pub duration_ms: Option<u64>,
    /// Supported video, audio and muxed representations in document order.
    pub representations: Vec<DashRepresentation>,
    /// Video, audio and muxed representations that cannot be downloaded.
    pub excluded: Vec<DashExcluded>,
}

/// Chosen representations, as indices into [`DashManifest::representations`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DashSelection {
    /// A [`DashTrackKind::Video`] or [`DashTrackKind::Muxed`] representation.
    pub primary: usize,
    /// An optional [`DashTrackKind::Audio`] representation; must be `None` for muxed primaries.
    pub audio: Option<usize>,
}

/// Reason a [`DashSelection`] does not fit its manifest.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum DashSelectionError {
    #[error("selected representation does not exist")]
    OutOfRange,
    #[error("selected primary representation is not video")]
    NotPrimary,
    #[error("selected audio representation is not audio")]
    NotAudio,
    #[error("a muxed representation already carries audio")]
    AudioWithMuxed,
}

impl DashManifest {
    /// Video and muxed representations with their indices.
    pub fn primary_candidates(&self) -> impl Iterator<Item = (usize, &DashRepresentation)> {
        self.representations
            .iter()
            .enumerate()
            .filter(|(_, rep)| rep.kind.is_primary())
    }

    /// Audio-only representations with their indices.
    pub fn audio_candidates(&self) -> impl Iterator<Item = (usize, &DashRepresentation)> {
        self.representations
            .iter()
            .enumerate()
            .filter(|(_, rep)| rep.kind == DashTrackKind::Audio)
    }

    /// Highest-bandwidth separate video and audio when both exist, otherwise the
    /// highest-bandwidth muxed representation, otherwise the best video alone.
    ///
    /// Ties keep the earlier representation. Returns index 0 for an empty
    /// manifest, which [`parse_mpd`](super::parse_mpd) never produces.
    #[must_use]
    pub fn default_selection(&self) -> DashSelection {
        let best = |kind: DashTrackKind| {
            self.representations
                .iter()
                .enumerate()
                .filter(|(_, rep)| rep.kind == kind)
                .fold(None::<(usize, u64)>, |best, (index, rep)| match best {
                    Some((_, bandwidth)) if bandwidth >= rep.bandwidth => best,
                    _ => Some((index, rep.bandwidth)),
                })
                .map(|(index, _)| index)
        };
        let video = best(DashTrackKind::Video);
        let audio = best(DashTrackKind::Audio);
        match (video, audio, best(DashTrackKind::Muxed)) {
            (Some(video), Some(audio), _) => DashSelection {
                primary: video,
                audio: Some(audio),
            },
            (_, _, Some(muxed)) => DashSelection {
                primary: muxed,
                audio: None,
            },
            (video, _, None) => DashSelection {
                primary: video.unwrap_or_default(),
                audio: None,
            },
        }
    }

    /// Checks that `selection` names a primary and, optionally, a compatible audio representation.
    pub fn validate_selection(&self, selection: DashSelection) -> Result<(), DashSelectionError> {
        let primary = self
            .representations
            .get(selection.primary)
            .ok_or(DashSelectionError::OutOfRange)?;
        if !primary.kind.is_primary() {
            return Err(DashSelectionError::NotPrimary);
        }
        let Some(audio) = selection.audio else {
            return Ok(());
        };
        let audio = self
            .representations
            .get(audio)
            .ok_or(DashSelectionError::OutOfRange)?;
        if audio.kind != DashTrackKind::Audio {
            return Err(DashSelectionError::NotAudio);
        }
        if primary.kind == DashTrackKind::Muxed {
            return Err(DashSelectionError::AudioWithMuxed);
        }
        Ok(())
    }
}
