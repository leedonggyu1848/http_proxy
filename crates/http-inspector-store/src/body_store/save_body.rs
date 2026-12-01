//! Construction and accessors of `SaveBody` (one body to save) and `SavedBody`
//! (one written body file); the structs themselves live in the parent.

use std::path::{Path, PathBuf};

use http_inspector_exchange::{BodySide, Exchange, Outcome};

use super::{ContentRange, SaveBody, SaveFormat, SavedBody};

impl SaveBody {
    /// Returns the byte range of a `206 Partial Content` response body.
    #[must_use]
    pub const fn content_range(&self) -> Option<ContentRange> {
        self.content_range
    }

    /// Describes saving one body of `exchange` into `directory`.
    ///
    /// Returns `None` for a response body when no response was received.
    #[must_use]
    pub fn new(
        exchange: &Exchange,
        side: BodySide,
        format: SaveFormat,
        directory: PathBuf,
    ) -> Option<Self> {
        let request = exchange.request();
        let status = match exchange.outcome() {
            Outcome::Response(response) => Some(response.status().as_u16()),
            _ => None,
        };
        let (headers, media_type) = match (side, exchange.outcome()) {
            (BodySide::Request, _) => (request.headers(), request.media_type()),
            (BodySide::Response, Outcome::Response(response)) => {
                (response.headers(), response.media_type())
            }
            (BodySide::Response, _) => return None,
        };
        Some(Self {
            record: exchange.id(),
            side,
            format,
            directory,
            target: request.target().to_owned(),
            method: request.method().as_str().to_owned(),
            status,
            disposition: headers.get("content-disposition").next().map(str::to_owned),
            media_type: media_type.cloned(),
            encodings: headers.get("content-encoding").map(str::to_owned).collect(),
            content_range: (side == BodySide::Response && status == Some(206))
                .then(|| {
                    headers
                        .get("content-range")
                        .next()
                        .and_then(ContentRange::parse)
                })
                .flatten(),
            validator: headers
                .get("etag")
                .next()
                .or_else(|| headers.get("last-modified").next())
                .map(str::to_owned),
        })
    }
}

impl SavedBody {
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Returns the SHA-256 of the written bytes in lowercase hexadecimal.
    #[must_use]
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Explains why the saved body is incomplete, or `None` when it is complete.
    #[must_use]
    pub fn incomplete_reason(&self) -> Option<&str> {
        self.incomplete_reason.as_deref()
    }

    /// Reports whether the whole body was saved; otherwise the name ends in `.partial`.
    #[must_use]
    pub const fn complete(&self) -> bool {
        self.complete
    }
}
