//! Tests for TLS inspection configuration and negotiation.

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
    let h2_server_settings = HttpsInspection::new(ca_dir.clone())
        .with_additional_upstream_root(ca.certificate_path().to_owned())
        .with_http2(true);
    let (h2_server_inspector, _) = TlsInspector::open(&h2_server_settings)?;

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

        let upstream_server = h2_server_inspector.prepare(&destination)?;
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

#[tokio::test]
async fn http1_connector_declines_http2_when_enabled() -> Result<(), Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let ca_dir = root.path().join("ca");
    let ca = CaInfo::load_or_create(&ca_dir)?;
    let destination = Destination::from_authority(&Authority::from_static("example.com"))?;
    let settings = HttpsInspection::new(ca_dir)
        .with_additional_upstream_root(ca.certificate_path().to_owned())
        .with_http2(true);
    let (inspector, _) = TlsInspector::open(&settings)?;
    let upstream_server = inspector.prepare(&destination)?;
    let (client_io, server_io) = duplex(4096);
    let (server, client) = tokio::join!(
        upstream_server.accept(server_io),
        inspector
            .http1_connector
            .connect(destination.server_name.clone(), client_io)
    );
    let server = server?;
    let client = client?;
    assert_eq!(server.get_ref().1.alpn_protocol(), Some(ALPN_HTTP_1_1));
    assert_eq!(client.get_ref().1.alpn_protocol(), Some(ALPN_HTTP_1_1));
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
