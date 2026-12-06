//! Pure HTTP capture rules shared by proxy forwarding and test fixtures.
//!
//! Defines header redaction and bounding, authentication scheme extraction,
//! image preview retention budgets, and bounded text truncation without
//! depending on any async runtime or transport library.

use std::collections::BTreeSet;

use http::{HeaderMap, Method, StatusCode, Version};

use crate::exchange::{
    AuthScheme, BodyPreview, BodyPreviewWriter, CapturedHeader, CapturedRequest, CapturedResponse,
    HeaderPreview, ImageFormat, MediaType, RetentionBudget,
};
use crate::http_semantics::redacted_value;

/// Most bytes one non-image body keeps in memory for its preview.
pub const BODY_PREVIEW_BYTES: usize = 8 * 1024;
/// Most bytes one image response keeps in memory so it can be drawn.
pub const IMAGE_PREVIEW_BYTES: usize = 8 * 1024 * 1024;
/// Most bytes all image responses keep in memory together, across proxy runs.
pub const IMAGE_PREVIEW_BUDGET_BYTES: usize = 64 * 1024 * 1024;
static IMAGE_PREVIEW_BUDGET: RetentionBudget = RetentionBudget::new(IMAGE_PREVIEW_BUDGET_BYTES);
const HEADER_PREVIEW_BYTES: usize = 16 * 1024;
const HEADER_PREVIEW_FIELDS: usize = 64;
const TARGET_BYTES: usize = 4 * 1024;
/// Maximum byte length retained for captured error and reason phrases.
pub const ERROR_BYTES: usize = 1024;

/// Captures bounded headers with sensitive values replaced by redaction markers.
#[must_use]
pub fn capture_headers(headers: &HeaderMap) -> HeaderPreview {
    let mut entries = Vec::new();
    let mut retained_bytes: usize = 0;
    let mut omitted = false;

    for (name, value) in headers {
        let value = String::from_utf8_lossy(redacted_value(name, value)).into_owned();
        let field_bytes = name.as_str().len().saturating_add(value.len());
        if entries.len() == HEADER_PREVIEW_FIELDS
            || retained_bytes.saturating_add(field_bytes) > HEADER_PREVIEW_BYTES
        {
            omitted = true;
            break;
        }
        retained_bytes += field_bytes;
        entries.push(CapturedHeader::new(name.as_str().to_owned(), value));
    }

    HeaderPreview::new(entries, omitted)
}

/// Reports whether a media type names a supported image.
#[must_use]
pub fn is_previewable_image_media_type(media_type: &MediaType) -> bool {
    ImageFormat::from_media_type(media_type).is_some()
}

/// Captures the request line and headers as they arrived from the client.
#[must_use]
pub fn captured_request(method: &Method, target: &str, headers: &HeaderMap) -> CapturedRequest {
    CapturedRequest::new(
        method.clone(),
        bounded_text(target, TARGET_BYTES),
        capture_headers(headers),
        capture_auth_schemes(headers),
    )
    .with_target_truncated(target.len() > TARGET_BYTES)
}

/// Captures the response head received from the upstream server.
///
/// When `reason_phrase` is `None`, the canonical HTTP reason phrase for
/// `status` is used instead.
#[must_use]
pub fn captured_response_head(
    status: StatusCode,
    version: Version,
    reason_phrase: Option<&[u8]>,
    headers: &HeaderMap,
    body: BodyPreview,
) -> CapturedResponse {
    let reason = reason_phrase.map_or_else(
        || status.canonical_reason().unwrap_or_default().to_owned(),
        |phrase| String::from_utf8_lossy(phrase).into_owned(),
    );
    CapturedResponse::new(
        status,
        version,
        bounded_text(&reason, ERROR_BYTES),
        capture_headers(headers),
        body,
    )
}

/// Creates the response-body preview: image responses keep enough bytes to be
/// drawn, within the shared image budget; others keep the default prefix.
///
/// An image whose declared length already exceeds the per-image limit could
/// never be drawn, so it keeps the default prefix without using the budget.
#[must_use]
pub fn response_body_preview(headers: &HeaderMap) -> BodyPreviewWriter {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let image = header(http::header::CONTENT_TYPE)
        .and_then(MediaType::parse)
        .is_some_and(|media_type| is_previewable_image_media_type(&media_type));
    let fits = header(http::header::CONTENT_LENGTH)
        .and_then(|value| value.trim().parse::<u64>().ok())
        .is_none_or(|length| length <= IMAGE_PREVIEW_BYTES as u64);
    if image && fits {
        BodyPreviewWriter::with_budget(IMAGE_PREVIEW_BYTES, Some(&IMAGE_PREVIEW_BUDGET))
    } else {
        BodyPreviewWriter::new(BODY_PREVIEW_BYTES)
    }
}

/// Truncates `value` to at most `max_bytes` UTF-8 bytes, appending an ellipsis
/// when shortened.
#[must_use]
pub fn bounded_text(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let (prefix, _) = value.split_at(value.floor_char_boundary(max_bytes));
    format!("{prefix}…")
}

/// Extracts recognized authentication scheme names from raw request headers
/// before values are redacted. No credential, token, or cookie bytes are kept.
fn capture_auth_schemes(headers: &HeaderMap) -> Vec<AuthScheme> {
    let mut schemes = BTreeSet::new();
    for value in headers.get_all(http::header::AUTHORIZATION) {
        let _ = schemes.insert(classify_authorization_value(value.as_bytes()));
    }
    if headers.contains_key(http::header::PROXY_AUTHORIZATION) {
        let _ = schemes.insert(AuthScheme::ProxyAuthorization);
    }
    if headers.contains_key(http::header::COOKIE) {
        let _ = schemes.insert(AuthScheme::Cookie);
    }
    for name in headers.keys() {
        match name.as_str() {
            "x-api-key" | "api-key" | "apikey" | "x-apikey" => {
                let _ = schemes.insert(AuthScheme::ApiKey);
            }
            "x-auth-token" | "x-access-token" => {
                let _ = schemes.insert(AuthScheme::Token);
            }
            _ => {}
        }
    }
    schemes.into_iter().collect()
}

fn classify_authorization_value(raw: &[u8]) -> AuthScheme {
    let Ok(text) = std::str::from_utf8(raw) else {
        return AuthScheme::AuthorizationOther;
    };
    let trimmed = text.trim();
    // Require whitespace separating the scheme name from credentials so a raw
    // single-token secret is never mistaken for a scheme.
    let Some((scheme, rest)) = trimmed.split_once(|c: char| c.is_ascii_whitespace()) else {
        return AuthScheme::AuthorizationOther;
    };
    if rest.trim().is_empty() {
        return AuthScheme::AuthorizationOther;
    }
    match scheme.to_ascii_lowercase().as_str() {
        "bearer" => AuthScheme::Bearer,
        "basic" => AuthScheme::Basic,
        "digest" => AuthScheme::Digest,
        "oauth" => AuthScheme::OAuth,
        "aws4-hmac-sha256" => AuthScheme::AwsSigV4,
        "token" => AuthScheme::Token,
        "apikey" | "api-key" => AuthScheme::ApiKey,
        _ => AuthScheme::AuthorizationOther,
    }
}

#[cfg(test)]
mod tests;
