//! Opt-in, memory-only store of original credential header values.
//!
//! The capture always keeps [`REDACTED_VALUE`] in place of `Authorization`,
//! `Proxy-Authorization`, `Cookie`, and `Set-Cookie`, so logs, exports, and
//! search never see them. While the user turns revealing on, this vault keeps
//! the original values beside the capture, keyed by record, so the UI can
//! show them. Turning it off drops every value it collected.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use http::HeaderMap;

use crate::capture::bounded_text;
use crate::exchange::{CapturedHeader, HeaderPreview, RecordId};
use crate::http_semantics::{REDACTED_VALUE, is_sensitive_header};

/// Most records whose credentials the vault keeps; the oldest go first.
pub const MAX_RECORDS: usize = 10_000;
/// Most bytes one credential value keeps.
const VALUE_BYTES: usize = 16 * 1024;

/// Which message of an exchange a credential came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialSide {
    Request,
    Response,
}

#[derive(Default)]
struct Entry {
    request: Vec<CapturedHeader>,
    response: Vec<CapturedHeader>,
}

impl Entry {
    const fn side_mut(&mut self, side: CredentialSide) -> &mut Vec<CapturedHeader> {
        match side {
            CredentialSide::Request => &mut self.request,
            CredentialSide::Response => &mut self.response,
        }
    }

    fn side(&self, side: CredentialSide) -> &[CapturedHeader] {
        match side {
            CredentialSide::Request => &self.request,
            CredentialSide::Response => &self.response,
        }
    }
}

#[derive(Default)]
struct State {
    enabled: bool,
    /// Keyed by [`RecordId::value`], which grows with capture order.
    entries: BTreeMap<u64, Entry>,
}

#[derive(Default)]
struct Inner {
    /// Mirrors `State::enabled` so capture skips the lock while revealing is off.
    enabled: AtomicBool,
    state: Mutex<State>,
}

/// Shared handle to the credential vault. Clones see the same values.
#[derive(Clone, Default)]
pub struct CredentialVault {
    inner: Arc<Inner>,
}

impl CredentialVault {
    /// Creates an empty vault with revealing off.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reports whether the vault collects and reveals credentials.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.inner.enabled.load(Ordering::Acquire)
    }

    /// Turns revealing on or off. Turning it off drops every collected value.
    pub fn set_enabled(&self, enabled: bool) {
        let mut state = self.lock();
        state.enabled = enabled;
        self.inner.enabled.store(enabled, Ordering::Release);
        if !enabled {
            state.entries.clear();
        }
    }

    /// Drops every collected value without changing whether revealing is on.
    pub fn clear(&self) {
        self.lock().entries.clear();
    }

    /// Number of records with collected values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// Reports whether no record has collected values.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Keeps the original credential values among `headers` for `record`
    /// while revealing is on.
    pub fn record(&self, record: RecordId, side: CredentialSide, headers: &HeaderMap) {
        if !self.is_enabled() {
            return;
        }
        let values: Vec<CapturedHeader> = headers
            .iter()
            .filter(|(name, _)| is_sensitive_header(name.as_str()))
            .map(|(name, value)| {
                CapturedHeader::new(
                    name.as_str().to_owned(),
                    bounded_text(&String::from_utf8_lossy(value.as_bytes()), VALUE_BYTES),
                )
            })
            .collect();
        if values.is_empty() {
            return;
        }
        let mut state = self.lock();
        // Revealing may have been turned off since the check above.
        if state.enabled {
            *state
                .entries
                .entry(record.value())
                .or_default()
                .side_mut(side) = values;
            while state.entries.len() > MAX_RECORDS {
                let _ = state.entries.pop_first();
            }
        }
        drop(state);
    }

    /// Returns `headers` with each redacted credential replaced by the value
    /// collected for `record`, or `None` when revealing is off or nothing
    /// was collected for that side.
    #[must_use]
    pub fn reveal(
        &self,
        record: RecordId,
        side: CredentialSide,
        headers: &HeaderPreview,
    ) -> Option<HeaderPreview> {
        if !self.is_enabled() {
            return None;
        }
        let mut originals: Vec<Option<CapturedHeader>> = self
            .lock()
            .entries
            .get(&record.value())?
            .side(side)
            .iter()
            .cloned()
            .map(Some)
            .collect();
        if originals.is_empty() {
            return None;
        }
        let entries = headers
            .entries()
            .iter()
            .map(|header| {
                if header.value() != REDACTED_VALUE || !is_sensitive_header(header.name()) {
                    return header.clone();
                }
                // Repeated fields pair up in capture order.
                originals
                    .iter_mut()
                    .find(|original| {
                        original.as_ref().is_some_and(|original| {
                            original.name().eq_ignore_ascii_case(header.name())
                        })
                    })
                    .and_then(Option::take)
                    .map_or_else(
                        || header.clone(),
                        |original| {
                            CapturedHeader::new(
                                header.name().to_owned(),
                                original.value().to_owned(),
                            )
                        },
                    )
            })
            .collect();
        Some(HeaderPreview::new(entries, headers.omitted()))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl PartialEq for CredentialVault {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for CredentialVault {}

impl fmt::Debug for CredentialVault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CredentialVault")
            .field("enabled", &self.is_enabled())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;
    use http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, SET_COOKIE};

    use super::*;
    use crate::capture::capture_headers;

    fn request_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        let _ = headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer token"));
        let _ = headers.append(COOKIE, HeaderValue::from_static("a=1"));
        let _ = headers.append(COOKIE, HeaderValue::from_static("b=2"));
        let _ = headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        headers
    }

    fn values(preview: &HeaderPreview) -> Vec<(String, String)> {
        preview
            .entries()
            .iter()
            .map(|header| (header.name().to_owned(), header.value().to_owned()))
            .collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn collects_nothing_while_off() {
        let vault = CredentialVault::new();
        let headers = request_headers();
        vault.record(RecordId::next(), CredentialSide::Request, &headers);
        assert!(vault.is_empty());
    }

    #[test]
    fn reveals_original_values_in_capture_order() {
        let vault = CredentialVault::new();
        vault.set_enabled(true);
        let record = RecordId::next();
        let headers = request_headers();
        vault.record(record, CredentialSide::Request, &headers);
        let captured = capture_headers(&headers);

        assert_eq!(
            vault
                .reveal(record, CredentialSide::Request, &captured)
                .as_ref()
                .map(values),
            Some(pairs(&[
                ("authorization", "Bearer token"),
                ("cookie", "a=1"),
                ("cookie", "b=2"),
                ("content-type", "text/plain"),
            ]))
        );
        assert!(
            vault
                .reveal(record, CredentialSide::Response, &captured)
                .is_none()
        );
    }

    #[test]
    fn keeps_each_side_apart() {
        let vault = CredentialVault::new();
        vault.set_enabled(true);
        let record = RecordId::next();
        vault.record(record, CredentialSide::Request, &request_headers());
        let mut response = HeaderMap::new();
        let _ = response.insert(SET_COOKIE, HeaderValue::from_static("s=3"));
        vault.record(record, CredentialSide::Response, &response);

        let revealed = vault.reveal(
            record,
            CredentialSide::Response,
            &capture_headers(&response),
        );

        assert_eq!(
            revealed.as_ref().map(values),
            Some(pairs(&[("set-cookie", "s=3")]))
        );
        assert_eq!(vault.len(), 1);
    }

    #[test]
    fn turning_off_drops_collected_values() {
        let vault = CredentialVault::new();
        vault.set_enabled(true);
        let record = RecordId::next();
        let headers = request_headers();
        vault.record(record, CredentialSide::Request, &headers);

        vault.set_enabled(false);
        assert!(vault.is_empty());
        assert!(
            vault
                .reveal(record, CredentialSide::Request, &capture_headers(&headers))
                .is_none()
        );

        vault.set_enabled(true);
        assert!(
            vault
                .reveal(record, CredentialSide::Request, &capture_headers(&headers))
                .is_none()
        );
    }

    #[test]
    fn evicts_the_oldest_record_beyond_the_limit() {
        let vault = CredentialVault::new();
        vault.set_enabled(true);
        let headers = request_headers();
        let first = RecordId::next();
        vault.record(first, CredentialSide::Request, &headers);
        for _ in 0..MAX_RECORDS {
            vault.record(RecordId::next(), CredentialSide::Request, &headers);
        }

        assert_eq!(vault.len(), MAX_RECORDS);
        assert!(
            vault
                .reveal(first, CredentialSide::Request, &capture_headers(&headers))
                .is_none()
        );
    }
}
