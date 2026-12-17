//! MPEG-DASH (MPD) parsing and archive-aware download planning.
//!
//! [`inspect_playback_session`] also accepts live windows and open templates
//! for capture-only recording. [`DashRepresentation::observed_segment`] matches
//! one observed request at a time without estimating the current live edge.
//!
//! The parser never performs I/O: it reads a bounded, non-resolving XML tree,
//! rejects DTDs, processing instructions, custom entities, `XInclude` and
//! `xlink`, and expands segment addressing only after the total segment count
//! across every representation has been checked against fixed limits.
//!
//! # Supported Static VOD Matrix
//!
//! | Feature | Status |
//! |---|---|
//! | Static (`@type="static"` or omitted), single `Period` MPD | Supported |
//! | Hierarchical `BaseURL` (`MPD`/`Period`/`AdaptationSet`/`Representation`) | Supported |
//! | `SegmentTemplate` (`$RepresentationID$`, `$Bandwidth$`, `$Number$`, `$Time$`, `%01d`..=`%09d`, `$$`) | Supported |
//! | `SegmentTemplate` with `SegmentTimeline` (incl. bounded `r="-1"`) or `@duration` | Supported |
//! | `SegmentList` with `Initialization@sourceURL` and `SegmentURL@media` (fMP4 / MPEG-TS) | Supported |
//! | Single-file representation: bare `Representation/BaseURL` or ISO-BMFF `SegmentBase` with in-file `@indexRange` / `Initialization@range` / `RepresentationIndex@range` (`DashSegmentRole::Whole`) | Supported |
//! | Separate video + optional audio, or muxed representation (fMP4 / MPEG-TS) | Supported |
//! | Dynamic (live) MPD, multiple `Period`s, `ContentProtection` (DRM), `xlink:href`, `EssentialProperty` | Rejected explicitly |
//! | `SegmentBase` with external `Initialization@sourceURL` or `RepresentationIndex@sourceURL`, or non-fMP4 byte ranges | Rejected explicitly |
//! | `BaseURL@byteRange`, `SegmentList` `SegmentURL@mediaRange`, `SegmentList`/`SegmentTemplate` `Initialization@range`, WebM | Rejected explicitly |
//! | Manual credentials origin | Pinned strictly to the selected MPD's normalized HTTPS origin when at least one missing segment shares that origin |

#![forbid(unsafe_code)]

mod download;
#[expect(
    clippy::redundant_pub_crate,
    reason = "internal parser modes must remain private outside this crate"
)]
mod mpd;
mod plan;

pub use download::{
    DashDownloadConfig, DashDownloadError, DashDownloadHandle, DashDownloadOutcome,
    DashDownloadPhase, DashDownloadProgress, DashDownloadSummary, DashResource, DashStartError,
    DashTrackProgress, start_dash_download, start_dash_download_with_manual,
};

pub use mpd::{
    DashContainer, DashExcluded, DashForbidden, DashLimit, DashManifest, DashParseError,
    DashRepresentation, DashSegment, DashSelection, DashSelectionError, DashTrackKind,
    DashUnsupported, MAX_MPD_BYTES, parse_mpd,
};
pub use plan::{
    DashDownloadPlan, DashInspectError, DashSegmentPlan, DashSegmentRole, DashSegmentSource,
    DashSessionPlan, DashTrackPlan, build_download_plan, inspect_dash_session,
    inspect_playback_session, is_dash_manifest_record,
};
