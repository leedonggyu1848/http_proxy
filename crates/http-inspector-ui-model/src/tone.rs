//! Semantic tone tokens for exceptional UI states.

/// Meaning of an exception or state change. Normal states have no tone and
/// use the default text color. Text always states the same meaning, so the
/// tone only reinforces it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    /// Connected or running: dots only.
    Success,
    /// Needs attention: 4xx, cancelled, incomplete.
    Warning,
    /// Failure: 5xx, failed connections and tunnels, a stopped proxy.
    Danger,
}
