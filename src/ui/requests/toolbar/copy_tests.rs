use super::CopyTarget;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
#[test]
fn formats_copy_texts_for_the_running_address() {
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 18080);
    assert_eq!(CopyTarget::Address.text(address), "http://127.0.0.1:18080");
    assert_eq!(
        CopyTarget::Curl.text(address),
        "curl --proxy http://127.0.0.1:18080 http://example.com/"
    );
    assert_eq!(
        CopyTarget::Environment.text(address),
        "HTTP_PROXY=http://127.0.0.1:18080 HTTPS_PROXY=http://127.0.0.1:18080"
    );
}
