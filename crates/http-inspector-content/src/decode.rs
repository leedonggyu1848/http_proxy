use std::borrow::Cow;
use std::io::{self, Read};

use http_inspector_encoding::{EmptyTokens, Encodings, ParseError};

pub(crate) const PREVIEW_BYTES: usize = 8 * 1024;
const INTERMEDIATE_BYTES: u64 = 64 * 1024;

/// Reason a `Content-Encoding` body could not be decoded.
#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("Too many Content-Encoding layers to preview safely.")]
    TooManyLayers,
    #[error("Unsupported Content-Encoding: {encoding:?}. Raw bytes are retained in the full log.")]
    UnsupportedEncoding { encoding: String },
    #[error("Could not decompress the body: {source}")]
    Init {
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    PrefixDecompress(io::Error),
    #[error("Could not decompress the body ({}): {source}", encodings.join(", "))]
    Decompress {
        encodings: Vec<String>,
        #[source]
        source: io::Error,
    },
    #[error("The decompressed body is larger than {} MiB.", limit / (1024 * 1024))]
    LimitExceeded { limit: usize },
}

#[derive(Debug)]
pub enum BodyText {
    Ready {
        text: String,
        notice: Option<String>,
        /// Whether the body had more bytes than the decode limit kept.
        cut: bool,
    },
    Unavailable(String),
}

pub(crate) enum DecodedPreview<'a> {
    Ready {
        bytes: Cow<'a, [u8]>,
        notice: Option<String>,
        cut: bool,
        prefix: bool,
    },
    Unavailable(String),
}

impl DecodedPreview<'_> {
    pub(crate) fn has_binary_head(&self) -> bool {
        match self {
            Self::Ready { bytes, .. } => crate::binary::has_binary_head(bytes),
            Self::Unavailable(_) => false,
        }
    }

    pub(crate) fn into_text(self) -> BodyText {
        match self {
            Self::Ready {
                bytes,
                notice,
                cut,
                prefix,
            } => BodyText::Ready {
                text: text(&bytes, prefix),
                notice,
                cut,
            },
            Self::Unavailable(message) => BodyText::Unavailable(message),
        }
    }
}

/// Decodes `bytes` for display up to the default 8 KiB preview limit.
#[must_use]
pub fn decode(bytes: &[u8], encodings: &[&str], complete: bool) -> BodyText {
    decode_limited(bytes, encodings, complete, PREVIEW_BYTES)
}

/// Decodes `bytes` for display, keeping at most `limit` decoded bytes.
///
/// When `encodings` is non-empty, each intermediate layer is bounded to at
/// least `limit + 1` bytes (and at least the default preview intermediate
/// bound) so stacked encodings can expand up to `limit` while still stopping
/// decompression bombs.
#[must_use]
pub fn decode_limited(bytes: &[u8], encodings: &[&str], complete: bool, limit: usize) -> BodyText {
    decode_limited_bytes(bytes, encodings, complete, limit).into_text()
}

/// Decodes once, leaving the bytes available for inspection before text conversion.
pub(crate) fn decode_limited_bytes<'a>(
    bytes: &'a [u8],
    encodings: &[&str],
    complete: bool,
    limit: usize,
) -> DecodedPreview<'a> {
    let encodings = match preview_encodings(encodings) {
        Ok(encodings) => encodings,
        Err(error) => return DecodedPreview::Unavailable(error.to_string()),
    };
    if encodings.is_empty() {
        // PNG responses retain more than the text preview shows.
        let limited = bytes.len() > limit;
        let (shown, _) = bytes.split_at(bytes.len().min(limit));
        return DecodedPreview::Ready {
            bytes: Cow::Borrowed(shown),
            notice: limited
                .then(|| format!("first {} of retained bytes", format_byte_limit(limit))),
            cut: limited,
            prefix: limited || !complete,
        };
    }
    let names = encodings.names().collect::<Vec<_>>().join(", ");
    let intermediate =
        INTERMEDIATE_BYTES.max(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1));
    match read_decoded(bytes, &encodings, limit, intermediate) {
        Ok((mut decoded, error)) => {
            let limited = decoded.len() > limit;
            decoded.truncate(limit);
            if let Some(error) = error
                && (complete || decoded.is_empty())
            {
                return DecodedPreview::Unavailable(format!(
                    "Could not decompress preview ({names}): {error}. The captured data may be incomplete, invalid, or exceed preview limits."
                ));
            }
            let detail = if limited {
                format!("first {} of decoded bytes", format_byte_limit(limit))
            } else if complete {
                "complete decoded preview".to_owned()
            } else {
                "decoded prefix; compressed capture is incomplete".to_owned()
            };
            DecodedPreview::Ready {
                bytes: Cow::Owned(decoded),
                notice: Some(format!("Content-Encoding: {names} · {detail}")),
                cut: limited,
                prefix: limited || !complete,
            }
        }
        Err(error) => DecodedPreview::Unavailable(format!("Could not decompress preview: {error}")),
    }
}

pub(crate) fn format_byte_limit(limit: usize) -> String {
    const KIB: usize = 1024;
    const MIB: usize = 1024 * KIB;
    if limit >= MIB && limit.is_multiple_of(MIB) {
        format!("{} MiB", limit / MIB)
    } else if limit >= KIB && limit.is_multiple_of(KIB) {
        format!("{} KiB", limit / KIB)
    } else {
        format!("{limit} B")
    }
}

/// Decoded bytes of a retained body, bounded like the text preview.
#[derive(Debug, Eq, PartialEq)]
pub struct DecodedPrefix {
    pub bytes: Vec<u8>,
    /// More decoded bytes exist than the preview limit keeps.
    pub cut: bool,
}

/// Decodes at most the first 8 KiB of `bytes` under the same limits as the
/// text preview, so search sees what the preview shows.
///
/// A decoding error after some output keeps that output, as an incomplete capture would.
pub fn decode_prefix(bytes: &[u8], encodings: &[&str]) -> Result<DecodedPrefix, DecodeError> {
    let encodings = preview_encodings(encodings)?;
    let mut decoded = if encodings.is_empty() {
        bytes.get(..=PREVIEW_BYTES).unwrap_or(bytes).to_vec()
    } else {
        let (decoded, error) = read_decoded(bytes, &encodings, PREVIEW_BYTES, INTERMEDIATE_BYTES)
            .map_err(DecodeError::PrefixDecompress)?;
        match error {
            Some(source) if decoded.is_empty() => {
                return Err(DecodeError::PrefixDecompress(source));
            }
            _ => decoded,
        }
    };
    let cut = decoded.len() > PREVIEW_BYTES;
    decoded.truncate(PREVIEW_BYTES);
    Ok(DecodedPrefix {
        bytes: decoded,
        cut,
    })
}

/// Removes the `Content-Encoding` layers from a complete body and returns at
/// most `limit` decoded bytes. Unencoded bodies are returned as they are.
///
/// Fails when an encoding is unsupported, the data is invalid, or decoding
/// would produce more than `limit` bytes.
pub fn decode_complete(
    bytes: &[u8],
    encodings: &[&str],
    limit: usize,
) -> Result<Vec<u8>, DecodeError> {
    let encodings = preview_encodings(encodings)?;
    if encodings.is_empty() {
        return Ok(bytes.to_vec());
    }
    // One byte past the limit on every layer, so an oversized body is
    // detected instead of silently cut.
    let intermediate = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    let (decoded, error) = read_decoded(bytes, &encodings, limit, intermediate)
        .map_err(|source| DecodeError::Init { source })?;
    if let Some(source) = error {
        return Err(DecodeError::Decompress {
            encodings: encodings.names().map(str::to_owned).collect(),
            source,
        });
    }
    if decoded.len() > limit {
        return Err(DecodeError::LimitExceeded { limit });
    }
    Ok(decoded)
}

fn preview_encodings(values: &[&str]) -> Result<Encodings, DecodeError> {
    Encodings::parse(values.iter().copied(), EmptyTokens::Keep).map_err(|error| match error {
        ParseError::TooManyLayers => DecodeError::TooManyLayers,
        ParseError::Unsupported(encoding) => DecodeError::UnsupportedEncoding { encoding },
    })
}

/// Reads at most `limit + 1` decoded bytes so callers can tell whether the
/// output was cut, and stops each inner layer after `intermediate` bytes.
fn read_decoded(
    bytes: &[u8],
    encodings: &Encodings,
    limit: usize,
    intermediate: u64,
) -> io::Result<(Vec<u8>, Option<io::Error>)> {
    let reader = encodings.reader(bytes, intermediate, 4096)?;
    let mut decoded = Vec::new();
    let error = reader
        .take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut decoded)
        .err();
    Ok((decoded, error))
}

fn text(bytes: &[u8], prefix: bool) -> String {
    let bytes = if prefix {
        match std::str::from_utf8(bytes) {
            Err(error) if error.error_len().is_none() => bytes.split_at(error.valid_up_to()).0,
            _ => bytes,
        }
    } else {
        bytes
    };
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests;
