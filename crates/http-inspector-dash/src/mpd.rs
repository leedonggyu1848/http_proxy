//! Static MPD parsing into resolved, downloadable representations.

mod addressing;
mod duration;
mod error;
mod live;
mod model;
mod template;
mod xml;

use http_inspector_hls::HlsUrl;

use addressing::{Level, SegmentPlan, Target, UrlBudget};
use duration::{nanos_to_millis, parse_duration};
use xml::{Document, Element};

pub use error::{DashForbidden, DashLimit, DashParseError, DashUnsupported, MAX_MPD_BYTES};
pub use model::{
    DashContainer, DashExcluded, DashManifest, DashRepresentation, DashSegment, DashSelection,
    DashSelectionError, DashTrackKind,
};

use error::{MAX_REPRESENTATIONS, MAX_TOTAL_SEGMENTS};

const DASH_NAMESPACE: &str = "urn:mpeg:dash:schema:mpd:2011";
const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
const CENC_NAMESPACE: &str = "urn:mpeg:cenc:2013";
const VIDEO_CODECS: &[&str] = &[
    "avc1", "avc3", "hvc1", "hev1", "dvh1", "dvhe", "vp08", "vp09", "av01", "mp4v", "vvc1", "vvi1",
];
const AUDIO_CODECS: &[&str] = &[
    "mp4a", "ac-3", "ec-3", "ac-4", "opus", "flac", "mhm1", "mha1", "dtsc", "dtse", "dtsh", "dtsl",
    "mp3", ".mp3",
];

/// Parses a static, single-period MPD fetched from `manifest_url`.
///
/// Every segment URL is resolved against the `BaseURL` chain and checked;
/// representations whose addressing is unsupported are listed in
/// [`DashManifest::excluded`]. Whole-presentation blockers (live, multiple
/// periods, DRM, remote elements) and malformed input fail the parse.
pub fn parse_mpd(manifest_url: &HlsUrl, xml: &[u8]) -> Result<DashManifest, DashParseError> {
    parse_manifest(manifest_url, xml, ManifestUse::Manual).map(|(manifest, _)| manifest)
}

#[derive(Clone, Copy)]
pub(super) enum ManifestUse {
    Manual,
    Playback,
}

pub(super) fn parse_manifest(
    manifest_url: &HlsUrl,
    xml: &[u8],
    usage: ManifestUse,
) -> Result<(DashManifest, bool), DashParseError> {
    let doc = xml::parse_document(xml)?;
    let root = doc.root().ok_or(DashParseError::NotXml)?;
    let live = check_root(&doc, root)?;
    if live && matches!(usage, ManifestUse::Manual) {
        return Err(DashUnsupported::Dynamic.into());
    }
    let mut periods = doc.children(root, "Period");
    let period = periods.next().ok_or(DashParseError::Malformed("Period"))?;
    if periods.next().is_some() {
        return Err(DashUnsupported::MultiplePeriods.into());
    }
    if doc.children(period, "EssentialProperty").next().is_some() {
        return Err(DashUnsupported::EssentialProperty.into());
    }
    let presentation = root
        .attr("mediaPresentationDuration")
        .map(|raw| parse_duration(raw, "MPD@mediaPresentationDuration"))
        .transpose()?;
    let period_nanos = period_duration(period, presentation)?;
    let mpd_base = resolve_base(&doc, root, manifest_url)?;
    let period_base = resolve_base(&doc, period, &mpd_base)?;
    let period_level = Level::read(&doc, period)?;

    let representation_count: usize = doc
        .children(period, "AdaptationSet")
        .map(|set| doc.children(set, "Representation").count())
        .sum();
    if representation_count > MAX_REPRESENTATIONS {
        return Err(DashLimit::Representations.into());
    }

    let mut pending = Vec::new();
    let mut excluded = Vec::new();
    for (set_index, set) in doc.children(period, "AdaptationSet").enumerate() {
        let scope = SetScope {
            doc: &doc,
            set,
            set_index,
            period_level,
            live,
            period_base: &period_base,
            period_nanos,
        };
        scope.collect(&mut pending, &mut excluded)?;
    }
    let representations = expand_all(pending)?;
    if !representations.iter().any(|rep| rep.kind.is_primary()) {
        let reason = excluded
            .iter()
            .find(|ex| ex.kind.is_none_or(DashTrackKind::is_primary))
            .map_or(DashUnsupported::NoVideo, |ex| ex.reason);
        return Err(reason.into());
    }
    Ok((
        DashManifest {
            duration_ms: presentation.or(period_nanos).map(nanos_to_millis),
            representations,
            excluded,
        },
        live,
    ))
}

/// Root element, namespace, presentation type and document-wide blockers.
fn check_root(doc: &Document, root: &Element) -> Result<bool, DashParseError> {
    if root.name != "MPD" {
        return Err(DashParseError::Malformed("MPD"));
    }
    if root
        .namespace
        .as_deref()
        .is_some_and(|ns| ns != DASH_NAMESPACE)
    {
        return Err(DashParseError::Malformed("MPD namespace"));
    }
    for element in doc.all() {
        let is_dash_protection = (doc.is_root_namespace(element)
            || element.namespace.as_deref() == Some(DASH_NAMESPACE))
            && element.name == "ContentProtection";
        let is_cenc = element.namespace.as_deref() == Some(CENC_NAMESPACE)
            || element
                .attributes
                .iter()
                .any(|attr| attr.namespace.as_deref() == Some(CENC_NAMESPACE));
        if is_dash_protection || is_cenc {
            return Err(DashUnsupported::Protected.into());
        }
        if element
            .attributes
            .iter()
            .any(|attr| attr.namespace.as_deref() == Some(XLINK_NAMESPACE) && attr.local == "href")
        {
            return Err(DashUnsupported::Xlink.into());
        }
    }
    match root.attr("type").map(str::trim) {
        None | Some("static") => Ok(false),
        Some("dynamic") => Ok(true),
        Some(_) => Err(DashParseError::Malformed("MPD@type")),
    }
}

fn period_duration(
    period: &Element,
    presentation: Option<u64>,
) -> Result<Option<u64>, DashParseError> {
    if let Some(raw) = period.attr("duration") {
        return parse_duration(raw, "Period@duration").map(Some);
    }
    let start = period
        .attr("start")
        .map(|raw| parse_duration(raw, "Period@start"))
        .transpose()?
        .unwrap_or(0);
    presentation
        .map(|total| {
            total
                .checked_sub(start)
                .filter(|&duration| duration > 0)
                .ok_or(DashParseError::Malformed("Period@start"))
        })
        .transpose()
}

/// Applies the first `BaseURL` child of `element`, if any, to `base`.
fn resolve_base(
    doc: &Document,
    element: &Element,
    base: &HlsUrl,
) -> Result<HlsUrl, DashParseError> {
    let Some(child) = doc.children(element, "BaseURL").next() else {
        return Ok(base.clone());
    };
    if child.attr("byteRange").is_some() {
        return Err(DashUnsupported::ByteRange.into());
    }
    let reference = child.text.trim();
    if reference.is_empty() {
        return Err(DashParseError::Malformed("BaseURL"));
    }
    base.resolve(reference).map_err(|_| DashParseError::Url)
}

/// A representation whose addressing is validated but not yet expanded.
struct Pending<'a> {
    rep: DashRepresentation,
    plan: SegmentPlan<'a>,
    base: HlsUrl,
    period_nanos: Option<u64>,
    has_own_base_url: bool,
}

fn expand_all(pending: Vec<Pending<'_>>) -> Result<Vec<DashRepresentation>, DashParseError> {
    let total = pending.iter().try_fold(0u64, |total, item| {
        total
            .checked_add(item.plan.media_count())
            .and_then(|total| total.checked_add(u64::from(item.plan.has_init())))
            .filter(|&total| total <= MAX_TOTAL_SEGMENTS)
            .ok_or(DashLimit::TotalSegments)
    })?;
    debug_assert!(total <= MAX_TOTAL_SEGMENTS);
    let mut budget = UrlBudget::default();
    let mut out = Vec::with_capacity(pending.len());
    for item in pending {
        let Pending {
            mut rep,
            plan,
            base,
            period_nanos,
            has_own_base_url,
        } = item;
        let target = Target {
            id: &rep.id,
            bandwidth: rep.bandwidth,
            container: rep.container,
            base: &base,
            has_own_base_url,
            period_nanos,
        };
        let (init, segments) = addressing::expand(&plan, &base, target, &mut budget)?;
        rep.init = init;
        rep.segments = segments;
        out.push(rep);
    }
    Ok(out)
}

/// One `AdaptationSet` with the context its representations inherit.
struct SetScope<'a, 'b> {
    doc: &'a Document,
    set: &'a Element,
    set_index: usize,
    period_level: Level<'a>,
    live: bool,
    period_base: &'b HlsUrl,
    period_nanos: Option<u64>,
}

impl<'a> SetScope<'a, '_> {
    fn collect(
        &self,
        pending: &mut Vec<Pending<'a>>,
        excluded: &mut Vec<DashExcluded>,
    ) -> Result<(), DashParseError> {
        let doc = self.doc;
        let set = self.set;
        let components = component_types(doc, set);
        if doc.children(set, "EssentialProperty").next().is_some() {
            let kind = classify(set, None, &components).or_else(|| {
                doc.children(set, "Representation")
                    .find_map(|rep| classify(set, Some(rep), &components))
            });
            if let Some(kind) = kind {
                excluded.push(DashExcluded {
                    adaptation_set_index: self.set_index,
                    representation_index: None,
                    id: set.attr("id").map(str::to_owned),
                    kind: Some(kind),
                    reason: DashUnsupported::EssentialProperty,
                });
            }
            return Ok(());
        }
        let set_base = resolve_base(doc, set, self.period_base)?;
        let set_level = Level::read(doc, set)?;
        for (rep_index, rep) in doc.children(set, "Representation").enumerate() {
            let Some(kind) = classify(set, Some(rep), &components) else {
                continue;
            };
            let mut exclude = |reason| {
                excluded.push(DashExcluded {
                    adaptation_set_index: self.set_index,
                    representation_index: Some(rep_index),
                    id: rep.attr("id").map(str::to_owned),
                    kind: Some(kind),
                    reason,
                });
            };
            match self.representation(rep, rep_index, kind, set_level, &set_base) {
                Ok(item) => pending.push(item),
                Err(DashParseError::Unsupported(reason)) => exclude(reason),
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    fn representation(
        &self,
        rep: &'a Element,
        rep_index: usize,
        kind: DashTrackKind,
        set_level: Level<'a>,
        set_base: &HlsUrl,
    ) -> Result<Pending<'a>, DashParseError> {
        let doc = self.doc;
        let set = self.set;
        if doc.children(rep, "EssentialProperty").next().is_some() {
            return Err(DashUnsupported::EssentialProperty.into());
        }
        let inherited = |name: &str| rep.attr(name).or_else(|| set.attr(name));
        let mime_type = inherited("mimeType").map_or_default(str::trim);
        let container = container(mime_type)?;
        let id = rep
            .attr("id")
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .ok_or(DashParseError::Malformed("Representation@id"))?;
        let bandwidth = addressing::parse_u64(
            rep.attr("bandwidth")
                .ok_or(DashParseError::Malformed("Representation@bandwidth"))?,
            "Representation@bandwidth",
        )?;
        let base = resolve_base(doc, rep, set_base)?;
        let has_own_base_url = doc.children(rep, "BaseURL").next().is_some();
        let levels = [self.period_level, set_level, Level::read(doc, rep)?];
        let target = Target {
            id,
            bandwidth,
            container,
            base: &base,
            has_own_base_url,
            period_nanos: self.period_nanos,
        };
        let plan = addressing::plan(doc, &levels, target, self.live)?;
        let single_file = plan.is_single_file();
        let dimension = |name: &'static str| -> Result<Option<u32>, DashParseError> {
            inherited(name)
                .map(|raw| {
                    addressing::parse_u64(raw, name).and_then(|value| {
                        u32::try_from(value).map_err(|_| DashParseError::Malformed(name))
                    })
                })
                .transpose()
        };
        let label = doc
            .children(rep, "Label")
            .chain(doc.children(set, "Label"))
            .map(|label| label.text.trim())
            .find(|text| !text.is_empty())
            .map(str::to_owned);
        Ok(Pending {
            rep: DashRepresentation {
                adaptation_set_index: self.set_index,
                representation_index: rep_index,
                adaptation_set_id: set.attr("id").map(str::to_owned),
                id: id.to_owned(),
                kind,
                container,
                mime_type: mime_type.to_owned(),
                codecs: inherited("codecs").map(|c| c.trim().to_owned()),
                bandwidth,
                width: dimension("width")?,
                height: dimension("height")?,
                frame_rate: inherited("frameRate").map(|f| f.trim().to_owned()),
                language: inherited("lang").map(|l| l.trim().to_owned()),
                label,
                single_file,
                live_template: plan.live_template(target)?,
                init: None,
                segments: Vec::new(),
            },
            plan,
            base,
            period_nanos: self.period_nanos,
            has_own_base_url,
        })
    }
}

fn component_types<'a>(doc: &'a Document, set: &'a Element) -> Vec<&'a str> {
    doc.children(set, "ContentComponent")
        .filter_map(|component| component.attr("contentType"))
        .collect()
}

/// Track kind from `contentType`, `ContentComponent`, `codecs` and `mimeType`;
/// `None` for text, images and anything else that is not audio or video.
fn classify(set: &Element, rep: Option<&Element>, components: &[&str]) -> Option<DashTrackKind> {
    let attr = |name: &str| {
        rep.and_then(|rep| rep.attr(name))
            .or_else(|| set.attr(name))
    };
    let codecs = attr("codecs").unwrap_or_default();
    let codec_matches = |known: &[&str]| {
        codecs.split(',').any(|codec| {
            let codec = codec.trim().to_ascii_lowercase();
            known.iter().any(|prefix| codec.starts_with(prefix))
        })
    };
    let has_video = codec_matches(VIDEO_CODECS) || components.iter().any(|c| c.trim() == "video");
    let has_audio = codec_matches(AUDIO_CODECS) || components.iter().any(|c| c.trim() == "audio");
    let inferred = if has_video {
        Some("video")
    } else if has_audio {
        Some("audio")
    } else {
        None
    };
    let declared = attr("contentType")
        .map(str::trim)
        .or_else(|| attr("mimeType").and_then(|mime| mime.trim().split('/').next()))
        .or(inferred);
    match declared {
        Some("video") if has_audio && has_video => Some(DashTrackKind::Muxed),
        Some("video") => Some(DashTrackKind::Video),
        Some("audio") => Some(DashTrackKind::Audio),
        _ => None,
    }
}

fn container(mime_type: &str) -> Result<DashContainer, DashUnsupported> {
    let essence = mime_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match essence.as_str() {
        "video/mp4" | "audio/mp4" => Ok(DashContainer::Fmp4),
        "video/mp2t" => Ok(DashContainer::MpegTs),
        "video/webm" | "audio/webm" => Err(DashUnsupported::WebM),
        _ => Err(DashUnsupported::UnknownContainer),
    }
}

#[cfg(test)]
mod tests;
