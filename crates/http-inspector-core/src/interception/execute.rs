//! Execution of a validated replay request through a running proxy.

use std::sync::{Arc, OnceLock};

use bytes::Bytes;
use http::{Request, StatusCode};
use http_body_util::{BodyExt, Full};

use super::capture_context::CaptureContext;
use super::forward::forward_http;
use super::inspect::forward_https;
use super::upstream::{connect_deadline, resolve_within};
use super::{EngineState, ProxyHandle, failed_response, infallible_to_hyper};
use http_inspector_exchange::{CaptureSource, Exchange, FailureStage};
use http_inspector_trust::Destination;

/// Running replay; cancelling aborts the forwarding task.
pub struct ReplayTask {
    handle: tokio::task::JoinHandle<()>,
    exchange: Arc<OnceLock<Exchange>>,
}

impl ReplayTask {
    /// The live capture for this send, once it has acquired a connection slot.
    /// It remains available even if the session queue drops or evicts the record.
    #[must_use]
    pub fn exchange(&self) -> Option<&Exchange> {
        self.exchange.get()
    }

    /// Cancels pending forwarding and response consumption.
    pub fn cancel(&self) {
        self.handle.abort();
    }

    /// Whether forwarding and response consumption ended.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }
}

/// Reason the running proxy cannot execute a replay request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum ReplayExecutionError {
    #[error("Start the proxy before sending")]
    ProxyNotRunning,
    #[error("Enable HTTPS inspection before replaying HTTPS")]
    HttpsInspectionDisabled,
}

/// Executes a validated replay request on the running proxy, recording a new exchange.
pub(crate) fn execute_replay(
    proxy: &ProxyHandle,
    request: Request<Full<Bytes>>,
) -> Result<ReplayTask, ReplayExecutionError> {
    if !matches!(proxy.state(), EngineState::Running) {
        return Err(ReplayExecutionError::ProxyNotRunning);
    }
    if request.uri().scheme_str() == Some("https") && proxy.engine.inspector.is_none() {
        return Err(ReplayExecutionError::HttpsInspectionDisabled);
    }
    let engine = Arc::clone(&proxy.engine);
    let exchange = Arc::new(OnceLock::new());
    let result = Arc::clone(&exchange);
    let handle = proxy.runtime.spawn(async move {
        let Ok(_permit) = Arc::clone(&engine.connections).acquire_owned().await else {
            return;
        };
        let target = request.uri().to_string();
        let source = if request.uri().scheme_str() == Some("https") {
            CaptureSource::InspectedHttps
        } else {
            CaptureSource::HttpProxy
        };
        let capture = Arc::new(CaptureContext::start(&request, source, &target, &engine));
        let _ = result.set(capture.writer.exchange().clone());
        let request = request.map(|body| body.map_err(infallible_to_hyper).boxed());
        // Resolve before HTTPS as well, preserving the loop guard.
        let response = if source == CaptureSource::InspectedHttps {
            let reject = |message: &str| {
                failed_response(
                    &capture,
                    FailureStage::Request,
                    StatusCode::BAD_REQUEST,
                    message,
                );
            };
            let Some(authority) = request.uri().authority() else {
                return reject("the replay URL has no authority");
            };
            if let Err(failure) =
                resolve_within(connect_deadline(&engine), authority, 443, &engine).await
            {
                failure.respond(&capture);
                return;
            }
            let Ok(destination) = Destination::from_authority(authority) else {
                return reject("the replay URL authority is not a valid destination");
            };
            let Some(inspector) = engine.inspector.as_ref() else {
                return reject("HTTPS inspection was disabled before the replay started");
            };
            forward_https(request, &engine, &capture, inspector, &destination).await
        } else {
            forward_http(request, &engine, &capture).await
        };
        let mut body = response.into_body();
        while let Some(frame) = body.frame().await {
            if frame.is_err() {
                break;
            }
        }
    });
    Ok(ReplayTask { handle, exchange })
}
