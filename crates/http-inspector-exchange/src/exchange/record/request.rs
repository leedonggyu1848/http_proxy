//! Request and response heads as captured, with their parsed media types.

use std::sync::OnceLock;

use http::{Method, StatusCode, Version};

use crate::exchange::{AuthScheme, BodyPreview, HeaderPreview, MediaType, TunnelPreview};

/// Request line and headers as they arrived from the client.
#[derive(Debug)]
pub struct CapturedRequest {
    method: Method,
    version: Version,
    target: String,
    target_truncated: bool,
    headers: HeaderPreview,
    auth_schemes: Vec<AuthScheme>,
    media_type: Option<MediaType>,
    pub(super) body: OnceLock<BodyPreview>,
}

impl CapturedRequest {
    /// Creates a captured request from bounded headers and extracted auth schemes.
    #[must_use]
    pub fn new(
        method: Method,
        target: String,
        headers: HeaderPreview,
        auth_schemes: Vec<AuthScheme>,
    ) -> Self {
        Self {
            method,
            version: Version::HTTP_11,
            target,
            target_truncated: false,
            media_type: content_media_type(&headers),
            headers,
            auth_schemes,
            body: OnceLock::new(),
        }
    }

    /// Sets the HTTP version the client sent the request with.
    #[must_use]
    pub const fn with_version(mut self, version: Version) -> Self {
        self.version = version;
        self
    }

    /// Marks whether the target was cut at the capture limit.
    #[must_use]
    pub const fn with_target_truncated(mut self, truncated: bool) -> Self {
        self.target_truncated = truncated;
        self
    }

    /// Returns whether the target was cut at the capture limit and ends with
    /// an ellipsis instead of the rest of the URL.
    #[must_use]
    pub const fn target_truncated(&self) -> bool {
        self.target_truncated
    }

    /// Returns the HTTP version the client sent the request with.
    #[must_use]
    pub const fn version(&self) -> Version {
        self.version
    }

    #[must_use]
    pub const fn method(&self) -> &Method {
        &self.method
    }

    /// Returns the absolute request target or `CONNECT` authority.
    #[must_use]
    pub fn target(&self) -> &str {
        &self.target
    }

    /// Returns the original parsed request headers.
    #[must_use]
    pub const fn headers(&self) -> &HeaderPreview {
        &self.headers
    }

    /// Returns recognized authentication scheme names observed on the request,
    /// without retaining any credential or cookie values.
    #[must_use]
    pub fn auth_schemes(&self) -> &[AuthScheme] {
        &self.auth_schemes
    }

    /// Returns the media type of the first retained `Content-Type`, or
    /// `None` when it is missing or not a valid media type.
    #[must_use]
    pub const fn media_type(&self) -> Option<&MediaType> {
        self.media_type.as_ref()
    }

    /// Returns the body preview once forwarding began, or `None` when the
    /// proxy never read the request body.
    #[must_use]
    pub fn body(&self) -> Option<&BodyPreview> {
        self.body.get()
    }
}

/// Parses the first retained `Content-Type` once, where headers are captured.
fn content_media_type(headers: &HeaderPreview) -> Option<MediaType> {
    headers
        .get("content-type")
        .next()
        .and_then(MediaType::parse)
}

/// Response head received from the upstream server and its streamed body.
#[derive(Clone, Debug)]
pub struct CapturedResponse {
    status: StatusCode,
    version: Version,
    reason: String,
    headers: HeaderPreview,
    media_type: Option<MediaType>,
    body: BodyPreview,
    upgrade: Option<TunnelPreview>,
}

impl CapturedResponse {
    /// Creates a captured response from bounded headers and its streamed body preview.
    #[must_use]
    pub fn new(
        status: StatusCode,
        version: Version,
        reason: String,
        headers: HeaderPreview,
        body: BodyPreview,
    ) -> Self {
        Self {
            status,
            version,
            reason,
            media_type: content_media_type(&headers),
            headers,
            body,
            upgrade: None,
        }
    }

    /// Attaches the live connection opened by a 101 response.
    #[must_use]
    pub fn with_upgrade(mut self, upgrade: TunnelPreview) -> Self {
        self.upgrade = Some(upgrade);
        self
    }

    /// Returns the live connection opened by a 101 response, if any.
    #[must_use]
    pub const fn upgrade(&self) -> Option<&TunnelPreview> {
        self.upgrade.as_ref()
    }

    #[must_use]
    pub const fn status(&self) -> StatusCode {
        self.status
    }

    /// Returns the HTTP version the upstream server answered with.
    #[must_use]
    pub const fn version(&self) -> Version {
        self.version
    }

    /// Returns the reason phrase as sent, or the canonical one when the
    /// server sent the standard phrase or none.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Returns the original parsed response headers.
    #[must_use]
    pub const fn headers(&self) -> &HeaderPreview {
        &self.headers
    }

    /// Returns the media type of the first retained `Content-Type`, or
    /// `None` when it is missing or not a valid media type.
    #[must_use]
    pub const fn media_type(&self) -> Option<&MediaType> {
        self.media_type.as_ref()
    }

    /// Returns the live response-body preview.
    #[must_use]
    pub const fn body(&self) -> &BodyPreview {
        &self.body
    }
}
