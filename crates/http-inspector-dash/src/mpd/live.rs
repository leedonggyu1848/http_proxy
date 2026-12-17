//! Exact matching of observed requests for a live template without an end.
//! Only one numeric slot is allowed. Never expand a range from the observed
//! number: live streams can start millions of segments into a presentation.

use http_inspector_hls::HlsUrl;

use super::addressing::Target;
use super::error::{
    DashLimit, DashParseError, DashUnsupported, MAX_SEGMENTS_PER_REPRESENTATION, MAX_URL_BYTES,
};
use super::model::{DashRepresentation, DashSegment};
use super::template::{self, TemplateValues};

#[derive(Clone, Eq, PartialEq)]
pub(super) struct LiveTemplate {
    prefix: String,
    suffix: String,
    width: usize,
    by_time: bool,
    run: OpenRun,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct OpenRun {
    pub(super) duration: u64,
    pub(super) timescale: u64,
    pub(super) start_number: u64,
    pub(super) end_number: Option<u64>,
    pub(super) time: u64,
    pub(super) offset: u64,
}

impl LiveTemplate {
    pub(super) fn compile(
        media: &str,
        target: Target<'_>,
        run: OpenRun,
    ) -> Result<Self, DashParseError> {
        let (by_time, width) = template::numeric_slot(media)?;
        // Resolve two adjacent values through the normal template and BaseURL
        // code. Exactly the final digit must change, outside the authority.
        let resolve = |n| {
            let reference = template::expand(
                media,
                TemplateValues {
                    representation_id: target.id,
                    bandwidth: target.bandwidth,
                    number: n,
                    time: n,
                },
            )?;
            let url = target
                .base
                .resolve(&reference)
                .map_err(|_| DashParseError::Url)?;
            if url.as_str().len() > MAX_URL_BYTES {
                return Err(DashLimit::UrlBytes.into());
            }
            Ok::<_, DashParseError>(url)
        };
        let zero = resolve(0)?;
        let one = resolve(1)?;
        let unsupported = DashUnsupported::UnsupportedTemplate;
        let end = zero
            .as_str()
            .bytes()
            .zip(one.as_str().bytes())
            .position(|(a, b)| a != b)
            .ok_or(unsupported)?
            + 1;
        if zero.origin() != one.origin() || zero.as_str().get(end..) != one.as_str().get(end..) {
            return Err(unsupported.into());
        }
        let start = end.checked_sub(width).ok_or(unsupported)?;
        Ok(Self {
            prefix: zero.as_str().get(..start).ok_or(unsupported)?.to_owned(),
            suffix: zero.as_str().get(end..).ok_or(unsupported)?.to_owned(),
            width,
            by_time,
            run,
        })
    }

    fn index(&self, url: &HlsUrl) -> Option<usize> {
        let digits = url
            .as_str()
            .strip_prefix(&self.prefix)?
            .strip_suffix(&self.suffix)?;
        if digits.len() > 20 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value = digits.parse::<u64>().ok()?;
        if format!("{value:0width$}", width = self.width) != digits {
            return None;
        }
        let index = if self.by_time {
            let elapsed = value.checked_sub(self.run.time)?;
            if !elapsed.is_multiple_of(self.run.duration) {
                return None;
            }
            elapsed / self.run.duration
        } else {
            value.checked_sub(self.run.start_number)?
        };
        let number = self.run.start_number.checked_add(index)?;
        if self.run.end_number.is_some_and(|end| number > end) {
            return None;
        }
        self.run
            .time
            .checked_add(index.checked_add(1)?.checked_mul(self.run.duration)?)?;
        usize::try_from(index).ok().filter(|&i| i < usize::MAX)
    }
}

impl DashRepresentation {
    /// Indicates a template whose segments are known only after playback.
    #[must_use]
    pub const fn is_open_template(&self) -> bool {
        self.live_template.is_some()
    }

    /// Checks that previously observed indices still denote the same segments.
    #[must_use]
    pub fn same_live_template(&self, next: &Self) -> bool {
        self.live_template == next.live_template
    }

    /// Presentation intervals in milliseconds for the recorded template.
    /// Gaps in the sequence remain separate spans.
    #[must_use]
    pub fn observed_spans_ms(&self) -> Option<Vec<(i128, i128)>> {
        let run = self.live_template.as_ref()?.run;
        let millis =
            |tick: i128| (tick - i128::from(run.offset)) * 1000 / i128::from(run.timescale);
        let mut spans = Vec::new();
        for segment in &self.segments {
            let start = run
                .time
                .checked_add((segment.index as u64).checked_mul(run.duration)?)?;
            let end = start.checked_add(run.duration)?;
            let (from, to) = (millis(i128::from(start)), millis(i128::from(end)));
            if let Some((_, last)) = spans.last_mut()
                && *last == from
            {
                *last = to;
            } else {
                spans.push((from, to));
            }
        }
        Some(spans)
    }

    /// Resolves a single observed URL. Does not fill missing or future positions.
    pub fn observed_segment(&self, url: &HlsUrl) -> Result<Option<DashSegment>, DashLimit> {
        let Some(template) = self.live_template.as_ref() else {
            return Ok(None);
        };
        if url.as_str().len() > MAX_URL_BYTES {
            return Err(DashLimit::UrlBytes);
        }
        let Some(index) = template.index(url) else {
            return Ok(None);
        };
        if self.segments.len() as u64 >= MAX_SEGMENTS_PER_REPRESENTATION {
            return Err(DashLimit::SegmentsPerRepresentation);
        }
        Ok(Some(DashSegment {
            index,
            url: url.clone(),
            duration_ms: Some(super::addressing::ticks_to_millis(
                template.run.duration,
                template.run.timescale,
            )),
        }))
    }
}
