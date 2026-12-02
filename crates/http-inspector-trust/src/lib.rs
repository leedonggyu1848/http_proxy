//! HTTPS interception trust management: local CA lifecycle, leaf certificate
//! issuance, and client trust store registration.

#![forbid(unsafe_code)]

#[expect(
    clippy::redundant_pub_crate,
    reason = "crate-wide items shared by private CA, issuer, and trust modules"
)]
mod ca;
mod issuer;
mod trust;

pub use ca::{CaInfo, HttpsSetupError};
pub use issuer::HttpsInspection;
pub use issuer::{
    Destination, HttpProtocol, PreparedInspection, TlsInspector, UpstreamTlsError, UpstreamTlsKey,
    build_upstream_connector, downstream_protocol, upstream_protocol,
};
pub use trust::{CaTrustError, CaTrustStatus, CaTrustStore};
