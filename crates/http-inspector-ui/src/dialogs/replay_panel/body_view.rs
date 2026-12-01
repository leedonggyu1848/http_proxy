//! Draft body views cached between frames: editable text and the JSON check.

use super::EDITABLE_BODY_BYTES;

/// Cached outcome of validating a JSON request body.
pub(super) enum JsonCheck {
    Valid,
    Invalid(String),
}

/// Views derived from the draft body, rebuilt only when the body changes.
pub(super) struct BodyView {
    /// Editable text, present for UTF-8 bodies small enough to lay out every frame.
    pub(super) text: Option<String>,
    /// Cached JSON check; `None` until a JSON content type first asks for it.
    pub(super) json: Option<JsonCheck>,
}

impl BodyView {
    pub(super) fn new(body: &[u8]) -> Self {
        let text = if body.len() <= EDITABLE_BODY_BYTES {
            std::str::from_utf8(body).ok().map(str::to_owned)
        } else {
            None
        };
        Self { text, json: None }
    }

    /// The JSON syntax error for `body`, parsing only on the first request after a change.
    pub(super) fn json_error(&mut self, body: &[u8]) -> Option<&str> {
        let check = self.json.get_or_insert_with(|| {
            match serde_json::from_slice::<serde_json::Value>(body) {
                Ok(_) => JsonCheck::Valid,
                Err(error) => JsonCheck::Invalid(error.to_string()),
            }
        });
        match check {
            JsonCheck::Valid => None,
            JsonCheck::Invalid(message) => Some(message.as_str()),
        }
    }
}
