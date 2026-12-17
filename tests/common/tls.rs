//! In-memory TLS material for loopback test servers.

use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
};
use rustls::ServerConfig;
use rustls::pki_types::PrivatePkcs8KeyDer;
use tokio_rustls::TlsAcceptor;

use super::TestResult;

/// Builds an in-memory CA and `localhost` leaf; only the public root PEM leaves memory.
pub fn loopback_tls_acceptor() -> TestResult<(TlsAcceptor, String)> {
    let now = time::OffsetDateTime::now_utc();
    let root_key = KeyPair::generate()?;
    let mut root_params = CertificateParams::default();
    root_params.not_before = now - time::Duration::days(1);
    root_params.not_after = now + time::Duration::days(30);
    root_params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    root_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let mut root_name = DistinguishedName::new();
    root_name.push(DnType::CommonName, "Loopback Test Root");
    root_params.distinguished_name = root_name;
    let root_pem = root_params.self_signed(&root_key)?.pem();
    let issuer = Issuer::new(root_params, root_key);

    let server_key = KeyPair::generate()?;
    let mut server_params = CertificateParams::new(vec!["localhost".to_owned()])?;
    server_params.not_before = now - time::Duration::days(1);
    server_params.not_after = now + time::Duration::days(7);
    server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    server_params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    let certificate = server_params.signed_by(&server_key, &issuer)?;
    let private_key = PrivatePkcs8KeyDer::from(server_key.serialize_der()).into();
    let mut config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.der().clone()], private_key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((TlsAcceptor::from(Arc::new(config)), root_pem))
}
