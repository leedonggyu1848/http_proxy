//! The search controls above the request list and the state that decides
//! which records the list shows.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use http_inspector_app::analysis::filter::{self, FilterQuery, RecordList, TextTerm};
use http_inspector_app::analysis::search::document::{self, BodyCache, Checked};
use http_inspector_app::analysis::search::{
    MatchOptions, Query, SearchScope, SearchWorker, TextTerms,
};
use http_inspector_app::exchange::{BodySource, Exchange, RecordId};
use http_inspector_app::search::spawn_worker;
use http_inspector_app::storage::Storage;

use crate::i18n::{self, Language};
use crate::style::tokens::Tone;
use crate::workbench::status::StatusItem;

mod deep;
use deep::DeepSearch;

/// Wait after the last keystroke before a search starts, so typing a word
/// does not start a search for every letter.
const DEBOUNCE: Duration = Duration::from_millis(150);
/// Wait before retrying a locked preview or a full search queue.
const RETRY: Duration = Duration::from_millis(50);
/// Wait before showing progress for an incremental search.
const PROGRESS_DELAY: Duration = Duration::from_millis(200);
/// Keep visible progress on screen briefly after a search finishes.
const PROGRESS_HOLD: Duration = Duration::from_millis(300);

/// What the user asked to search for.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SearchSettings {
    pub(super) text: String,
    pub(super) scope: SearchScope,
    pub(super) options: MatchOptions,
}

impl SearchSettings {
    /// Reports whether every record matching `self` also matches
    /// `previous`, as when letters are added to a word. Records that
    /// `previous` ruled out then need no new check.
    fn narrows(&self, terms: &[TextTerm], previous: &Active) -> bool {
        if self.options.regex
            || self.options != previous.settings.options
            || self.scope != previous.settings.scope
        {
            return false;
        }
        previous.terms.iter().all(|old| {
            terms.iter().any(|new| {
                old == new
                    || (!old.excluded
                        && !new.excluded
                        && if self.options.case_sensitive {
                            new.text.contains(&old.text)
                        } else {
                            // Changing between the ASCII and Unicode matchers
                            // need not preserve the old match set.
                            old.text.is_ascii()
                                && new.text.is_ascii()
                                && new
                                    .text
                                    .to_ascii_lowercase()
                                    .contains(&old.text.to_ascii_lowercase())
                        })
            })
        })
    }
}

struct Active {
    settings: SearchSettings,
    terms: Vec<TextTerm>,
    query: Arc<Query>,
}

struct SearchResult {
    checked: Checked,
    retry_at: Option<Instant>,
}

impl SearchResult {
    fn new(checked: Checked) -> Self {
        Self {
            checked,
            retry_at: checked.retry.then(|| Instant::now() + RETRY),
        }
    }
}

/// Counts shown under the controls.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Summary {
    total: usize,
    checked: usize,
    partial: usize,
    binary: usize,
    undecodable: usize,
}

/// Bodies whose content was not fully searched by the active query.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct SearchCoverage {
    pub(crate) partial: usize,
    pub(crate) binary: usize,
    pub(crate) undecodable: usize,
}

impl SearchCoverage {
    pub(crate) const fn is_empty(self) -> bool {
        self.partial == 0 && self.binary == 0 && self.undecodable == 0
    }
}

/// Background search worker, or an inline fallback when thread creation fails.
enum SearchBackend {
    Worker(SearchWorker),
    Inline { reason: String, cache: BodyCache },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeepSearchControl {
    Start,
    Cancel,
    Unavailable,
}

pub(crate) struct RequestSearch {
    settings: SearchSettings,
    parsed: FilterQuery,
    changed_at: Option<Instant>,
    active: Option<Active>,
    error: Option<http_inspector_app::analysis::search::MatcherError>,
    generation: u64,
    results: HashMap<RecordId, SearchResult>,
    /// Records sent to the worker for the active query and not reported yet.
    queued: HashSet<RecordId>,
    summary: Summary,
    busy_since: Option<Instant>,
    progress_since: Option<Instant>,
    progress_visible: bool,
    deep_start_pending: Option<Arc<dyn BodySource>>,
    backend: SearchBackend,
    deep: DeepSearch,
}

impl RequestSearch {
    pub(crate) fn new(context: &egui::Context) -> Self {
        let backend = match spawn_worker(crate::dialogs::background_task::wake(context)) {
            Ok(worker) => SearchBackend::Worker(worker),
            Err(error) => SearchBackend::Inline {
                reason: error.to_string(),
                cache: BodyCache::default(),
            },
        };
        Self {
            settings: SearchSettings::default(),
            parsed: FilterQuery::default(),
            changed_at: None,
            active: None,
            error: None,
            generation: 0,
            results: HashMap::new(),
            queued: HashSet::new(),
            summary: Summary::default(),
            busy_since: None,
            progress_since: None,
            progress_visible: false,
            deep_start_pending: None,
            backend,
            deep: DeepSearch::default(),
        }
    }

    pub(super) const fn settings(&self) -> &SearchSettings {
        &self.settings
    }

    pub(super) const fn regex_error(
        &self,
    ) -> Option<&http_inspector_app::analysis::search::MatcherError> {
        self.error.as_ref()
    }

    pub(super) const fn parsed(&self) -> &FilterQuery {
        &self.parsed
    }

    pub(crate) const fn field_menu_enabled(&self) -> bool {
        !self.settings.options.regex
    }

    pub(crate) fn set_settings(&mut self, settings: SearchSettings) {
        if self.settings == settings {
            return;
        }
        if self.settings.text != settings.text
            || self.settings.options.regex != settings.options.regex
        {
            self.parsed = if settings.options.regex {
                FilterQuery::default()
            } else {
                FilterQuery::parse(&settings.text)
            };
        }
        self.settings = settings;
        self.deep.reset();
        self.deep_start_pending = None;
        if self.parsed.text.is_empty()
            && (!self.settings.options.regex || self.settings.text.is_empty())
        {
            self.apply();
        } else {
            self.changed_at = Some(Instant::now());
        }
    }

    /// Replaces the filter text with `term` and turns regex mode off so the
    /// field term applies. The scope and case options stay.
    pub(crate) fn replace_filter(&mut self, term: &str) {
        let mut settings = self.settings.clone();
        term.clone_into(&mut settings.text);
        settings.options.regex = false;
        self.set_settings(settings);
    }

    pub(crate) fn append_filter(&mut self, term: &str) {
        let mut settings = self.settings.clone();
        if let Some(start) = self.parsed.unclosed_term_start() {
            // A later term would become part of the open quote.
            settings.text.insert_str(start, &format!("{term} "));
        } else {
            if !settings.text.is_empty() && !settings.text.ends_with(char::is_whitespace) {
                settings.text.push(' ');
            }
            settings.text.push_str(term);
        }
        self.set_settings(settings);
    }

    /// Search progress and what was not searched, for the status bar.
    /// Matches are counted there with the rest of the list; parser errors
    /// show in the filter input. Empty while no search is active.
    pub(crate) fn status_items(&self, lang: Language) -> Vec<StatusItem> {
        let mut items = Vec::new();
        if let SearchBackend::Inline { reason, .. } = &self.backend {
            let notice = i18n::detail::background_search_unavailable(lang, reason);
            items.push(StatusItem::marked(
                Tone::Warning,
                lang.toolbar().search_on_ui_thread,
                notice,
            ));
        }
        let Some(active) = &self.active else {
            return items;
        };
        let summary = self.summary;
        if self.progress_visible {
            items.push(StatusItem::progress(i18n::toolbar::search_progress(
                lang,
                summary.checked,
                summary.total,
            )));
        }
        if let Some((done, total)) = self.deep.progress() {
            items.push(StatusItem::progress(i18n::toolbar::deep_search_progress(
                lang, done, total,
            )));
        } else if let Some(result) = self.deep.summary() {
            items.push(StatusItem::count(i18n::toolbar::deep_search_summary(
                lang,
                result.extra_matches,
                result.partly_stored,
            )));
        }
        if active.settings.scope.covers_bodies()
            && let Some(coverage) = coverage_text(summary, lang)
        {
            items.push(StatusItem::marked(
                Tone::Warning,
                coverage.short,
                coverage.detail,
            ));
        }
        items
    }

    /// Unsearched body counts once a body-covering search has finished.
    pub(crate) fn search_coverage(&self) -> Option<SearchCoverage> {
        let active = self.active.as_ref()?;
        if !active.settings.scope.covers_bodies() || self.progress_visible {
            return None;
        }
        let coverage = SearchCoverage {
            partial: self.summary.partial,
            binary: self.summary.binary,
            undecodable: self.summary.undecodable,
        };
        (!coverage.is_empty()).then_some(coverage)
    }

    /// Applies edits after the debounce, collects results, and queues new
    /// or newly settled records. Call once per frame before [`Self::shows`].
    pub(crate) fn update(&mut self, records: &RecordList<Exchange>, context: &egui::Context) {
        self.update_at(records, context, Instant::now());
    }

    fn update_at(&mut self, records: &RecordList<Exchange>, context: &egui::Context, now: Instant) {
        if let Some(changed_at) = self.changed_at {
            let elapsed = now.saturating_duration_since(changed_at);
            if elapsed >= DEBOUNCE {
                self.apply();
            } else {
                context.request_repaint_after(DEBOUNCE.saturating_sub(elapsed));
            }
        }
        self.receive();
        self.receive_and_forget_missing(records, context);
        if !self.submit(records, now) {
            context.request_repaint_after(RETRY);
        }
        self.summary = self.summarize(records);
        let busy = self.active.is_some() && self.is_busy();
        self.busy_since = if busy {
            self.busy_since.or(Some(now))
        } else {
            None
        };
        let elapsed = self
            .busy_since
            .map(|since| now.saturating_duration_since(since));
        let due = elapsed.is_some_and(|elapsed| elapsed >= PROGRESS_DELAY);
        let held = self
            .progress_since
            .is_some_and(|since| now.saturating_duration_since(since) < PROGRESS_HOLD);
        let visible = self.active.is_some() && (due || (self.progress_visible && (busy || held)));
        if visible && !self.progress_visible {
            self.progress_since = Some(now);
        } else if !visible {
            self.progress_since = None;
        }
        self.progress_visible = visible;
        if let Some(elapsed) = elapsed.filter(|elapsed| *elapsed < PROGRESS_DELAY) {
            context.request_repaint_after(PROGRESS_DELAY.saturating_sub(elapsed));
        }
        if visible
            && !busy
            && let Some(since) = self.progress_since
        {
            context.request_repaint_after(
                PROGRESS_HOLD.saturating_sub(now.saturating_duration_since(since)),
            );
        }
        if !busy
            && self.changed_at.is_none()
            && let Some(source) = self.deep_start_pending.take()
        {
            self.start_deep_search_with(records, source, context);
        }
    }

    fn is_busy(&self) -> bool {
        self.summary.checked < self.summary.total || !self.queued.is_empty()
    }

    /// Reports whether the list shows the record with `id`.
    pub(crate) fn shows(&self, id: RecordId) -> bool {
        self.active.is_none()
            || self.deep.matches(id)
            || self
                .results
                .get(&id)
                .is_some_and(|result| result.checked.matched)
    }

    /// The query whose matches the detail panel highlights.
    pub(crate) fn active_query(&self) -> Option<&Arc<Query>> {
        self.active.as_ref().map(|active| &active.query)
    }

    pub(crate) fn matches(&self, record: &Exchange) -> bool {
        self.parsed.matches(record) && self.shows(record.id())
    }

    pub(crate) fn deep_search_control(
        &self,
        records: &RecordList<Exchange>,
    ) -> Option<DeepSearchControl> {
        if self.deep.progress().is_some() {
            return Some(DeepSearchControl::Cancel);
        }
        let query = self.active_query()?;
        if self.progress_visible
            || self.changed_at.is_some()
            || !query.scope.covers_bodies()
            || !query.terms.supports_deep_search()
            || !records.iter().any(|record| self.is_deep_candidate(record))
        {
            return None;
        }
        Some(
            if self.deep.is_unavailable() || matches!(self.backend, SearchBackend::Inline { .. }) {
                DeepSearchControl::Unavailable
            } else {
                DeepSearchControl::Start
            },
        )
    }

    /// Starts a snapshot of settled preview misses that can benefit from full bodies.
    pub(crate) fn start_deep_search(
        &mut self,
        records: &RecordList<Exchange>,
        storage: &Storage,
        context: &egui::Context,
    ) -> bool {
        if !storage.is_available() {
            return false;
        }
        self.start_deep_search_with(records, storage.body_source(), context)
    }

    fn start_deep_search_with(
        &mut self,
        records: &RecordList<Exchange>,
        source: Arc<dyn BodySource>,
        context: &egui::Context,
    ) -> bool {
        if !matches!(self.backend, SearchBackend::Worker(_)) {
            return false;
        }
        let Some(query) = self.active_query() else {
            return false;
        };
        if self.changed_at.is_some()
            || !query.scope.covers_bodies()
            || !query.terms.supports_deep_search()
            || !self.deep.can_start()
        {
            return false;
        }
        if self.is_busy() {
            if !self.progress_visible {
                self.deep_start_pending = Some(source);
                return true;
            }
            return false;
        }
        let mut candidates = Vec::new();
        for record in records.iter() {
            let Some(result) = self.results.get(&record.id()) else {
                return false;
            };
            let checked = result.checked;
            if checked.retry {
                return false;
            }
            if self.is_deep_candidate(record) {
                candidates.push(record.clone());
            }
        }
        let generation = query.generation;
        self.deep.start(generation, candidates, source, context)
    }

    fn is_deep_candidate(&self, record: &Exchange) -> bool {
        self.results.get(&record.id()).is_some_and(|result| {
            let checked = result.checked;
            checked.settled
                && !checked.matched
                && checked.coverage.partial
                && !self.deep.checked(checked.id)
                && self.parsed.matches(record)
        })
    }

    /// Stops pending reads and clears the full-body results for this query.
    pub(crate) fn cancel_deep_search(&mut self) {
        self.deep_start_pending = None;
        self.deep.cancel();
    }

    pub(crate) fn clear_deep_search(&mut self) {
        self.deep_start_pending = None;
        self.deep.reset();
    }

    /// Drops cached search results for explicitly deleted records while
    /// preserving the active search query and results for surviving records.
    pub(crate) fn records_removed(
        &mut self,
        removed: &HashSet<RecordId>,
        records: &RecordList<Exchange>,
    ) {
        self.results.retain(|id, _| !removed.contains(id));
        self.queued.retain(|id| !removed.contains(id));
        self.deep.records_removed(removed);
        self.summary = self.summarize(records);
    }

    fn apply(&mut self) {
        self.changed_at = None;
        self.deep_start_pending = None;
        let finished = self.queued.is_empty();
        self.generation += 1;
        self.deep.supersede(self.generation);
        if let SearchBackend::Worker(worker) = &self.backend {
            worker.supersede(self.generation);
        }
        self.queued.clear();
        self.error = None;
        let previous = self.active.take();
        let settings = self.settings.clone();
        let terms = filter::text_terms(&settings.text, settings.options, &self.parsed);
        if terms.is_empty() {
            self.results.clear();
            return;
        }
        let compiled = match TextTerms::compile(&terms, settings.options) {
            Ok(compiled) => compiled,
            Err(error) => {
                self.error = Some(error);
                self.results.clear();
                return;
            }
        };
        if finished && previous.is_some_and(|previous| settings.narrows(&terms, &previous)) {
            self.results
                .retain(|_, result| result.checked.settled && !result.checked.matched);
        } else {
            self.results.clear();
        }
        let query = Arc::new(Query {
            generation: self.generation,
            terms: compiled,
            scope: settings.scope,
        });
        self.active = Some(Active {
            settings,
            terms,
            query,
        });
    }

    fn receive(&mut self) {
        let SearchBackend::Worker(worker) = &self.backend else {
            return;
        };
        while let Some(report) = worker.try_report() {
            if report.generation != self.generation {
                continue;
            }
            for checked in report.checked {
                self.queued.remove(&checked.id);
                self.results.insert(checked.id, SearchResult::new(checked));
            }
        }
    }

    /// Drops results of records the list no longer holds.
    fn receive_and_forget_missing(
        &mut self,
        records: &RecordList<Exchange>,
        context: &egui::Context,
    ) {
        if self.results.is_empty() && self.queued.is_empty() {
            self.deep.update(
                &HashMap::new(),
                self.active.as_ref().map(|a| &a.query),
                context,
            );
            return;
        }
        let present: HashMap<_, _> = records.iter().map(|record| (record.id(), record)).collect();
        self.results.retain(|id, _| present.contains_key(id));
        self.queued.retain(|id| present.contains_key(id));
        self.deep
            .update(&present, self.active.as_ref().map(|a| &a.query), context);
    }

    /// Queues ready records. Returns `false` if a locked preview or a full
    /// queue needs a timed retry.
    fn submit(&mut self, records: &RecordList<Exchange>, now: Instant) -> bool {
        let Some(query) = self.active.as_ref().map(|active| Arc::clone(&active.query)) else {
            return true;
        };
        let mut deferred = false;
        let pending: Vec<Exchange> = records
            .iter()
            .filter(|record| !self.queued.contains(&record.id()))
            .filter(|record| {
                self.results.get(&record.id()).is_none_or(|result| {
                    if let Some(deadline) = result.retry_at {
                        deferred |= now < deadline;
                        return now >= deadline;
                    }
                    !result.checked.settled && document::is_settled(record)
                })
            })
            .cloned()
            .collect();
        if pending.is_empty() {
            return !deferred;
        }
        match &mut self.backend {
            SearchBackend::Worker(worker) => {
                let ids: Vec<RecordId> = pending.iter().map(Exchange::id).collect();
                let oldest = records.iter().next().map(Exchange::id);
                if worker.submit(&query, pending, oldest).is_err() {
                    return false;
                }
                self.queued.extend(ids);
            }
            SearchBackend::Inline { cache, .. } => {
                for record in &pending {
                    let checked = query.terms.check(record, query.scope, cache);
                    deferred |= checked.retry;
                    self.results.insert(checked.id, SearchResult::new(checked));
                }
            }
        }
        !deferred
    }

    fn summarize(&self, records: &RecordList<Exchange>) -> Summary {
        let mut summary = Summary {
            total: records.len(),
            ..Summary::default()
        };
        if self.active.is_none() {
            return summary;
        }
        for record in records.iter() {
            let Some(result) = self.results.get(&record.id()) else {
                continue;
            };
            let checked = result.checked;
            if !self.queued.contains(&checked.id) && !checked.retry {
                summary.checked += 1;
            }
            if checked.coverage != document::Coverage::default() && self.parsed.matches(record) {
                summary.partial += usize::from(checked.coverage.partial);
                summary.binary += usize::from(checked.coverage.binary);
                summary.undecodable += usize::from(checked.coverage.undecodable);
            }
        }
        summary
    }

    /// Records that did not match although part of a body was not searched.
    #[cfg(test)]
    pub(crate) const fn partially_searched(&self) -> usize {
        self.summary.partial
    }

    /// Runs a search to completion, skipping the debounce.
    #[cfg(test)]
    pub(crate) fn search_now(
        &mut self,
        (text, scope, options): (&str, SearchScope, MatchOptions),
        records: &RecordList<Exchange>,
        context: &egui::Context,
    ) {
        self.set_settings(SearchSettings {
            text: text.to_owned(),
            scope,
            options,
        });
        self.apply();
        self.update(records, context);
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.active.is_some() && self.is_busy() && Instant::now() < deadline {
            std::thread::yield_now();
            self.update(records, context);
        }
    }
}

/// Bodies that were not fully searched: a short
/// count for the status bar and the breakdown for its tooltip.
struct Coverage {
    short: String,
    detail: String,
}

fn coverage_text(summary: Summary, lang: Language) -> Option<Coverage> {
    let preview_kib = http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES / 1024;
    let detail = i18n::detail::search_coverage_detail(
        lang,
        summary.partial,
        summary.binary,
        summary.undecodable,
        preview_kib,
    )?;
    let unsearched = summary.partial + summary.binary + summary.undecodable;
    Some(Coverage {
        short: i18n::toolbar::partly_searched(lang, unsearched),
        detail,
    })
}

#[cfg(test)]
mod tests;
