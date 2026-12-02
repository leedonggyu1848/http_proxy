//! Helpers shared by the upstream pool integration tests.
//!
//! Not a test binary: the directory has no `main.rs`, and the items are `pub`
//! so a crate that skips one does not report dead code.

use std::io;
use std::sync::Arc;

use http_inspector_core::interception::ProxyHandle;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::common::{TEST_TIMEOUT, TestError, read_headers};

pub async fn read_one_http_response<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let headers = read_headers(stream).await?;
    let header_text = String::from_utf8_lossy(&headers);
    let mut content_length = 0_usize;
    for line in header_text.lines().skip(1) {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0_u8; content_length];
    stream.read_exact(&mut body).await?;
    Ok((headers, body))
}

pub async fn read_optional_headers<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> io::Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    while !data.ends_with(b"\r\n\r\n") {
        let mut byte = [0_u8; 1];
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Ok(None);
        }
        data.extend_from_slice(&byte);
    }
    Ok(Some(data))
}

pub async fn read_optional_request_with_body<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    let Some(headers) = read_optional_headers(stream).await? else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&headers);
    let mut content_length = 0_usize;
    for line in text.lines().skip(1) {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0_u8; content_length];
    stream.read_exact(&mut body).await?;
    Ok(Some((headers, body)))
}

pub fn test_tls_server(sans: Vec<String>) -> Result<(TlsAcceptor, String), TestError> {
    test_tls_server_with_alpn(sans, &[b"http/1.1"])
}

pub fn test_tls_server_with_alpn(
    sans: Vec<String>,
    alpn: &[&[u8]],
) -> Result<(TlsAcceptor, String), TestError> {
    let root_key = KeyPair::generate()?;
    let mut root_params = CertificateParams::default();
    let now = time::OffsetDateTime::now_utc();
    root_params.not_before = now - time::Duration::days(1);
    root_params.not_after = now + time::Duration::days(30);
    root_params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    root_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let mut root_name = DistinguishedName::new();
    root_name.push(DnType::CommonName, "HTTP Inspector Pool Test Root");
    root_params.distinguished_name = root_name;
    let root_certificate = root_params.self_signed(&root_key)?;
    let root_pem = root_certificate.pem();
    let issuer = Issuer::new(root_params, root_key);

    let server_key = KeyPair::generate()?;
    let mut server_params = CertificateParams::new(sans)?;
    server_params.not_before = now - time::Duration::days(1);
    server_params.not_after = now + time::Duration::days(7);
    server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    server_params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    let server_certificate = server_params.signed_by(&server_key, &issuer)?;
    let private_key = PrivatePkcs8KeyDer::from(server_key.serialize_der()).into();
    let mut config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![server_certificate.der().clone()], private_key)?;
    config.alpn_protocols = alpn.iter().map(|protocol| protocol.to_vec()).collect();
    Ok((TlsAcceptor::from(Arc::new(config)), root_pem))
}

pub async fn connect_inspected(
    proxy: &ProxyHandle,
    host: &str,
    upstream_port: u16,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, TestError> {
    connect_inspected_with_alpn(proxy, host, upstream_port, &[b"http/1.1"]).await
}

pub async fn connect_inspected_with_alpn(
    proxy: &ProxyHandle,
    host: &str,
    upstream_port: u16,
    alpn: &[&[u8]],
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, TestError> {
    let ca_path = proxy
        .ca_info()
        .ok_or("inspection CA metadata missing")?
        .certificate_path();
    let mut roots = RootCertStore::empty();
    let certificates = CertificateDer::pem_file_iter(ca_path)?.collect::<Result<Vec<_>, _>>()?;
    for certificate in certificates {
        roots.add(certificate)?;
    }
    let mut client_config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_config.alpn_protocols = alpn.iter().map(|protocol| protocol.to_vec()).collect();
    let connector = TlsConnector::from(Arc::new(client_config));

    let mut client = TcpStream::connect(proxy.local_addr()).await?;
    let connect =
        format!("CONNECT {host}:{upstream_port} HTTP/1.1\r\nHost: {host}:{upstream_port}\r\n\r\n");
    client.write_all(connect.as_bytes()).await?;
    let response = timeout(TEST_TIMEOUT, read_headers(&mut client)).await??;
    if !response.starts_with(b"HTTP/1.1 200 OK") {
        return Err("CONNECT did not succeed".into());
    }
    let server_name = ServerName::try_from(host.to_owned())?;
    Ok(timeout(TEST_TIMEOUT, connector.connect(server_name, client)).await??)
}
