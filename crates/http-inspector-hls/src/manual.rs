//! One-task, user-supplied `Cookie` and `Authorization` values for HLS downloads.
//!
//! The values live only in [`ManualCredentials`]: private fields, masked `Debug`,
//! no `Serialize`, and no connection to captured exchanges or plans. They are
//! attached to a request only while the redirect chain stays on the HTTPS origin
//! of the selected media playlist.

use std::fmt;
use std::sync::Arc;

use http::header::HeaderValue;
use thiserror::Error;

use super::plan::MediaDownloadPlan;
use super::url::{HlsUrl, HttpScheme, Origin};

/// Why manually supplied credentials were rejected. Messages are fixed and never
/// contain the rejected value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ManualCredentialsError {
    #[error("Cookie contains characters that cannot be sent in a header")]
    InvalidCookie,
    #[error("Authorization contains characters that cannot be sent in a header")]
    InvalidAuthorization,
    #[error("Manual credentials require a plan that downloads over HTTPS")]
    NotEligible,
    #[error("Manual credentials were entered for a different origin")]
    OriginMismatch,
}

/// Why a download with manual credentials could not start.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManualStartError {
    /// The entered values were rejected; nothing was started.
    Credentials(ManualCredentialsError),
    Download(super::download::HlsDownloadError),
}

struct Inner {
    approved: Origin,
    cookie: Option<HeaderValue>,
    authorization: Option<HeaderValue>,
}

/// Optional `Cookie` and `Authorization` for one download task.
///
/// Cloning shares one allocation, so parallel segment jobs do not copy the values.
#[derive(Clone)]
pub struct ManualCredentials {
    inner: Arc<Inner>,
}

impl fmt::Debug for ManualCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManualCredentials")
            .field("cookie", &self.inner.cookie.as_ref().map(|_| "<redacted>"))
            .field(
                "authorization",
                &self.inner.authorization.as_ref().map(|_| "<redacted>"),
            )
            .finish_non_exhaustive()
    }
}

impl ManualCredentials {
    /// Validates both inputs against the origin the user approved.
    ///
    /// Blank (whitespace-only) inputs are absent. Returns `Ok(None)` when both are
    /// absent. `approved_origin` is the label returned by
    /// [`MediaDownloadPlan::manual_credentials_origin`] at the time the inputs were
    /// shown, and it must still match `plan`.
    pub fn for_plan(
        plan: &MediaDownloadPlan,
        approved_origin: &str,
        cookie: &str,
        authorization: &str,
    ) -> Result<Option<Self>, ManualCredentialsError> {
        let eligible = plan.manual_credentials_origin().map(|_| &plan.playlist.url);
        Self::for_url_origin(eligible, approved_origin, cookie, authorization)
    }

    /// Validates both inputs against the HTTPS origin of `eligible`.
    ///
    /// `eligible` is the resource the caller allows credentials for (an HLS
    /// media playlist or a DASH manifest), or `None` when the current plan
    /// cannot accept them. `approved_origin` is the `https://authority` label
    /// that was shown next to the inputs and must still match `eligible`.
    /// Blank inputs are absent; `Ok(None)` when both are absent.
    pub fn for_url_origin(
        eligible: Option<&HlsUrl>,
        approved_origin: &str,
        cookie: &str,
        authorization: &str,
    ) -> Result<Option<Self>, ManualCredentialsError> {
        let cookie = parse_value(cookie).map_err(|()| ManualCredentialsError::InvalidCookie)?;
        let authorization = parse_value(authorization)
            .map_err(|()| ManualCredentialsError::InvalidAuthorization)?;
        if cookie.is_none() && authorization.is_none() {
            return Ok(None);
        }
        let Some(url) = eligible.filter(|url| url.scheme() == HttpScheme::Https) else {
            return Err(ManualCredentialsError::NotEligible);
        };
        if origin_label(url) != approved_origin {
            return Err(ManualCredentialsError::OriginMismatch);
        }
        Ok(Some(Self {
            inner: Arc::new(Inner {
                approved: url.origin(),
                cookie,
                authorization,
            }),
        }))
    }

    /// Reports whether `url` is exactly the approved HTTPS origin.
    #[must_use]
    pub fn approves(&self, url: &HlsUrl) -> bool {
        url.scheme() == HttpScheme::Https && url.origin() == self.inner.approved
    }

    /// Reports whether these credentials were approved for `plan`'s playlist origin.
    pub(crate) fn approves_plan(&self, plan: &MediaDownloadPlan) -> bool {
        plan.playlist.url.origin() == self.inner.approved
    }

    pub(crate) fn cookie(&self) -> Option<&HeaderValue> {
        self.inner.cookie.as_ref()
    }

    pub(crate) fn authorization(&self) -> Option<&HeaderValue> {
        self.inner.authorization.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn handle_count(&self) -> usize {
        Arc::strong_count(&self.inner)
    }
}

/// The `https://authority` label shown to the user for an HTTPS URL.
fn origin_label(url: &HlsUrl) -> String {
    format!("https://{}", url.authority())
}

/// Parses one optional value; blank input is `Ok(None)`.
///
/// Any ASCII control character (CR, LF, TAB, DEL, ...) is rejected before
/// trimming, so edge line breaks cannot be silently dropped. Only ordinary
/// spaces count as blank.
fn parse_value(raw: &str) -> Result<Option<HeaderValue>, ()> {
    if raw.chars().any(|c| c.is_ascii_control()) {
        return Err(());
    }
    let trimmed = raw.trim_matches(' ');
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut value = HeaderValue::from_str(trimmed).map_err(|_| ())?;
    value.set_sensitive(true);
    Ok(Some(value))
}

/// Tracks whether manual headers may still ride one request chain.
///
/// Once the chain leaves the approved origin the credentials are dropped and
/// never come back, even if a later redirect returns to the approved origin.
pub(crate) struct ManualChain {
    credentials: Option<ManualCredentials>,
}

impl ManualChain {
    pub(crate) fn start(credentials: Option<&ManualCredentials>, initial: &HlsUrl) -> Self {
        Self {
            credentials: credentials.filter(|c| c.approves(initial)).cloned(),
        }
    }

    pub(crate) fn redirect(&mut self, from: &HlsUrl, to: &HlsUrl) {
        if from.origin() != to.origin() {
            self.credentials = None;
        }
    }

    pub(crate) fn credentials_for(&self, url: &HlsUrl) -> Option<&ManualCredentials> {
        self.credentials.as_ref().filter(|c| c.approves(url))
    }
}

impl MediaDownloadPlan {
    /// Returns `scheme://authority` of the selected playlist when this plan can
    /// accept manual credentials: HTTPS, downloadable, and with segments to fetch.
    #[must_use]
    pub fn manual_credentials_origin(&self) -> Option<String> {
        let url = &self.playlist.url;
        let fetches = self.segments.iter().any(|seg| !seg.is_cached());
        (url.scheme() == HttpScheme::Https && self.can_download() && fetches)
            .then(|| origin_label(url))
    }
}

#[cfg(test)]
pub(crate) mod tests;
