//! Which proxy path records a fixture, and the failures and targets each
//! path accepts.

use http::uri::Authority;
use http::{Uri, Version};

use super::FixtureError;
use crate::exchange::{CaptureSource, FailureStage};

/// The path through the proxy that records an HTTP fixture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HttpRoute {
    Plain,
    Inspected,
}

impl HttpRoute {
    pub(super) const fn allows_version(self, version: Version) -> bool {
        match self {
            Self::Plain => matches!(version, Version::HTTP_10 | Version::HTTP_11),
            Self::Inspected => matches!(
                version,
                Version::HTTP_10 | Version::HTTP_11 | Version::HTTP_2
            ),
        }
    }

    pub(super) const fn source(self) -> CaptureSource {
        match self {
            Self::Plain => CaptureSource::HttpProxy,
            Self::Inspected => CaptureSource::InspectedHttps,
        }
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Plain => "plain HTTP requests",
            Self::Inspected => "inspected HTTPS requests",
        }
    }

    /// Reports whether the path reports a failure at `stage`. Only the
    /// inspected path makes an upstream TLS handshake; `CONNECT`-only and
    /// tunnel stages never end an HTTP exchange.
    pub(super) const fn reports(self, stage: FailureStage) -> bool {
        match stage {
            FailureStage::Request
            | FailureStage::Connect
            | FailureStage::ConnectTimeout
            | FailureStage::Response
            | FailureStage::ResponseTimeout => true,
            FailureStage::UpstreamTls => matches!(self, Self::Inspected),
            FailureStage::Upgrade | FailureStage::ClientTls | FailureStage::Tunnel => false,
        }
    }

    /// Checks that `target` is one the path forwards: an absolute URL with
    /// the path's scheme and a host.
    pub(super) fn check_target(self, target: &str) -> Result<(), FixtureError> {
        let scheme = match self {
            Self::Plain => "http",
            Self::Inspected => "https",
        };
        let forwardable = target
            .parse::<Uri>()
            .is_ok_and(|uri| uri.scheme_str() == Some(scheme) && uri.host().is_some());
        if forwardable {
            Ok(())
        } else {
            Err(FixtureError::Target {
                route: self.name(),
                expected: match self {
                    Self::Plain => "an absolute http:// URL",
                    Self::Inspected => "an absolute https:// URL",
                },
                target: target.to_owned(),
            })
        }
    }
}

/// Reports whether a `CONNECT` request that the proxy settled can have
/// failed at `stage`: before connecting (`Request`, `Connect`,
/// `ConnectTimeout`), or while starting an inspection session (`Upgrade`,
/// `ClientTls`).
pub(super) const fn connect_reports(stage: FailureStage) -> bool {
    matches!(
        stage,
        FailureStage::Request
            | FailureStage::Connect
            | FailureStage::ConnectTimeout
            | FailureStage::Upgrade
            | FailureStage::ClientTls
    )
}

pub(super) const CONNECT_ROUTE: &str = "CONNECT requests";
pub(super) const TUNNEL_ROUTE: &str = "relayed CONNECT tunnels";

/// Checks that a `CONNECT` target is an authority, as every `CONNECT`
/// outcome past the `Request` stage requires.
pub(super) fn check_authority(target: &str) -> Result<(), FixtureError> {
    target
        .parse::<Authority>()
        .map(drop)
        .map_err(|_| FixtureError::Target {
            route: CONNECT_ROUTE,
            expected: "a host:port authority",
            target: target.to_owned(),
        })
}
