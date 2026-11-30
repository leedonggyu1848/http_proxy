//! Rendering tests for the body view, grouped by concern.
//! Child modules share helpers through `support`.

// `#[cfg(test)]` is redundant here but lets `scripts/check-boundaries.py`,
// which only follows `#[cfg(test)] mod` declarations, see test code.
#[cfg(test)]
mod alignment;
#[cfg(test)]
mod cache;
#[cfg(test)]
mod copy;
#[cfg(test)]
mod support;
