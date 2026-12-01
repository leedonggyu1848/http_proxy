//! Manual request replay types. Sending goes through [`crate::capture::Capture::replay`].

pub use http_inspector_core::replay::{
    REPLAY_BODY_FILE_LIMIT_BYTES, ReplayBodyFileError, ReplayDraft, ReplayError, ReplayField,
    ReplayHeaderError, ReplayTask, ReplayUrlError,
};
