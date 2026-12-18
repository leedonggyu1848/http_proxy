//! Conversion of a captured request into a POSIX-shell `curl` command.
//!
//! The command reproduces the method, URL, end-to-end headers, and body the
//! client sent. Anything the capture cannot reproduce exactly (a truncated
//! URL or body, omitted headers, header bytes lost in capture) makes the
//! conversion fail instead of producing a command that sends something else.

use std::fmt::Write as _;

use http::{Method, Uri};

use http_inspector_exchange::http_semantics::{
    captured_end_to_end_header_names, is_sensitive_request_header,
};
use http_inspector_exchange::{
    BodyLifecycle, BodyRetention, CaptureSource, CapturedRequest, Exchange,
};

/// Value written for a redacted header when placeholders are requested.
pub const CURL_REDACTED_PLACEHOLDER: &str = "<REDACTED>";
/// Separator between command arguments, continuing the command on a new line.
const CONTINUATION: &str = " \\\n  ";

/// How headers whose values were redacted at capture appear in the command.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RedactedHeaders {
    /// Leave the headers out of the command.
    #[default]
    Omit,
    /// Include them with [`CURL_REDACTED_PLACEHOLDER`] for the user to fill in.
    Placeholder,
}

/// A `curl` command for one captured request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CurlCommand {
    text: String,
    redacted: Vec<String>,
    placeholders: bool,
}

impl CurlCommand {
    /// Returns the command for POSIX shells such as bash and zsh.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the lowercase names of redacted headers the client sent, which
    /// the command omits or carries only as placeholders.
    #[must_use]
    pub fn redacted_headers(&self) -> &[String] {
        &self.redacted
    }

    /// Reports whether redacted headers appear as placeholders rather than
    /// being omitted.
    #[must_use]
    pub const fn has_placeholders(&self) -> bool {
        self.placeholders && !self.redacted.is_empty()
    }
}

/// Why a captured request cannot be copied as an exact `curl` command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CurlUnavailable {
    /// A `CONNECT` tunnel record carries no HTTP request to repeat.
    Tunnel,
    /// The request URL was cut short at capture.
    TruncatedUrl,
    /// The request URL is not an absolute `http` or `https` URL.
    UnsupportedUrl,
    /// Some request headers were not retained.
    OmittedHeaders,
    /// A header value contained bytes that were not valid UTF-8.
    UnreproducibleHeader(String),
    /// The request body is still being received.
    BodyInProgress,
    /// The request body ended before it was complete.
    BodyIncomplete,
    /// Only a prefix of the request body was retained.
    BodyTruncated {
        /// Bytes retained in memory.
        retained: usize,
        /// Bytes the client sent.
        observed: u64,
    },
    /// The request body was declared but not captured.
    BodyNotCaptured,
}

impl std::fmt::Display for CurlUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tunnel => f.write_str("CONNECT tunnels have no HTTP request to copy"),
            Self::TruncatedUrl => {
                f.write_str("The captured URL was truncated, so the command would use another URL")
            }
            Self::UnsupportedUrl => f.write_str("The request URL is not an absolute http(s) URL"),
            Self::OmittedHeaders => {
                f.write_str("Some request headers were not captured, so they cannot be copied")
            }
            Self::UnreproducibleHeader(name) => write!(
                f,
                "Header {name} was captured with non-UTF-8 bytes and cannot be reproduced"
            ),
            Self::BodyInProgress => {
                f.write_str("The request body is still being sent; try again when it ends")
            }
            Self::BodyIncomplete => {
                f.write_str("The request body ended early, so the original body is unknown")
            }
            Self::BodyTruncated { retained, observed } => write!(
                f,
                "The request body was truncated: only {retained} of {observed} bytes are kept in \
                 memory, so the command was not copied"
            ),
            Self::BodyNotCaptured => {
                f.write_str("The request body was not captured, so it cannot be copied")
            }
        }
    }
}

impl std::error::Error for CurlUnavailable {}

/// Reports why `exchange` can never be copied, regardless of its body, so a
/// menu can be disabled up front.
#[must_use]
pub fn curl_unavailable_reason(exchange: &Exchange) -> Option<CurlUnavailable> {
    (exchange.source() == CaptureSource::Connect).then_some(CurlUnavailable::Tunnel)
}

/// Builds a `curl` command that sends the captured request again.
///
/// # Errors
///
/// Returns why the capture cannot be reproduced exactly.
pub fn curl_command(
    exchange: &Exchange,
    redacted: RedactedHeaders,
) -> Result<CurlCommand, CurlUnavailable> {
    if let Some(reason) = curl_unavailable_reason(exchange) {
        return Err(reason);
    }
    let request = exchange.request();
    let uri = request_uri(request)?;
    if request.headers().omitted() {
        return Err(CurlUnavailable::OmittedHeaders);
    }
    let headers = end_to_end_headers(request, &uri)?;
    let body = request_body(request)?;
    Ok(render(
        request.method(),
        &uri,
        &headers,
        body.as_deref(),
        redacted,
    ))
}

/// Validates the captured target as the absolute URL curl will request.
fn request_uri(request: &CapturedRequest) -> Result<Uri, CurlUnavailable> {
    if request.target_truncated() {
        return Err(CurlUnavailable::TruncatedUrl);
    }
    let uri = request
        .target()
        .parse::<Uri>()
        .map_err(|_| CurlUnavailable::UnsupportedUrl)?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.authority().is_none() {
        return Err(CurlUnavailable::UnsupportedUrl);
    }
    Ok(uri)
}

/// One header of the command; `None` marks a value redacted at capture.
struct Field<'a> {
    name: &'a str,
    value: Option<&'a str>,
}

/// Returns the headers the server received, in captured order, without
/// hop-by-hop fields, `Content-Length`, and a `Host` that matches the URL.
fn end_to_end_headers<'a>(
    request: &'a CapturedRequest,
    uri: &Uri,
) -> Result<Vec<Field<'a>>, CurlUnavailable> {
    let entries = request.headers().entries();
    let names =
        captured_end_to_end_header_names(entries.iter().map(|entry| (entry.name(), entry.value())));
    let authority = uri.authority().map(http::uri::Authority::as_str);
    let mut fields = Vec::new();
    for entry in entries {
        let name = entry.name();
        if !names
            .iter()
            .any(|kept| kept.as_str().eq_ignore_ascii_case(name))
            || name.eq_ignore_ascii_case(http::header::CONTENT_LENGTH.as_str())
            || (name.eq_ignore_ascii_case(http::header::HOST.as_str())
                && authority.is_some_and(|authority| entry.value().eq_ignore_ascii_case(authority)))
        {
            continue;
        }
        // The capture never retains these values. `Proxy-Authorization` is
        // hop-by-hop and was already dropped above.
        if is_sensitive_request_header(name) {
            fields.push(Field { name, value: None });
            continue;
        }
        if entry.value().contains(char::REPLACEMENT_CHARACTER) {
            return Err(CurlUnavailable::UnreproducibleHeader(name.to_owned()));
        }
        fields.push(Field {
            name,
            value: Some(entry.value()),
        });
    }
    Ok(fields)
}

/// Returns the complete request body, or `None` when the request had none.
fn request_body(request: &CapturedRequest) -> Result<Option<Vec<u8>>, CurlUnavailable> {
    let headers = request.headers();
    let length = headers.get(http::header::CONTENT_LENGTH.as_str()).next();
    let chunked = headers
        .get(http::header::TRANSFER_ENCODING.as_str())
        .next()
        .is_some();
    // A declared body, even an empty one, is sent with `--data-binary`.
    let declared = length.is_some() || chunked;
    let Some(preview) = request.body() else {
        let empty = !chunked && length.is_none_or(|length| length.trim() == "0");
        return if empty {
            Ok(declared.then(Vec::new))
        } else {
            Err(CurlUnavailable::BodyNotCaptured)
        };
    };
    let snapshot = preview.snapshot().ok_or(CurlUnavailable::BodyInProgress)?;
    if !snapshot.is_complete() {
        return Err(match snapshot.lifecycle() {
            BodyLifecycle::Streaming => CurlUnavailable::BodyInProgress,
            BodyLifecycle::Interrupted | BodyLifecycle::Cancelled => {
                CurlUnavailable::BodyIncomplete
            }
            BodyLifecycle::Complete if snapshot.retention() == BodyRetention::Omitted => {
                CurlUnavailable::BodyNotCaptured
            }
            BodyLifecycle::Complete => CurlUnavailable::BodyTruncated {
                retained: snapshot.bytes().len(),
                observed: snapshot.observed_bytes(),
            },
        });
    }
    let body = snapshot.bytes();
    Ok((declared || !body.is_empty()).then(|| body.to_vec()))
}

fn render(
    method: &Method,
    uri: &Uri,
    headers: &[Field<'_>],
    body: Option<&[u8]>,
    redacted: RedactedHeaders,
) -> CurlCommand {
    let url = uri.to_string();
    let mut text = String::new();
    let data = body.map(|bytes| body_argument(&mut text, bytes));
    // --data-binary implies POST. Without a body curl defaults to GET.
    let default_method = if body.is_some() {
        Method::POST
    } else {
        Method::GET
    };
    text.push_str("curl ");
    if *method == Method::HEAD && body.is_none() {
        text.push_str("--head ");
    } else if *method != default_method {
        let _infallible = write!(text, "-X {} ", word(method.as_str()));
    }
    text.push_str(&quote(&url));
    if url.contains(['[', ']', '{', '}']) {
        argument(&mut text, "--globoff");
    }

    let redacted_names = append_headers(&mut text, headers, redacted);
    // Suppress defaults only for headers that were absent from the capture.
    let has = |name: &str| {
        headers
            .iter()
            .any(|field| field.name.eq_ignore_ascii_case(name))
    };
    let body_defaults = body.is_some().then_some(["Content-Type", "Expect"]);
    for name in ["User-Agent", "Accept"]
        .into_iter()
        .chain(body_defaults.into_iter().flatten())
    {
        if !has(name) {
            argument(&mut text, format_args!("-H {}", quote(&format!("{name}:"))));
        }
    }
    if let Some(data) = data {
        argument(&mut text, format_args!("--data-binary {data}"));
    }
    if has("accept-encoding") {
        argument(&mut text, "--compressed");
    }

    CurlCommand {
        text,
        redacted: redacted_names,
        placeholders: redacted == RedactedHeaders::Placeholder,
    }
}

fn argument(text: &mut String, value: impl std::fmt::Display) {
    let _infallible = write!(text, "{CONTINUATION}{value}");
}

/// Keep the shell input and curl's data argument together. A leading `@`
/// makes curl read a file, so send that case and binary data through stdin.
fn body_argument(prefix: &mut String, body: &[u8]) -> String {
    match std::str::from_utf8(body) {
        Ok(text) if is_printable(text) && !text.starts_with('@') => quote(text),
        _ => {
            let _infallible = write!(prefix, "printf {} | ", quote(&printf_format(body)));
            "@-".to_owned()
        }
    }
}

fn append_headers(
    text: &mut String,
    headers: &[Field<'_>],
    redacted: RedactedHeaders,
) -> Vec<String> {
    let mut redacted_names = Vec::new();
    for field in headers {
        let value = if let Some(value) = field.value {
            value
        } else {
            let name = field.name.to_ascii_lowercase();
            if !redacted_names.contains(&name) {
                redacted_names.push(name);
            }
            if redacted == RedactedHeaders::Omit {
                continue;
            }
            CURL_REDACTED_PLACEHOLDER
        };
        argument(
            text,
            format_args!("-H {}", quote(&header_argument(field.name, value))),
        );
    }
    redacted_names
}

/// Formats one `-H` value. curl drops a header given as `name:`, so an
/// empty value uses its `name;` form, which sends the header empty.
fn header_argument(name: &str, value: &str) -> String {
    if value.is_empty() {
        format!("{name};")
    } else {
        format!("{name}: {value}")
    }
}

/// Reports whether `text` can be pasted inside single quotes as is: no
/// control characters other than tab and line feed.
fn is_printable(text: &str) -> bool {
    text.chars()
        .all(|character| matches!(character, '\t' | '\n') || !character.is_control())
}

/// Writes `value` bare when it has no shell-special characters, as for
/// standard methods, and quotes it otherwise.
fn word(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        value.to_owned()
    } else {
        quote(value)
    }
}

/// Quotes `value` as one POSIX-shell word. Inside single quotes every byte
/// is literal; a single quote itself ends the quote, is escaped, and reopens it.
fn quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for character in value.chars() {
        if character == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(character);
        }
    }
    quoted.push('\'');
    quoted
}

/// Encodes arbitrary bytes as a POSIX `printf` format that prints exactly
/// those bytes, including NUL, which no shell argument can carry. A leading
/// `-` is escaped too, or bash and dash would read the format as an option.
fn printf_format(bytes: &[u8]) -> String {
    let mut format = String::with_capacity(bytes.len() * 2);
    for (index, &byte) in bytes.iter().enumerate() {
        match byte {
            b'-' if index == 0 => format.push_str("\\055"),
            b'\\' => format.push_str("\\\\"),
            b'%' => format.push_str("%%"),
            b' '..=b'~' => format.push(char::from(byte)),
            _ => {
                let _infallible = write!(format, "\\{byte:03o}");
            }
        }
    }
    format
}

#[cfg(test)]
mod tests;
