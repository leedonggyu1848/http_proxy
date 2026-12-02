//! Per-host leaf certificate issuance and TLS endpoints for HTTPS inspection.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use http::uri::Authority;
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream as ClientTlsStream;
use tokio_rustls::server::TlsStream as ServerTlsStream;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::ca::{CaInfo, CertificateAuthority, HttpsSetupError};

const ALPN_HTTP_1_1: &[u8] = b"http/1.1";
const ALPN_H2: &[u8] = b"h2";

/// HTTP protocol negotiated through TLS ALPN.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum HttpProtocol {
    Http1,
    Http2,
}

impl HttpProtocol {
    /// Treats absent or unrecognized ALPN as HTTP/1.1.
    #[must_use]
    pub fn from_alpn(alpn: Option<&[u8]>) -> Self {
        if alpn == Some(ALPN_H2) {
            Self::Http2
        } else {
            Self::Http1
        }
    }
}

/// Returns the protocol selected by the inspected client connection.
#[must_use]
pub fn downstream_protocol<IO>(stream: &ServerTlsStream<IO>) -> HttpProtocol {
    HttpProtocol::from_alpn(stream.get_ref().1.alpn_protocol())
}

/// Returns the protocol selected by the upstream server connection.
#[must_use]
pub fn upstream_protocol<IO>(stream: &ClientTlsStream<IO>) -> HttpProtocol {
    HttpProtocol::from_alpn(stream.get_ref().1.alpn_protocol())
}

/// Configuration for opt-in HTTPS inspection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HttpsInspection {
    ca_directory: PathBuf,
    additional_upstream_root: Option<PathBuf>,
    http2: bool,
}

impl HttpsInspection {
    /// Creates HTTPS inspection settings with a persistent CA directory.
    #[must_use]
    pub const fn new(ca_directory: PathBuf) -> Self {
        Self {
            ca_directory,
            additional_upstream_root: None,
            http2: false,
        }
    }

    /// Adds a PEM root certificate for private upstream servers.
    #[must_use]
    pub fn with_additional_upstream_root(mut self, path: PathBuf) -> Self {
        self.additional_upstream_root = Some(path);
        self
    }

    /// Enables HTTP/2 ALPN for inspected client and upstream connections.
    #[must_use]
    pub const fn with_http2(mut self, enabled: bool) -> Self {
        self.http2 = enabled;
        self
    }
}

/// Fingerprint of upstream TLS verification settings used to isolate pooled
/// HTTPS connections by certificate trust configuration.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum UpstreamTlsKey {
    /// Verifies upstream certificates only against platform native roots.
    SystemRoots,
    /// Verifies upstream certificates against platform native roots plus
    /// additional PEM root certificates whose sorted DER encodings hash to the
    /// stored SHA-256 digest.
    SystemPlusAdditionalRoots([u8; 32]),
}

pub struct TlsInspector {
    issuer: Issuer<'static, KeyPair>,
    connector: TlsConnector,
    upstream_tls_key: UpstreamTlsKey,
    http2: bool,
}

pub struct Destination {
    host: String,
    port: u16,
    server_name: ServerName<'static>,
}

pub struct PreparedInspection {
    acceptor: TlsAcceptor,
}

#[derive(Debug, Error)]
pub enum DestinationError {
    #[error("CONNECT authority has no host")]
    MissingHost,
    #[error("CONNECT authority has an invalid TLS server name: {0}")]
    InvalidServerName(String),
}

#[derive(Debug, Error)]
pub enum PrepareError {
    #[error("failed to create a leaf key: {0}")]
    Key(rcgen::Error),
    #[error("failed to create leaf parameters: {0}")]
    Parameters(rcgen::Error),
    #[error("failed to sign the leaf certificate: {0}")]
    Certificate(rcgen::Error),
    #[error("failed to configure the downstream TLS server: {0}")]
    ServerConfig(rustls::Error),
}

#[derive(Debug, Error)]
pub enum UpstreamTlsError {
    #[error("upstream TLS verification or handshake failed: {0}")]
    Handshake(std::io::Error),
}

impl TlsInspector {
    pub fn open(settings: &HttpsInspection) -> Result<(Arc<Self>, CaInfo), HttpsSetupError> {
        let (issuer, info) =
            CertificateAuthority::load_or_create(&settings.ca_directory)?.into_parts();
        let alpn = alpn_protocols(settings.http2);
        let (connector, upstream_tls_key) =
            build_upstream_connector_with_key(settings.additional_upstream_root.as_deref(), &alpn)?;
        Ok((
            Arc::new(Self {
                issuer,
                connector,
                upstream_tls_key,
                http2: settings.http2,
            }),
            info,
        ))
    }

    #[must_use]
    pub const fn upstream_tls_key(&self) -> &UpstreamTlsKey {
        &self.upstream_tls_key
    }

    pub fn prepare(&self, destination: &Destination) -> Result<PreparedInspection, PrepareError> {
        let key = KeyPair::generate().map_err(PrepareError::Key)?;
        let mut params = CertificateParams::new(vec![destination.host.clone()])
            .map_err(PrepareError::Parameters)?;
        let now = time::OffsetDateTime::now_utc();
        params.not_before = now - time::Duration::minutes(5);
        params.not_after = now + time::Duration::days(7);
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, destination.host.clone());
        params.distinguished_name = name;
        let certificate = params
            .signed_by(&key, &self.issuer)
            .map_err(PrepareError::Certificate)?;
        let private_key = PrivatePkcs8KeyDer::from(key.serialize_der()).into();
        let mut config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der().clone()], private_key)
            .map_err(PrepareError::ServerConfig)?;
        config.alpn_protocols = alpn_protocols(self.http2);
        Ok(PreparedInspection {
            acceptor: TlsAcceptor::from(Arc::new(config)),
        })
    }

    pub async fn handshake(
        &self,
        destination: &Destination,
        stream: TcpStream,
    ) -> Result<ClientTlsStream<TcpStream>, UpstreamTlsError> {
        self.connector
            .connect(destination.server_name.clone(), stream)
            .await
            .map_err(UpstreamTlsError::Handshake)
    }
}

impl Destination {
    pub fn from_authority(authority: &Authority) -> Result<Self, DestinationError> {
        let host = authority.host();
        if host.is_empty() {
            return Err(DestinationError::MissingHost);
        }
        let server_name = ServerName::try_from(host.to_owned())
            .map_err(|_| DestinationError::InvalidServerName(host.to_owned()))?;
        Ok(Self {
            host: host.to_ascii_lowercase(),
            port: authority.port_u16().unwrap_or(443),
            server_name,
        })
    }

    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn socket_target(&self) -> String {
        if self.host.parse::<IpAddr>().is_ok_and(|ip| ip.is_ipv6()) {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    #[must_use]
    pub fn absolute_target(&self, path_and_query: &str) -> String {
        let authority = if self.port == 443 {
            self.host.clone()
        } else if self.host.parse::<IpAddr>().is_ok_and(|ip| ip.is_ipv6()) {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        };
        format!("https://{authority}{path_and_query}")
    }

    pub fn matches_authority(&self, authority: &Authority) -> bool {
        authority.host().eq_ignore_ascii_case(&self.host)
            && authority.port_u16().unwrap_or(443) == self.port
    }
}

impl PreparedInspection {
    pub async fn accept<IO>(&self, io: IO) -> Result<ServerTlsStream<IO>, std::io::Error>
    where
        IO: AsyncRead + AsyncWrite + Unpin,
    {
        self.acceptor.accept(io).await
    }
}

pub fn build_upstream_connector(
    additional_root: Option<&Path>,
) -> Result<TlsConnector, HttpsSetupError> {
    build_upstream_connector_with_key(additional_root, &alpn_protocols(false))
        .map(|(connector, _)| connector)
}

fn alpn_protocols(http2: bool) -> Vec<Vec<u8>> {
    if http2 {
        vec![ALPN_H2.to_vec(), ALPN_HTTP_1_1.to_vec()]
    } else {
        vec![ALPN_HTTP_1_1.to_vec()]
    }
}

fn build_upstream_connector_with_key(
    additional_root: Option<&Path>,
    alpn: &[Vec<u8>],
) -> Result<(TlsConnector, UpstreamTlsKey), HttpsSetupError> {
    let native = rustls_native_certs::load_native_certs();
    let mut roots = RootCertStore::empty();
    let (valid, _) = roots.add_parsable_certificates(native.certs);
    if valid == 0 && additional_root.is_none() {
        return Err(HttpsSetupError::NoUpstreamRoots);
    }

    let upstream_tls_key = if let Some(path) = additional_root {
        let certificates = CertificateDer::pem_file_iter(path)
            .map_err(|_| HttpsSetupError::InvalidAdditionalRoot(path.to_owned()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| HttpsSetupError::InvalidAdditionalRoot(path.to_owned()))?;
        if certificates.is_empty() {
            return Err(HttpsSetupError::InvalidAdditionalRoot(path.to_owned()));
        }
        let mut sorted_ders: Vec<&[u8]> = certificates.iter().map(AsRef::as_ref).collect();
        sorted_ders.sort_unstable();
        let mut hasher = Sha256::new();
        for der in sorted_ders {
            let len = u64::try_from(der.len()).unwrap_or(u64::MAX);
            hasher.update(len.to_be_bytes());
            hasher.update(der);
        }
        let digest: [u8; 32] = hasher.finalize().into();
        for certificate in certificates {
            roots
                .add(certificate)
                .map_err(|_| HttpsSetupError::InvalidAdditionalRoot(path.to_owned()))?;
        }
        UpstreamTlsKey::SystemPlusAdditionalRoots(digest)
    } else {
        UpstreamTlsKey::SystemRoots
    };

    let mut config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn.to_vec();
    Ok((TlsConnector::from(Arc::new(config)), upstream_tls_key))
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    use tokio::io::duplex;

    #[test]
    fn maps_alpn_to_http_protocol() {
        assert_eq!(HttpProtocol::from_alpn(Some(b"h2")), HttpProtocol::Http2);
        assert_eq!(
            HttpProtocol::from_alpn(Some(b"http/1.1")),
            HttpProtocol::Http1
        );
        assert_eq!(HttpProtocol::from_alpn(Some(b"other")), HttpProtocol::Http1);
        assert_eq!(HttpProtocol::from_alpn(None), HttpProtocol::Http1);
    }

    #[tokio::test]
    async fn inspection_negotiates_http2_only_when_enabled() -> Result<(), Box<dyn Error>> {
        let root = tempfile::tempdir()?;
        let ca_dir = root.path().join("ca");
        let ca = CaInfo::load_or_create(&ca_dir)?;
        let mut roots = RootCertStore::empty();
        for certificate in CertificateDer::pem_file_iter(ca.certificate_path())? {
            roots.add(certificate?)?;
        }
        let destination = Destination::from_authority(&Authority::from_static("example.com"))?;

        for (enabled, expected) in [(false, HttpProtocol::Http1), (true, HttpProtocol::Http2)] {
            let settings = HttpsInspection::new(ca_dir.clone())
                .with_additional_upstream_root(ca.certificate_path().to_owned())
                .with_http2(enabled);
            let (inspector, _) = TlsInspector::open(&settings)?;
            let prepared = inspector.prepare(&destination)?;
            let mut client_config = ClientConfig::builder()
                .with_root_certificates(roots.clone())
                .with_no_client_auth();
            client_config.alpn_protocols = alpn_protocols(true);
            let client = TlsConnector::from(Arc::new(client_config));

            let (client_io, server_io) = duplex(4096);
            let (server, client) = tokio::join!(
                prepared.accept(server_io),
                client.connect(destination.server_name.clone(), client_io)
            );
            assert_eq!(downstream_protocol(&server?), expected);
            assert_eq!(upstream_protocol(&client?), expected);

            let upstream_server = inspector.prepare(&destination)?;
            let (client_io, server_io) = duplex(4096);
            let (server, client) = tokio::join!(
                upstream_server.accept(server_io),
                inspector
                    .connector
                    .connect(destination.server_name.clone(), client_io)
            );
            assert_eq!(downstream_protocol(&server?), expected);
            assert_eq!(upstream_protocol(&client?), expected);

            if enabled {
                let hls_connector = build_upstream_connector(Some(ca.certificate_path()))?;
                let (client_io, server_io) = duplex(4096);
                let (server, client) = tokio::join!(
                    upstream_server.accept(server_io),
                    hls_connector.connect(destination.server_name.clone(), client_io)
                );
                assert_eq!(downstream_protocol(&server?), HttpProtocol::Http1);
                assert_eq!(upstream_protocol(&client?), HttpProtocol::Http1);
            }
        }
        Ok(())
    }

    #[test]
    fn destination_parses_and_formats_dns_and_ip_authorities() -> Result<(), Box<dyn Error>> {
        let dns = Destination::from_authority(&Authority::from_static("Example.COM"))?;
        assert_eq!(dns.socket_target(), "example.com:443");
        assert_eq!(
            dns.absolute_target("/path?a=1"),
            "https://example.com/path?a=1"
        );
        assert!(dns.matches_authority(&Authority::from_static("EXAMPLE.com:443")));
        assert!(!dns.matches_authority(&Authority::from_static("example.com:8443")));

        let custom_port = Destination::from_authority(&Authority::from_static("127.0.0.1:8443"))?;
        assert_eq!(custom_port.socket_target(), "127.0.0.1:8443");
        assert_eq!(custom_port.absolute_target("/"), "https://127.0.0.1:8443/");
        assert!(custom_port.matches_authority(&Authority::from_static("127.0.0.1:8443")));
        assert!(!custom_port.matches_authority(&Authority::from_static("127.0.0.1")));
        Ok(())
    }

    #[test]
    fn prepares_leaf_certificate_for_dns_and_ip_destinations() -> Result<(), Box<dyn Error>> {
        let root = tempfile::tempdir()?;
        let ca_dir = root.path().join("ca");
        let ca = CaInfo::load_or_create(&ca_dir)?;
        let settings = HttpsInspection::new(ca_dir)
            .with_additional_upstream_root(ca.certificate_path().to_owned());
        let (inspector, info) = TlsInspector::open(&settings)?;
        assert_eq!(info, ca);

        for authority in ["example.com:443", "127.0.0.1:8443"] {
            let destination = Destination::from_authority(&authority.parse()?)?;
            let _prepared = inspector.prepare(&destination)?;
        }
        Ok(())
    }
}
