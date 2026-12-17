use http::{Response, StatusCode};
use http_inspector_exchange::http_semantics::remove_hop_by_hop_headers_keeping_websocket_upgrade;
use hyper::body::Incoming;
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;

use super::ForwardContext;
use crate::interception::capture::{captured_response, response_body_preview};
use crate::interception::capture_context::TunnelCapture;
use crate::interception::handle::ConnectionPermit;
use crate::interception::pool::PooledConnection;
use crate::interception::{ProxyBody, empty_response, tunnel};

pub(super) fn finalize_upgrade(
    mut response: Response<Incoming>,
    conn: PooledConnection,
    client_upgrade: OnUpgrade,
    permit: Option<ConnectionPermit>,
    context: &ForwardContext<'_>,
) -> Response<ProxyBody> {
    let upstream_upgrade = hyper::upgrade::on(&mut response);
    if let Some(log) = context.capture.log.as_ref() {
        log.response_head(context.capture.id(), response.headers());
    }
    context
        .capture
        .record_response_credentials(response.headers());
    let body = response_body_preview(response.headers());
    body.complete();
    let captured = captured_response(&response, body.preview());
    let compression = tunnel::websocket::negotiated_permessage_deflate(response.headers());
    let tunnel = TunnelCapture::start_upgrade(context.capture.clone(), captured, compression);
    remove_hop_by_hop_headers_keeping_websocket_upgrade(response.headers_mut());
    let (parts, _body) = response.into_parts();
    // The HTTP/1 driver hands its stream to OnUpgrade; aborting it would
    // close the upgraded connection before the relay can take ownership.
    drop(conn);
    tokio::spawn(async move {
        let _permit = permit;
        let client = async { client_upgrade.await.map(TokioIo::new) };
        let upstream = async { upstream_upgrade.await.map(TokioIo::new) };
        tunnel::relay_upgrade(client, upstream, tunnel).await;
    });
    Response::from_parts(
        parts,
        empty_response(StatusCode::SWITCHING_PROTOCOLS).into_body(),
    )
}
