//! Builder for `CONNECT` exchanges: tunnels, inspection sessions, and failures.

use std::time::Duration;

use http::{HeaderName, HeaderValue};

use super::FixtureError;
use super::head::RequestHead;
use super::route::{CONNECT_ROUTE, TUNNEL_ROUTE, check_authority, connect_reports};
use crate::capture::{ERROR_BYTES, bounded_text};
use crate::exchange::{Exchange, FailureStage, Outcome, SessionId, TunnelState, TunnelWriter};

/// Builds a `CONNECT` exchange in any state the proxy records.
#[derive(Clone, Debug)]
#[must_use]
pub struct ConnectExchangeBuilder {
    pub(super) head: RequestHead,
}

impl ConnectExchangeBuilder {
    /// Assigns the exchange to `session` instead of the shared fixture session.
    pub const fn session(mut self, session: SessionId) -> Self {
        self.head.session = Some(session);
        self
    }

    /// Appends one request header as the client sent it.
    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.head.headers.append(name, value);
        self
    }

    /// Sets how long connecting to the upstream server took. Only a relayed
    /// tunnel records it, as the proxy does; without one it records zero.
    pub const fn connect_time(mut self, duration: Duration) -> Self {
        self.head.connect = Some(duration);
        self
    }

    /// Returns a `CONNECT` request the proxy has not answered yet.
    #[must_use]
    pub fn in_flight(self) -> Exchange {
        self.head.start(None).exchange().clone()
    }

    /// Returns a relayed tunnel that carried the given byte counts and is
    /// now in `state`; [`TunnelState::Open`] leaves it relaying.
    ///
    /// # Errors
    ///
    /// Returns [`FixtureError::Target`] for a target that is not an
    /// authority, [`FixtureError::FailureStage`] for a failure other than
    /// `Upgrade` or `Tunnel`, which are the only ones the relay records, and
    /// [`FixtureError::BytesBeforeUpgrade`] for an `Upgrade` failure with
    /// byte counts.
    pub fn tunnel(
        self,
        client_to_upstream: usize,
        upstream_to_client: usize,
        state: TunnelState,
    ) -> Result<Exchange, FixtureError> {
        check_authority(&self.head.target)?;
        if let TunnelState::Failed { stage, .. } = &state {
            match stage {
                FailureStage::Upgrade if client_to_upstream > 0 || upstream_to_client > 0 => {
                    return Err(FixtureError::BytesBeforeUpgrade);
                }
                FailureStage::Upgrade | FailureStage::Tunnel => {}
                _ => {
                    return Err(FixtureError::FailureStage {
                        stage: *stage,
                        route: TUNNEL_ROUTE,
                    });
                }
            }
        }
        let writer = self.head.start(None);
        self.head.connected_tunnel(&writer);
        let tunnel = TunnelWriter::new();
        writer.settle(Outcome::Tunnel(tunnel.preview()));
        tunnel.add_client_to_upstream(client_to_upstream);
        tunnel.add_upstream_to_client(upstream_to_client);
        match state {
            TunnelState::Open => {}
            TunnelState::Closed => tunnel.close(),
            TunnelState::Failed { stage, message } => {
                tunnel.fail(stage, bounded_text(&message, ERROR_BYTES));
            }
            TunnelState::Incomplete => tunnel.abandon(),
        }
        Ok(writer.exchange().clone())
    }

    /// Returns a `CONNECT` request whose TLS inspection session started.
    ///
    /// # Errors
    ///
    /// Returns [`FixtureError::Target`] for a target that is not an authority.
    pub fn inspection_established(self) -> Result<Exchange, FixtureError> {
        check_authority(&self.head.target)?;
        Ok(self.settle(Outcome::InspectionEstablished))
    }

    /// Returns a `CONNECT` request that failed at `stage`.
    ///
    /// # Errors
    ///
    /// Returns [`FixtureError::FailureStage`] for a stage that no `CONNECT`
    /// path reports (`Response`, `ResponseTimeout`, `UpstreamTls`), or
    /// `Tunnel`, which the relay records inside [`ConnectExchangeBuilder::tunnel`],
    /// and [`FixtureError::Target`] for a stage past `Request` with a target
    /// that is not an authority.
    pub fn fail(self, stage: FailureStage, message: &str) -> Result<Exchange, FixtureError> {
        if !connect_reports(stage) {
            return Err(FixtureError::FailureStage {
                stage,
                route: CONNECT_ROUTE,
            });
        }
        if stage != FailureStage::Request {
            check_authority(&self.head.target)?;
        }
        Ok(self.settle(Outcome::Failed {
            stage,
            message: bounded_text(message, ERROR_BYTES),
        }))
    }

    /// Returns a `CONNECT` request whose client went away before it settled.
    #[must_use]
    pub fn cancel(self) -> Exchange {
        self.settle(Outcome::Cancelled)
    }

    /// Returns a `CONNECT` request cut short because the proxy stopped.
    #[must_use]
    pub fn stop(self) -> Exchange {
        self.settle(Outcome::Incomplete)
    }

    fn settle(self, outcome: Outcome) -> Exchange {
        let writer = self.head.start(None);
        writer.settle(outcome);
        writer.exchange().clone()
    }
}
