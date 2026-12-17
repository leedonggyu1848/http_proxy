//! Segment addressing: inheritance across levels, counting, and URL expansion.
//!
//! Counting ([`SegmentPlan::media_count`]) is pure arithmetic, so the caller
//! can check the total across all representations before any URL is built.

use http_inspector_hls::HlsUrl;

use super::duration::nanos_to_millis;
use super::error::{
    DashLimit, DashParseError, DashUnsupported, MAX_SEGMENTS_PER_REPRESENTATION,
    MAX_TIMELINE_ENTRIES, MAX_TOTAL_URL_BYTES, MAX_URL_BYTES,
};
use super::live::{LiveTemplate, OpenRun};
use super::model::{DashContainer, DashSegment};
use super::template::{self, TemplateValues};
use super::xml::{Document, Element};

const NANOS_PER_SECOND: u128 = 1_000_000_000;

/// `SegmentBase`, `SegmentList` and `SegmentTemplate` declared at one level
/// (Period, `AdaptationSet` or Representation).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Level<'a> {
    base: Option<&'a Element>,
    list: Option<&'a Element>,
    template: Option<&'a Element>,
}

impl<'a> Level<'a> {
    pub(super) fn read(doc: &'a Document, element: &'a Element) -> Result<Self, DashParseError> {
        let level = Self {
            base: doc.single_child(element, "SegmentBase")?,
            list: doc.single_child(element, "SegmentList")?,
            template: doc.single_child(element, "SegmentTemplate")?,
        };
        let declared = [level.base, level.list, level.template]
            .iter()
            .filter(|e| e.is_some())
            .count();
        if declared > 1 {
            return Err(DashParseError::Malformed("segment addressing"));
        }
        Ok(level)
    }

    const fn get(self, kind: Kind) -> Option<&'a Element> {
        match kind {
            Kind::Base => self.base,
            Kind::List => self.list,
            Kind::Template => self.template,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Base,
    List,
    Template,
}

/// Run of equal-duration timeline segments.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Run {
    start: u64,
    duration: u64,
    count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Layout {
    /// `@duration` based numbering over the period duration.
    Duration {
        duration: u64,
        count: u64,
        last_nanos: u64,
    },
    Timeline(Vec<Run>),
    Observed(OpenRun),
}

/// Validated addressing for one representation, before URL expansion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum SegmentPlan<'a> {
    Template {
        media: &'a str,
        init: Option<&'a str>,
        timescale: u64,
        start_number: u64,
        layout: Layout,
    },
    List {
        init: Option<&'a str>,
        media: Vec<&'a str>,
        duration_ms: Option<u64>,
    },
    /// The representation's `BaseURL` is one complete media file.
    Single,
}

/// Representation facts addressing depends on.
#[derive(Clone, Copy, Debug)]
pub(super) struct Target<'a> {
    pub(super) id: &'a str,
    pub(super) bandwidth: u64,
    pub(super) container: DashContainer,
    pub(super) base: &'a HlsUrl,
    /// The Representation itself declares a `BaseURL`.
    pub(super) has_own_base_url: bool,
    /// Period duration, required for `@duration` and open-ended timelines.
    pub(super) period_nanos: Option<u64>,
}

/// Picks the addressing kind declared across levels and validates it.
pub(super) fn plan<'a>(
    doc: &'a Document,
    levels: &[Level<'a>],
    target: Target<'_>,
    live: bool,
) -> Result<SegmentPlan<'a>, DashParseError> {
    let has_template = levels.iter().any(|l| l.template.is_some());
    let has_list = levels.iter().any(|l| l.list.is_some());
    let has_base = levels.iter().any(|l| l.base.is_some());
    if usize::from(has_template) + usize::from(has_list) + usize::from(has_base) > 1 {
        return Err(DashParseError::Malformed("segment addressing"));
    }
    let elements = |kind: Kind| -> Vec<&'a Element> {
        levels.iter().rev().filter_map(|l| l.get(kind)).collect()
    };
    if has_template {
        plan_template(
            doc,
            &elements(Kind::Template),
            target,
            live && target.period_nanos.is_none(),
        )
    } else if has_list {
        plan_list(doc, &elements(Kind::List), target)
    } else if has_base {
        plan_single(doc, &elements(Kind::Base), target)
    } else {
        plan_single(doc, &[], target)
    }
}

/// First value of `name` on the deepest element that declares it.
fn inherited<'a>(elements: &[&'a Element], name: &str) -> Option<&'a str> {
    elements.iter().find_map(|element| element.attr(name))
}

/// The deepest child named `name` among `elements`.
fn inherited_child<'a>(
    doc: &'a Document,
    elements: &[&'a Element],
    name: &'static str,
) -> Result<Option<&'a Element>, DashParseError> {
    for element in elements {
        if let Some(child) = doc.single_child(element, name)? {
            return Ok(Some(child));
        }
    }
    Ok(None)
}

/// `Initialization@sourceURL`; byte ranges are refused.
fn initialization<'a>(
    doc: &'a Document,
    elements: &[&'a Element],
) -> Result<Option<&'a str>, DashParseError> {
    let Some(init) = inherited_child(doc, elements, "Initialization")? else {
        return Ok(None);
    };
    if init.attr("range").is_some() {
        return Err(DashUnsupported::ByteRange.into());
    }
    init.attr("sourceURL")
        .map(Some)
        .ok_or(DashParseError::Malformed("Initialization@sourceURL"))
}

pub(super) fn parse_u64(raw: &str, field: &'static str) -> Result<u64, DashParseError> {
    let raw = raw.trim();
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(DashParseError::Malformed(field));
    }
    raw.parse().map_err(|_| DashParseError::Malformed(field))
}

fn positive(raw: Option<&str>, field: &'static str) -> Result<Option<u64>, DashParseError> {
    raw.map(|raw| parse_u64(raw, field))
        .transpose()?
        .map(|value| {
            if value == 0 {
                Err(DashParseError::Malformed(field))
            } else {
                Ok(value)
            }
        })
        .transpose()
}

fn plan_template<'a>(
    doc: &'a Document,
    elements: &[&'a Element],
    target: Target<'_>,
    open: bool,
) -> Result<SegmentPlan<'a>, DashParseError> {
    let media = inherited(elements, "media").ok_or(DashUnsupported::MissingAddressing)?;
    let used = template::inspect(media)?;
    let child_init = initialization(doc, elements)?;
    let init = inherited(elements, "initialization").or(child_init);
    if let Some(init) = init {
        let init_use = template::inspect(init)?;
        if init_use.number || init_use.time {
            return Err(DashUnsupported::UnsupportedTemplate.into());
        }
    }
    let timescale = positive(
        inherited(elements, "timescale"),
        "SegmentTemplate@timescale",
    )?
    .unwrap_or(1);
    let start_number = inherited(elements, "startNumber")
        .map(|raw| parse_u64(raw, "SegmentTemplate@startNumber"))
        .transpose()?
        .unwrap_or(1);
    let offset = inherited(elements, "presentationTimeOffset")
        .map(|raw| parse_u64(raw, "SegmentTemplate@presentationTimeOffset"))
        .transpose()?
        .unwrap_or(0);
    let observed = |duration, time| -> Result<Layout, DashParseError> {
        let end_number = inherited(elements, "endNumber")
            .map(|s| parse_u64(s, "SegmentTemplate@endNumber"))
            .transpose()?;
        if end_number.is_some_and(|end| end < start_number) {
            return Err(DashParseError::Malformed("SegmentTemplate@endNumber"));
        }
        Ok(Layout::Observed(OpenRun {
            duration,
            timescale,
            start_number,
            end_number,
            time,
            offset,
        }))
    };
    let layout = if let Some(timeline) = inherited_child(doc, elements, "SegmentTimeline")? {
        if !used.number && !used.time {
            return Err(DashUnsupported::UnsupportedTemplate.into());
        }
        let mut entries = doc.children(timeline, "S");
        if open
            && let Some(entry) = entries.next()
            && entry.attr("r").map(str::trim) == Some("-1")
            && entries.next().is_none()
        {
            let duration =
                positive(entry.attr("d"), "S@d")?.ok_or(DashParseError::Malformed("S@d"))?;
            let time = parse_u64(entry.attr("t").unwrap_or("0"), "S@t")?;
            observed(duration, time)?
        } else {
            Layout::Timeline(timeline_runs(doc, timeline, timescale, offset, target)?)
        }
    } else {
        if used.time || !used.number {
            return Err(DashUnsupported::UnsupportedTemplate.into());
        }
        let duration = positive(inherited(elements, "duration"), "SegmentTemplate@duration")?
            .ok_or(DashUnsupported::MissingAddressing)?;
        if open {
            observed(duration, 0)?
        } else {
            duration_layout(duration, timescale, target)?
        }
    };
    Ok(SegmentPlan::Template {
        media,
        init,
        timescale,
        start_number,
        layout,
    })
}

fn duration_layout(
    duration: u64,
    timescale: u64,
    target: Target<'_>,
) -> Result<Layout, DashParseError> {
    let period = u128::from(
        target
            .period_nanos
            .ok_or(DashParseError::Malformed("Period@duration"))?,
    );
    // count = ceil(period_seconds * timescale / duration)
    let numerator = period * u128::from(timescale);
    let denominator = u128::from(duration) * NANOS_PER_SECOND;
    let count = numerator.div_ceil(denominator);
    let count = u64::try_from(count)
        .ok()
        .filter(|&count| count <= MAX_SEGMENTS_PER_REPRESENTATION)
        .ok_or(DashLimit::SegmentsPerRepresentation)?;
    if count == 0 {
        return Err(DashParseError::Malformed("Period@duration"));
    }
    let nominal = u128::from(duration) * NANOS_PER_SECOND / u128::from(timescale);
    let before_last = nominal * u128::from(count - 1);
    let last = period.saturating_sub(before_last).min(nominal);
    Ok(Layout::Duration {
        duration,
        count,
        last_nanos: u64::try_from(last).unwrap_or(u64::MAX),
    })
}

fn timeline_runs(
    doc: &Document,
    timeline: &Element,
    timescale: u64,
    offset: u64,
    target: Target<'_>,
) -> Result<Vec<Run>, DashParseError> {
    let entries: Vec<&Element> = doc.children(timeline, "S").collect();
    if entries.len() > MAX_TIMELINE_ENTRIES {
        return Err(DashLimit::TimelineEntries.into());
    }
    if entries.is_empty() {
        return Err(DashParseError::Malformed("SegmentTimeline"));
    }
    let mut runs = Vec::with_capacity(entries.len());
    let mut cursor: Option<u64> = None;
    let mut total: u64 = 0;
    for (position, entry) in entries.iter().enumerate() {
        let start = match entry.attr("t") {
            Some(raw) => {
                let t = parse_u64(raw, "S@t")?;
                if cursor.is_some_and(|cursor| t < cursor) {
                    return Err(DashParseError::Malformed("S@t"));
                }
                t
            }
            None => cursor.unwrap_or(0),
        };
        let duration = positive(entry.attr("d"), "S@d")?.ok_or(DashParseError::Malformed("S@d"))?;
        let next_bound = match entries.get(position + 1) {
            Some(next) => match next.attr("t") {
                Some(raw) => NextBound::Start(parse_u64(raw, "S@t")?),
                None => NextBound::MissingStart,
            },
            None => NextBound::PeriodEnd,
        };
        let (count, end) = run_count(entry.attr("r"), start, duration, next_bound, || {
            period_end(timescale, offset, target)
        })?;
        total = total
            .checked_add(count)
            .filter(|&total| total <= MAX_SEGMENTS_PER_REPRESENTATION)
            .ok_or(DashLimit::SegmentsPerRepresentation)?;
        cursor = Some(end);
        runs.push(Run {
            start,
            duration,
            count,
        });
    }
    Ok(runs)
}

#[derive(Clone, Copy)]
enum NextBound {
    Start(u64),
    MissingStart,
    PeriodEnd,
}

/// Segments in one `S` entry and where the entry ends on the media timeline.
///
/// `r="-1"` repeats up to the next `S@t` or the period end; the last repeat
/// may be cut short there.
fn run_count(
    repeat: Option<&str>,
    start: u64,
    duration: u64,
    next_bound: NextBound,
    period_end: impl FnOnce() -> Result<u64, DashParseError>,
) -> Result<(u64, u64), DashParseError> {
    let repeat = repeat.map_or("0", str::trim);
    if repeat != "-1" {
        let count = parse_u64(repeat, "S@r")?
            .checked_add(1)
            .filter(|&count| count <= MAX_SEGMENTS_PER_REPRESENTATION)
            .ok_or(DashLimit::SegmentsPerRepresentation)?;
        let end = duration
            .checked_mul(count)
            .and_then(|span| start.checked_add(span))
            .ok_or(DashParseError::Malformed("SegmentTimeline"))?;
        return Ok((count, end));
    }
    let end = match next_bound {
        NextBound::Start(end) => end,
        NextBound::MissingStart => return Err(DashParseError::Malformed("S@t")),
        NextBound::PeriodEnd => period_end()?,
    };
    if end <= start {
        return Err(DashParseError::Malformed("S@r"));
    }
    let count = (end - start).div_ceil(duration);
    if count > MAX_SEGMENTS_PER_REPRESENTATION {
        return Err(DashLimit::SegmentsPerRepresentation.into());
    }
    Ok((count, end))
}

/// Period end on the media timeline, in timescale units.
fn period_end(timescale: u64, offset: u64, target: Target<'_>) -> Result<u64, DashParseError> {
    let period = target
        .period_nanos
        .ok_or(DashParseError::Malformed("Period@duration"))?;
    let ticks = (u128::from(period) * u128::from(timescale)).div_ceil(NANOS_PER_SECOND);
    u64::try_from(ticks)
        .ok()
        .and_then(|ticks| ticks.checked_add(offset))
        .ok_or(DashParseError::Malformed("Period@duration"))
}

fn plan_list<'a>(
    doc: &'a Document,
    elements: &[&'a Element],
    _target: Target<'_>,
) -> Result<SegmentPlan<'a>, DashParseError> {
    let init = initialization(doc, elements)?;
    let owner = elements
        .iter()
        .find(|element| doc.children(element, "SegmentURL").next().is_some())
        .ok_or(DashUnsupported::MissingAddressing)?;
    let mut media = Vec::new();
    for segment in doc.children(owner, "SegmentURL") {
        if segment.attr("mediaRange").is_some() {
            return Err(DashUnsupported::ByteRange.into());
        }
        let url = segment
            .attr("media")
            .ok_or(DashUnsupported::MissingAddressing)?;
        if media.len() as u64 >= MAX_SEGMENTS_PER_REPRESENTATION {
            return Err(DashLimit::SegmentsPerRepresentation.into());
        }
        media.push(url);
    }
    let timescale =
        positive(inherited(elements, "timescale"), "SegmentList@timescale")?.unwrap_or(1);
    let duration_ms = positive(inherited(elements, "duration"), "SegmentList@duration")?
        .map(|duration| ticks_to_millis(duration, timescale));
    Ok(SegmentPlan::List {
        init,
        media,
        duration_ms,
    })
}

#[derive(Clone, Copy)]
struct RangeFields {
    element: &'static str,
    source: &'static str,
    range: &'static str,
}

const INIT_RANGE_FIELDS: RangeFields = RangeFields {
    element: "Initialization",
    source: "Initialization@sourceURL",
    range: "Initialization@range",
};

const REP_INDEX_FIELDS: RangeFields = RangeFields {
    element: "RepresentationIndex",
    source: "RepresentationIndex@sourceURL",
    range: "RepresentationIndex@range",
};

fn parse_byte_range(raw: &str, field: &'static str) -> Result<(u64, u64), DashParseError> {
    let trimmed = raw.trim();
    let (start, end) = trimmed
        .split_once('-')
        .ok_or(DashParseError::Malformed(field))?;
    if start.is_empty()
        || end.is_empty()
        || !start.bytes().all(|b| b.is_ascii_digit())
        || !end.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(DashParseError::Malformed(field));
    }
    let start: u64 = start
        .parse()
        .map_err(|_| DashParseError::Malformed(field))?;
    let end: u64 = end.parse().map_err(|_| DashParseError::Malformed(field))?;
    if start > end {
        return Err(DashParseError::Malformed(field));
    }
    Ok((start, end))
}

const fn ranges_overlap(a: (u64, u64), b: (u64, u64)) -> bool {
    a.0 <= b.1 && b.0 <= a.1
}

/// Validates an `<Initialization>` or `<RepresentationIndex>` inside `<SegmentBase>`.
///
/// Only byte ranges within the representation's own `BaseURL` resource are accepted;
/// external `sourceURL` targets fail with [`DashUnsupported::ExternalSegmentBase`].
fn validate_same_resource_range(
    element: &Element,
    base: &HlsUrl,
    fields: RangeFields,
) -> Result<(u64, u64), DashParseError> {
    let source_url = element.attr("sourceURL");
    let raw_range = element.attr("range");
    if source_url.is_none() && raw_range.is_none() {
        return Err(DashParseError::Malformed(fields.element));
    }
    let range = raw_range
        .map(|raw| parse_byte_range(raw, fields.range))
        .transpose()?;
    if let Some(raw_source) = source_url {
        let trimmed = raw_source.trim();
        if trimmed.is_empty() {
            return Err(DashParseError::Malformed(fields.source));
        }
        let resolved = base.resolve(trimmed).map_err(|_| DashParseError::Url)?;
        if resolved != *base {
            return Err(DashUnsupported::ExternalSegmentBase.into());
        }
        if range.is_none() {
            return Err(DashParseError::Malformed(fields.source));
        }
    }
    range.ok_or(DashParseError::Malformed(fields.element))
}

fn validate_segment_base_elements(
    doc: &Document,
    elements: &[&Element],
) -> Result<Option<(u64, u64)>, DashParseError> {
    let mut index_range = None;
    let mut has_exact = false;
    for element in elements {
        if doc.children(element, "SegmentURL").next().is_some()
            || doc.children(element, "SegmentTimeline").next().is_some()
        {
            return Err(DashParseError::Malformed("SegmentBase"));
        }
        positive(element.attr("timescale"), "SegmentBase@timescale")?;
        if let Some(raw) = element.attr("presentationTimeOffset") {
            parse_u64(raw, "SegmentBase@presentationTimeOffset")?;
        }
        if element.attr("mediaRange").is_some() {
            return Err(DashUnsupported::ByteRange.into());
        }
        if let Some(raw) = element.attr("indexRange") {
            let parsed = parse_byte_range(raw, "SegmentBase@indexRange")?;
            if index_range.is_none() {
                index_range = Some(parsed);
            }
        }
        if let Some(raw) = element.attr("indexRangeExact") {
            if !matches!(raw.trim(), "true" | "false") {
                return Err(DashParseError::Malformed("SegmentBase@indexRangeExact"));
            }
            has_exact = true;
        }
    }
    if has_exact && index_range.is_none() {
        return Err(DashParseError::Malformed("SegmentBase@indexRangeExact"));
    }
    Ok(index_range)
}

fn plan_single<'a>(
    doc: &'a Document,
    elements: &[&'a Element],
    target: Target<'_>,
) -> Result<SegmentPlan<'a>, DashParseError> {
    if !target.has_own_base_url {
        return Err(DashUnsupported::MissingAddressing.into());
    }
    if elements.is_empty() {
        return Ok(SegmentPlan::Single);
    }
    let mut index_range = validate_segment_base_elements(doc, elements)?;
    let init_range = inherited_child(doc, elements, "Initialization")?
        .map(|init| validate_same_resource_range(init, target.base, INIT_RANGE_FIELDS))
        .transpose()?;
    if let Some(rep_index) = inherited_child(doc, elements, "RepresentationIndex")? {
        let rep_range = validate_same_resource_range(rep_index, target.base, REP_INDEX_FIELDS)?;
        if index_range.is_some() {
            return Err(DashParseError::Malformed("RepresentationIndex"));
        }
        index_range = Some(rep_range);
    }
    if (init_range.is_some() || index_range.is_some()) && target.container != DashContainer::Fmp4 {
        return Err(DashUnsupported::ByteRange.into());
    }
    if let (Some(init_r), Some(index_r)) = (init_range, index_range)
        && ranges_overlap(init_r, index_r)
    {
        return Err(DashParseError::Malformed("SegmentBase@indexRange"));
    }
    Ok(SegmentPlan::Single)
}

pub(super) fn ticks_to_millis(ticks: u64, timescale: u64) -> u64 {
    u64::try_from(u128::from(ticks) * 1000 / u128::from(timescale)).unwrap_or(u64::MAX)
}

impl SegmentPlan<'_> {
    pub(super) fn live_template(
        &self,
        target: Target<'_>,
    ) -> Result<Option<LiveTemplate>, DashParseError> {
        let Self::Template {
            layout: Layout::Observed(run),
            media,
            ..
        } = self
        else {
            return Ok(None);
        };
        LiveTemplate::compile(media, target, *run).map(Some)
    }

    /// Number of media segments, excluding the initialization segment.
    pub(super) fn media_count(&self) -> u64 {
        match self {
            Self::Template {
                layout: Layout::Duration { count, .. },
                ..
            } => *count,
            Self::Template {
                layout: Layout::Timeline(runs),
                ..
            } => runs.iter().map(|run| run.count).sum(),
            Self::Template {
                layout: Layout::Observed(_),
                ..
            } => 0,
            Self::List { media, .. } => media.len() as u64,
            Self::Single => 1,
        }
    }

    pub(super) const fn has_init(&self) -> bool {
        match self {
            Self::Template { init, .. } | Self::List { init, .. } => init.is_some(),
            Self::Single => false,
        }
    }

    pub(super) const fn is_single_file(&self) -> bool {
        matches!(self, Self::Single)
    }
}

/// Running total of resolved URL bytes across the whole manifest.
#[derive(Debug, Default)]
pub(super) struct UrlBudget {
    used: usize,
}

impl UrlBudget {
    fn resolve(&mut self, base: &HlsUrl, reference: &str) -> Result<HlsUrl, DashParseError> {
        let url = base.resolve(reference).map_err(|_| DashParseError::Url)?;
        self.accept(url)
    }

    fn accept(&mut self, url: HlsUrl) -> Result<HlsUrl, DashParseError> {
        let len = url.as_str().len();
        if len > MAX_URL_BYTES {
            return Err(DashLimit::UrlBytes.into());
        }
        self.used = self
            .used
            .checked_add(len)
            .filter(|&used| used <= MAX_TOTAL_URL_BYTES)
            .ok_or(DashLimit::TotalUrlBytes)?;
        Ok(url)
    }
}

/// Resolved initialization segment and media segments.
pub(super) type Expanded = (Option<DashSegment>, Vec<DashSegment>);

/// Builds every URL of `plan` against the representation `base`.
pub(super) fn expand(
    plan: &SegmentPlan<'_>,
    base: &HlsUrl,
    target: Target<'_>,
    budget: &mut UrlBudget,
) -> Result<Expanded, DashParseError> {
    let values = |number: u64, time: u64| TemplateValues {
        representation_id: target.id,
        bandwidth: target.bandwidth,
        number,
        time,
    };
    let init = match plan {
        SegmentPlan::Template { init, .. } | SegmentPlan::List { init, .. } => init
            .map(|init| -> Result<DashSegment, DashParseError> {
                let reference = template::expand(init, values(0, 0))?;
                Ok(DashSegment {
                    index: 0,
                    url: budget.resolve(base, &reference)?,
                    duration_ms: None,
                })
            })
            .transpose()?,
        SegmentPlan::Single => None,
    };
    let capacity = usize::try_from(plan.media_count()).unwrap_or(0);
    let mut segments = Vec::with_capacity(capacity);
    match plan {
        SegmentPlan::Template {
            media,
            timescale,
            start_number,
            layout,
            ..
        } => {
            for (index, (time, duration_ms)) in layout_times(layout, *timescale).enumerate() {
                let number = start_number
                    .checked_add(index as u64)
                    .ok_or(DashParseError::Malformed("SegmentTemplate@startNumber"))?;
                let reference = template::expand(media, values(number, time))?;
                segments.push(DashSegment {
                    index,
                    url: budget.resolve(base, &reference)?,
                    duration_ms: Some(duration_ms),
                });
            }
        }
        SegmentPlan::List {
            media, duration_ms, ..
        } => {
            for (index, reference) in media.iter().enumerate() {
                segments.push(DashSegment {
                    index,
                    url: budget.resolve(base, reference)?,
                    duration_ms: *duration_ms,
                });
            }
        }
        SegmentPlan::Single => segments.push(DashSegment {
            index: 0,
            url: budget.accept(base.clone())?,
            duration_ms: target.period_nanos.map(nanos_to_millis),
        }),
    }
    Ok((init, segments))
}

/// `(media time, duration in ms)` for each segment of `layout`.
fn layout_times(layout: &Layout, timescale: u64) -> Box<dyn Iterator<Item = (u64, u64)> + '_> {
    match layout {
        Layout::Duration {
            duration,
            count,
            last_nanos,
        } => {
            let nominal = ticks_to_millis(*duration, timescale);
            let last = nanos_to_millis(*last_nanos);
            let count = *count;
            Box::new((0..count).map(move |index| {
                let ms = if index + 1 == count { last } else { nominal };
                (index.saturating_mul(*duration), ms)
            }))
        }
        Layout::Observed(_) => Box::new(std::iter::empty()),
        Layout::Timeline(runs) => Box::new(runs.iter().flat_map(move |run| {
            let ms = ticks_to_millis(run.duration, timescale);
            (0..run.count).map(move |k| (run.start.saturating_add(k * run.duration), ms))
        })),
    }
}
