//! CA registration in the user's trust store.
//!
//! The work blocks, so the UI runs [`register`] on its background task. The
//! async trust store calls are driven by a runtime created here, which keeps
//! the UI free of async code.

use std::path::{Path, PathBuf};
use std::sync::mpsc::SendError;

use http_inspector_core::https::CaTrustStore;
pub use http_inspector_core::https::{CaInfo, CaTrustError, CaTrustStatus, HttpsSetupError};

/// What to do with the CA in the trust store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Check,
    Install,
    Remove,
}

/// Where the CA is registered and whether it is trusted there.
#[derive(Clone, Debug)]
pub struct Registration {
    pub location: PathBuf,
    pub status: CaTrustStatus,
}

#[derive(Debug, thiserror::Error)]
pub enum RegistrationError {
    #[error(transparent)]
    Setup(#[from] HttpsSetupError),
    #[error(transparent)]
    Trust(#[from] CaTrustError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("Could not start CA registration: {0}")]
    Start(std::io::Error),
    #[error(transparent)]
    PreparedSend(#[from] SendError<()>),
    #[error("CA registration worker stopped")]
    WorkerStopped,
}

/// Loads or creates the CA in `directory`, reports it through
/// `report_prepared`, then performs `action` against the trust store.
///
/// # Errors
/// Fails when the CA cannot be prepared, the report cannot be delivered, the
/// trust store is unavailable, or the action fails.
pub fn register(
    action: Action,
    directory: &Path,
    report_prepared: impl FnOnce(CaInfo) -> Result<(), SendError<()>>,
) -> Result<Registration, RegistrationError> {
    let info = CaInfo::load_or_create(directory)?;
    report_prepared(info.clone())?;
    let store = CaTrustStore::for_current_user()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let status = runtime.block_on(async {
        match action {
            Action::Check => store.status(&info).await,
            Action::Install => store.install(&info).await,
            Action::Remove => store.remove(&info).await,
        }
    })?;
    Ok(Registration {
        location: store.location().to_owned(),
        status,
    })
}

#[cfg(test)]
mod tests;
