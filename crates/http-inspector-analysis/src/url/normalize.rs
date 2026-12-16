//! URL parsing, canonical normalization, percent-decoding for display, and
//! query-parameter name extraction (never retaining query values).

use std::borrow::Borrow;
use std::fmt;

use http_inspector_content::format::form;
use http_inspector_exchange::http_semantics::urlencoded::{self, Plus};
use http_inspector_exchange::{CaptureSource, Exchange};

/// Maximum length of a single normalized path segment stored in the map.
const MAX_SEGMENT_BYTES: usize = 256;
/// Maximum length of a single query parameter name stored in the map.
const MAX_QUERY_NAME_BYTES: usize = 128;

/// Normalized origin root (`scheme://host[:port]`) used as top-level tree keys.
///
/// Hosts are ASCII-lowercased and default ports (`80` for `http`, `443` for
/// `https`) are omitted.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct OriginKey {
    scheme: String,
    host: String,
    port: Option<u16>,
}

impl OriginKey {
    /// Creates a normalized origin key, dropping default ports for `http`/`https`.
    #[must_use]
    pub fn new(scheme: &str, host: &str, port: Option<u16>) -> Self {
        let scheme = scheme.trim().to_ascii_lowercase();
        let host = normalize_host(host);
        let port = normalize_port(&scheme, port);
        Self { scheme, host, port }
    }

    /// Returns the lowercase URL scheme (e.g. `http`, `https`).
    #[must_use]
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// Returns the lowercase host (brackets retained for IPv6 literals).
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Returns the non-default port, if any.
    #[must_use]
    pub const fn port(&self) -> Option<u16> {
        self.port
    }

    /// Returns `host` or `host:port` when a non-default port is present.
    #[must_use]
    pub fn authority(&self) -> String {
        self.port
            .map_or_else(|| self.host.clone(), |port| format!("{}:{port}", self.host))
    }
}

impl fmt::Display for OriginKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.port {
            Some(port) => write!(f, "{}://{}:{port}", self.scheme, self.host),
            None => write!(f, "{}://{}", self.scheme, self.host),
        }
    }
}

/// Error returned when an input string is not a valid normalized Map Graph host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvalidGraphHost {
    input: String,
}

impl InvalidGraphHost {
    /// Returns the rejected input string.
    #[must_use]
    pub fn input(&self) -> &str {
        &self.input
    }
}

impl fmt::Display for InvalidGraphHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid graph host: {:?}", self.input)
    }
}

impl std::error::Error for InvalidGraphHost {}

/// Validated, normalized host name as used in the Map relationship graph
/// (ASCII-lowercased, trailing dots stripped, IPv6 literals bracketed, without
/// scheme, port, userinfo, or path).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GraphHost(String);

impl GraphHost {
    /// Validates and normalizes `raw` to match the exact host produced by
    /// [`parse_exchange_target`] and [`OriginKey::host`].
    pub fn parse(raw: &str) -> Result<Self, InvalidGraphHost> {
        let invalid = || InvalidGraphHost {
            input: raw.to_owned(),
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() || !is_valid_host(trimmed) {
            return Err(invalid());
        }
        // Reject ports, schemes, or trailing colons outside bracketed IPv6 literals.
        if !trimmed.starts_with('[') && trimmed.contains(':') {
            return Err(invalid());
        }
        let synthetic = format!("https://{trimmed}/");
        let target =
            parse_exchange_target(&synthetic, CaptureSource::HttpProxy).ok_or_else(invalid)?;
        if target.origin().port().is_some()
            || !target.segments().is_empty()
            || !target.query_param_names().is_empty()
        {
            return Err(invalid());
        }
        let host = target.origin().host();
        if host.is_empty() {
            return Err(invalid());
        }
        Ok(Self(host.to_owned()))
    }

    /// Extracts the normalized graph host of `exchange` via
    /// [`parse_exchange_target`] and [`OriginKey::host`].
    #[must_use]
    pub fn from_exchange(exchange: &Exchange) -> Option<Self> {
        let target = parse_exchange_target(exchange.request().target(), exchange.source())?;
        let host = target.origin().host();
        (!host.is_empty()).then(|| Self(host.to_owned()))
    }

    /// Returns the normalized host string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for GraphHost {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for GraphHost {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for GraphHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Canonical URL representation stored by the URL map.
///
/// Query values and fragments are stripped during parsing and are never stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NormalizedUrl {
    origin: OriginKey,
    segments: Vec<String>,
    query_param_names: Vec<String>,
    is_tunnel: bool,
}

impl NormalizedUrl {
    /// Constructs a normalized URL from pre-validated components.
    #[must_use]
    pub const fn new(
        origin: OriginKey,
        segments: Vec<String>,
        query_param_names: Vec<String>,
        is_tunnel: bool,
    ) -> Self {
        Self {
            origin,
            segments,
            query_param_names,
            is_tunnel,
        }
    }

    /// Returns the normalized origin (`scheme://host[:port]`).
    #[must_use]
    pub const fn origin(&self) -> &OriginKey {
        &self.origin
    }

    /// Returns normalized path segments (raw percent-encoding preserved, empty segments removed).
    #[must_use]
    pub fn segments(&self) -> &[String] {
        &self.segments
    }

    /// Returns query parameter names observed in the URL. Values are never stored.
    #[must_use]
    pub fn query_param_names(&self) -> &[String] {
        &self.query_param_names
    }

    /// Reports whether this target came from an opaque `CONNECT` tunnel without path info.
    #[must_use]
    pub const fn is_tunnel(&self) -> bool {
        self.is_tunnel
    }

    /// Formats `scheme://host[:port]/path` without query string or fragment.
    #[must_use]
    pub fn path_only(&self) -> String {
        if self.is_tunnel {
            return self.origin.to_string();
        }
        if self.segments.is_empty() {
            return format!("{}/", self.origin);
        }
        let mut out = self.origin.to_string();
        for segment in &self.segments {
            out.push('/');
            out.push_str(segment);
        }
        out
    }
}

/// Parses a captured exchange target into a [`NormalizedUrl`].
///
/// For `CaptureSource::Connect`, parses `host:port` authority form as an opaque
/// `https` tunnel origin with no path segments.
#[must_use]
pub fn parse_exchange_target(target: &str, source: CaptureSource) -> Option<NormalizedUrl> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }
    if source == CaptureSource::Connect && !trimmed.contains("://") {
        let (host, port) = split_authority(trimmed)?;
        let origin = OriginKey::new("https", host, port);
        return Some(NormalizedUrl::new(origin, Vec::new(), Vec::new(), true));
    }
    parse_url(trimmed)
}

/// Parses an absolute URL (`http://...`, `https://...`) into a [`NormalizedUrl`].
///
/// Strips fragments and query values while keeping raw percent-encoded segments
/// and query parameter names.
#[must_use]
pub fn parse_url(raw: &str) -> Option<NormalizedUrl> {
    let (base, query_part) = map_target_parts(raw);
    let (scheme, rest) = base.split_once("://")?;
    if !is_valid_scheme(scheme) {
        return None;
    }
    let (authority_part, path_part) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let authority = strip_userinfo(authority_part);
    let (host, port) = split_authority(authority)?;
    let origin = OriginKey::new(scheme, host, port);

    let segments = normalize_path_segments(path_part);
    let query_param_names = query_part.map_or_else(Vec::new, extract_query_param_names);

    Some(NormalizedUrl::new(
        origin,
        segments,
        query_param_names,
        false,
    ))
}

/// Parses an HTTP `Origin` header value into an [`OriginKey`].
///
/// Returns `None` for `"null"` or malformed headers.
#[must_use]
pub fn parse_origin_header(raw: &str) -> Option<OriginKey> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return None;
    }
    parse_url(trimmed).map(|url| url.origin)
}

/// Resolves an HTTP `Location` header value against `base`, returning a
/// [`NormalizedUrl`] with query values stripped.
#[must_use]
pub fn resolve_location(base: &NormalizedUrl, location: &str) -> Option<NormalizedUrl> {
    let trimmed = location.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(scheme_end) = trimmed.find("://")
        && let Some(scheme) = trimmed.get(..scheme_end)
        && is_valid_scheme(scheme)
    {
        return parse_url(trimmed);
    }
    if trimmed.starts_with("//") {
        let synthetic = format!("{}:{trimmed}", base.origin.scheme());
        return parse_url(&synthetic);
    }
    let (path_part, query_part) = map_target_parts(trimmed);
    let segments = if path_part.starts_with('/') {
        resolve_dot_segments(path_part)
    } else if path_part.is_empty() {
        base.segments.clone()
    } else {
        let mut combined = base.segments.clone();
        // Relative paths replace the last segment (file name) unless base is root.
        let _ = combined.pop();
        let mut joined = String::new();
        for seg in &combined {
            joined.push('/');
            joined.push_str(seg);
        }
        joined.push('/');
        joined.push_str(path_part);
        resolve_dot_segments(&joined)
    };
    let query_param_names = query_part.map_or_else(Vec::new, extract_query_param_names);
    Some(NormalizedUrl::new(
        base.origin.clone(),
        segments,
        query_param_names,
        false,
    ))
}

/// Decodes percent-encoded octets in `raw` for display only.
///
/// Invalid percent escapes are left untouched; non-UTF-8 byte sequences are
/// lossily replaced so display never fails.
#[must_use]
pub fn percent_decode_display(raw: &str) -> String {
    String::from_utf8_lossy(&urlencoded::decode(raw, Plus::Literal)).into_owned()
}

fn is_valid_scheme(scheme: &str) -> bool {
    let mut chars = scheme.bytes();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Map normalization ignores whitespace around the entire pre-fragment target.
fn map_target_parts(target: &str) -> (&str, Option<&str>) {
    let parts = urlencoded::split_target(target.trim());
    parts.query.map_or_else(
        || (parts.base.trim_end(), None),
        |query| (parts.base, Some(query.trim_end())),
    )
}

fn strip_userinfo(authority: &str) -> &str {
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host_port)| host_port)
}

fn is_valid_host(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return !inner.is_empty()
            && inner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'.' | b'%' | b'-'));
    }
    !host.bytes().any(|b| {
        b <= 0x20 || b == 0x7f || matches!(b, b'/' | b'?' | b'#' | b'\\' | b'@' | b'[' | b']')
    })
}

fn split_authority(authority: &str) -> Option<(&str, Option<u16>)> {
    if authority.is_empty() || authority.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return None;
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let end = after_open.find(']')?;
        let host = authority.get(..end + 2)?;
        if !is_valid_host(host) {
            return None;
        }
        let rest = after_open.get(end + 1..)?;
        if rest.is_empty() {
            return Some((host, None));
        }
        let port_str = rest.strip_prefix(':')?;
        let port = parse_optional_port(port_str).ok()?;
        return Some((host, port));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if !is_valid_host(host) {
            return None;
        }
        let port = parse_optional_port(port_str).ok()?;
        return Some((host, port));
    }
    if !is_valid_host(authority) {
        return None;
    }
    Some((authority, None))
}

fn parse_optional_port(port_str: &str) -> Result<Option<u16>, std::num::ParseIntError> {
    if port_str.is_empty() {
        return Ok(None);
    }
    port_str.parse::<u16>().map(Some)
}

fn normalize_host(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn normalize_port(scheme: &str, port: Option<u16>) -> Option<u16> {
    match (scheme, port) {
        ("http", Some(80)) | ("https", Some(443)) => None,
        (_, other) => other,
    }
}

fn normalize_path_segments(path: &str) -> Vec<String> {
    resolve_dot_segments(path)
}

fn resolve_dot_segments(path: &str) -> Vec<String> {
    let mut segments: Vec<String> = Vec::new();
    for raw in path.split('/') {
        if raw.is_empty() || raw == "." {
            continue;
        }
        if raw == ".." {
            let _ = segments.pop();
            continue;
        }
        segments.push(bounded_str(raw, MAX_SEGMENT_BYTES));
    }
    segments
}

/// Extracts only parameter names from a raw query string (never retaining values).
fn extract_query_param_names(query: &str) -> Vec<String> {
    urlencoded::raw_pairs(query)
        .filter_map(|pair| map_query_name(pair.name))
        .collect()
}

fn map_query_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| bounded_str(name, MAX_QUERY_NAME_BYTES))
}

/// Calls `visit` with each query parameter name of the absolute or
/// origin-form `target` (bounded exactly as [`NormalizedUrl::query_param_names`])
/// and its percent-decoded value.
///
/// The value is lent only for the duration of the call so callers can
/// classify it without keeping it.
pub fn visit_query_values(target: &str, mut visit: impl FnMut(String, &str)) {
    let Some(query) = urlencoded::split_target(target).query else {
        return;
    };
    for pair in urlencoded::raw_pairs(query) {
        if let Some(name) = map_query_name(pair.name) {
            let value = form::decode(pair.value.unwrap_or_default());
            visit(name, &value);
        }
    }
}

fn bounded_str(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.to_owned();
    }
    let cut = raw.floor_char_boundary(max_bytes);
    raw.get(..cut).unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests;
