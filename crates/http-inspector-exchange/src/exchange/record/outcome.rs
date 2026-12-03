//! What became of an exchange once it left the in-flight state.

#[cfg(doc)]
use crate::exchange::BodyPreview;
use crate::exchange::{CapturedResponse, FailureStage, TunnelPreview, TunnelState};

/// What became of an exchange.
///
/// An exchange starts [`InFlight`](Self::InFlight) and moves to exactly one
/// other state. Body streaming after the response head is tracked by the
/// response's [`BodyPreview`], not by this state.
#[derive(Clone, Debug)]
pub enum Outcome {
    /// The proxy is still working on the request.
    InFlight,
    /// Response headers arrived from the upstream server.
    Response(CapturedResponse),
    /// The proxy relays an opaque `CONNECT` tunnel that keeps updating until it ends.
    Tunnel(TunnelPreview),
    /// The proxy established a TLS inspection session for a `CONNECT` request.
    InspectionEstablished,
    /// The proxy gave up before response headers arrived.
    Failed {
        stage: FailureStage,
        message: String,
    },
    /// The client went away before the proxy settled the request.
    Cancelled,
    /// The proxy stopped before the request settled.
    Incomplete,
}

impl Outcome {
    /// Reports failures, client cancellation, and observations cut short by shutdown.
    #[must_use]
    pub fn is_failure(&self) -> bool {
        match self {
            Self::Failed { .. } | Self::Cancelled | Self::Incomplete => true,
            Self::Tunnel(tunnel) => matches!(
                tunnel.snapshot().state(),
                TunnelState::Failed { .. } | TunnelState::Incomplete
            ),
            Self::Response(response) => response.upgrade().is_some_and(|upgrade| {
                matches!(
                    upgrade.snapshot().state(),
                    TunnelState::Failed { .. } | TunnelState::Incomplete
                )
            }),
            Self::InFlight | Self::InspectionEstablished => false,
        }
    }

    /// Reports whether the exchange has not settled yet.
    #[must_use]
    pub const fn is_in_flight(&self) -> bool {
        matches!(self, Self::InFlight)
    }
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InFlight => f.write_str("In flight"),
            Self::Response(response) => write!(f, "Response {}", response.status().as_u16()),
            Self::Tunnel(_) => {
                f.write_str("CONNECT tunnel established (encrypted contents not inspected)")
            }
            Self::InspectionEstablished => f.write_str("HTTPS inspection established"),
            Self::Failed { stage, .. } => write!(f, "Failed {stage}"),
            Self::Cancelled => f.write_str("Cancelled by the client"),
            Self::Incomplete => f.write_str("Incomplete because the proxy stopped"),
        }
    }
}
