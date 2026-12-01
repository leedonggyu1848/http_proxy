//! Search matches in a shown body: where they are, which one the user moved
//! to, and the controls that move between them.

use std::ops::Range;

use eframe::egui::{self, text::LayoutJob};
use http_inspector_app::analysis::search::TextTerms;

use crate::detail::search::highlight;
use crate::style::fonts;
use crate::style::theme::MatchColors;
use crate::style::tokens::Layout;
use crate::workbench::{controls, text};

/// One match: the line it is on (0 for text shown without line numbers)
/// and its byte range in that line or text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Hit {
    pub(super) line: usize,
    pub(super) range: Range<usize>,
}

/// Matches of the active query in the text a body view shows.
#[derive(Debug)]
pub(super) struct BodyMatches {
    hits: Vec<Hit>,
    current: usize,
    /// The view should scroll the current match into sight.
    scroll: bool,
    colors: MatchColors,
}

impl BodyMatches {
    /// Finds matches in `lines` when the text is shown line by line, or in
    /// `job` otherwise. Matches across line ends are not marked in a line
    /// view.
    pub(super) fn find(
        matcher: &TextTerms,
        job: &LayoutJob,
        lines: Option<&[LayoutJob]>,
        colors: MatchColors,
    ) -> Self {
        let hits = lines.map_or_else(
            || hits_in(0, matcher, &job.text),
            |lines| {
                lines
                    .iter()
                    .enumerate()
                    .flat_map(|(line, job)| hits_in(line, matcher, &job.text))
                    .collect()
            },
        );
        Self {
            scroll: !hits.is_empty(),
            hits,
            current: 0,
            colors,
        }
    }

    /// Finds matches row by row in `rows`, stopping after `max_hits`.
    /// Matches across row ends are not marked.
    pub(super) fn find_in_rows<'a>(
        matcher: &TextTerms,
        rows: impl Iterator<Item = &'a str>,
        colors: MatchColors,
        max_hits: usize,
    ) -> Self {
        let mut hits = Vec::new();
        for (line, text) in rows.enumerate() {
            if hits.len() >= max_hits {
                break;
            }
            hits.extend(hits_in(line, matcher, text));
        }
        hits.truncate(max_hits);
        Self {
            scroll: !hits.is_empty(),
            hits,
            current: 0,
            colors,
        }
    }

    /// Marks the matches on `line` in `job`, the layout of that line alone.
    pub(super) fn mark_line(&self, job: &mut LayoutJob, line: usize) {
        let start = self.hits.partition_point(|hit| hit.line < line);
        let end = self.hits.partition_point(|hit| hit.line <= line);
        if start == end {
            return;
        }
        let ranges: Vec<_> = self
            .hits
            .get(start..end)
            .unwrap_or_default()
            .iter()
            .map(|hit| hit.range.clone())
            .collect();
        let current = self
            .current
            .checked_sub(start)
            .filter(|local| *local < ranges.len());
        highlight::mark(job, &ranges, current, self.colors);
    }

    #[cfg(test)]
    pub(super) const fn len(&self) -> usize {
        self.hits.len()
    }

    /// Returns `job` and `lines` with every match marked.
    pub(super) fn mark(
        &self,
        job: &LayoutJob,
        lines: Option<&[LayoutJob]>,
    ) -> (LayoutJob, Option<Vec<LayoutJob>>) {
        let current = Some(self.current);
        let Some(lines) = lines else {
            let mut job = job.clone();
            let ranges: Vec<_> = self.hits.iter().map(|hit| hit.range.clone()).collect();
            highlight::mark(&mut job, &ranges, current, self.colors);
            return (job, None);
        };
        let mut marked = lines.to_vec();
        let mut index = 0;
        while let Some(first) = self.hits.get(index) {
            let line = first.line;
            let end = self
                .hits
                .iter()
                .skip(index)
                .take_while(|hit| hit.line == line)
                .count()
                + index;
            let ranges: Vec<_> = self
                .hits
                .get(index..end)
                .unwrap_or_default()
                .iter()
                .map(|hit| hit.range.clone())
                .collect();
            let local = self
                .current
                .checked_sub(index)
                .filter(|local| *local < ranges.len());
            if let Some(job) = marked.get_mut(line) {
                highlight::mark(job, &ranges, local, self.colors);
            }
            index = end;
        }
        (job.clone(), Some(marked))
    }

    /// The current match, once, after it changed, so the view can scroll
    /// to it.
    pub(super) fn take_scroll(&mut self) -> Option<Hit> {
        if !std::mem::take(&mut self.scroll) {
            return None;
        }
        self.hits.get(self.current).cloned()
    }

    /// Shows the position among matches with Previous and Next buttons.
    /// Returns `true` when the current match changed.
    pub(super) fn controls(&mut self, ui: &mut egui::Ui, lang: crate::i18n::Language) -> bool {
        let detail = lang.detail();
        let count = self.hits.len();
        if count == 0 {
            ui.weak(detail.no_matches);
            return false;
        }
        let mut step = None;
        ui.horizontal(|ui| {
            controls::ghost_style(ui);
            ui.label(
                egui::RichText::new(text::match_position(self.current + 1, count))
                    .font(fonts::data()),
            );
            for (label, offset) in [(detail.previous, count - 1), (detail.next, 1)] {
                if ui
                    .add(controls::ghost(label, Layout::PANE_BUTTON_HEIGHT))
                    .clicked()
                {
                    step = Some(offset);
                }
            }
        });
        let Some(step) = step else {
            return false;
        };
        self.current = (self.current + step) % count;
        self.scroll = true;
        true
    }

    #[cfg(test)]
    pub(super) fn step(&mut self) {
        self.current = (self.current + 1) % self.hits.len().max(1);
        self.scroll = true;
    }
}

fn hits_in(line: usize, matcher: &TextTerms, text: &str) -> Vec<Hit> {
    highlight::ranges(matcher, text)
        .into_iter()
        .map(|range| Hit { line, range })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::theme::Theme;
    use eframe::egui::text::TextFormat;
    use http_inspector_app::analysis::search::{MatchOptions, Matcher};

    fn job(text: &str) -> LayoutJob {
        let mut job = LayoutJob::default();
        job.append(text, 0.0, TextFormat::default());
        job
    }

    /// Whether each marked section is the current match, which alone is
    /// underlined.
    fn marks(job: &LayoutJob) -> Vec<bool> {
        job.sections
            .iter()
            .filter(|section| section.format.background != egui::Color32::TRANSPARENT)
            .map(|section| section.format.underline != egui::Stroke::NONE)
            .collect()
    }

    #[test]
    fn moves_between_matches_across_lines() -> Result<(), Box<dyn std::error::Error>> {
        let query = TextTerms::single(Matcher::new("id", MatchOptions::default())?);
        let colors = MatchColors::for_theme(Theme::Light);
        let lines = [job("id id"), job("none"), job("ID")];
        let mut matches = BodyMatches::find(&query, &job(""), Some(&lines), colors);
        assert_eq!(matches.len(), 3);
        assert_eq!(matches.take_scroll().map(|hit| hit.line), Some(0));
        assert_eq!(matches.take_scroll(), None);

        matches.step();
        matches.step();
        assert_eq!(
            matches.take_scroll(),
            Some(Hit {
                line: 2,
                range: 0..2
            })
        );
        let (_, marked) = matches.mark(&job(""), Some(&lines));
        let marked = marked.unwrap_or_default();
        assert_eq!(
            marked.iter().map(marks).collect::<Vec<_>>(),
            [vec![false, false], vec![], vec![true]]
        );
        matches.step();
        assert_eq!(matches.take_scroll().map(|hit| hit.range), Some(0..2));
        Ok(())
    }

    #[test]
    fn finds_and_marks_rows_one_at_a_time() -> Result<(), Box<dyn std::error::Error>> {
        let query = TextTerms::single(Matcher::new("id", MatchOptions::default())?);
        let colors = MatchColors::for_theme(Theme::Light);
        let rows = ["id id", "none", "ID"];
        let mut matches = BodyMatches::find_in_rows(&query, rows.into_iter(), colors, 10);
        assert_eq!(matches.len(), 3);
        assert_eq!(matches.take_scroll().map(|hit| hit.line), Some(0));
        matches.step();
        matches.step();
        let marked: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(line, text)| {
                let mut row = job(text);
                matches.mark_line(&mut row, line);
                marks(&row)
            })
            .collect();
        assert_eq!(marked, [vec![false, false], vec![], vec![true]]);

        let capped = BodyMatches::find_in_rows(&query, rows.into_iter(), colors, 2);
        assert_eq!(capped.len(), 2);
        Ok(())
    }

    #[test]
    fn marks_text_shown_without_line_numbers() -> Result<(), Box<dyn std::error::Error>> {
        let query = TextTerms::single(Matcher::new("b", MatchOptions::default())?);
        let colors = MatchColors::for_theme(Theme::Dark);
        let text = job("abcb");
        let matches = BodyMatches::find(&query, &text, None, colors);
        let (marked, lines) = matches.mark(&text, None);
        assert!(lines.is_none());
        assert_eq!(marks(&marked), [true, false]);
        Ok(())
    }
}
