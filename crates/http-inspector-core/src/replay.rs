//! Manual request replay: draft validation and execution dispatch.

mod draft;

pub use crate::interception::ReplayTask;
use crate::interception::{ProxyHandle, ReplayExecutionError, execute_replay};
pub use draft::{
    REPLAY_BODY_FILE_LIMIT_BYTES, ReplayBodyFileError, ReplayDraft, ReplayError, ReplayField,
    ReplayHeaderError, ReplayUrlError,
};

impl ProxyHandle {
    /// Sends a user-approved draft on the running proxy, recording a new exchange.
    pub fn replay(&self, draft: &ReplayDraft) -> Result<ReplayTask, ReplayError> {
        let request = draft.request(self.local_addr())?;
        execute_replay(self, request).map_err(|error| match error {
            ReplayExecutionError::ProxyNotRunning => ReplayError::ProxyNotRunning,
            ReplayExecutionError::HttpsInspectionDisabled => ReplayError::HttpsInspectionDisabled,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use http::Method;

    use super::*;
    use crate::interception::ProxyConfig;
    use http_inspector_exchange::{
        BodyPreviewWriter, CaptureSource, CapturedRequest, ExchangeWriter, HeaderPreview, RecordId,
        SessionId,
    };

    fn sample_draft(url: &str) -> Result<ReplayDraft, ReplayError> {
        let writer = ExchangeWriter::start(
            RecordId::new(1),
            SessionId::next(),
            CaptureSource::HttpProxy,
            CapturedRequest::new(
                Method::GET,
                url.to_owned(),
                HeaderPreview::default(),
                vec![],
            ),
        );
        let preview = BodyPreviewWriter::new(64);
        preview.complete();
        writer.attach_request_body(preview.preview());
        ReplayDraft::new(writer.exchange().clone())
    }

    #[tokio::test]
    async fn each_replay_tracks_its_own_capture_even_when_the_queue_is_full()
    -> Result<(), Box<dyn Error>> {
        use http_inspector_exchange::Outcome;
        use std::time::Duration;
        use tokio::{net::TcpListener, time::timeout};

        let server = TcpListener::bind("127.0.0.1:0").await?;
        let draft = sample_draft(&format!("http://{}/example", server.local_addr()?))?;
        let proxy = ProxyHandle::start(ProxyConfig::loopback(0).with_event_capacity(1))?;
        let limit = Duration::from_secs(5);
        let first = proxy.replay(&draft)?;
        let _first_connection = timeout(limit, server.accept()).await??;
        let second = proxy.replay(&draft)?;
        let _second_connection = timeout(limit, server.accept()).await??;
        let first_record = first.exchange().ok_or("first capture missing")?;
        let second_record = second.exchange().ok_or("second capture missing")?;
        assert_ne!(first_record.id(), second_record.id());
        assert_eq!(proxy.dropped_records(), 1);
        second.cancel();
        timeout(limit, async {
            while !second.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert!(matches!(second_record.outcome(), Outcome::Cancelled));
        assert!(first_record.outcome().is_in_flight());
        first.cancel();
        proxy.stop()?;
        Ok(())
    }

    #[test]
    fn replay_reports_https_inspection_disabled_and_stopped_proxy() -> Result<(), Box<dyn Error>> {
        let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;

        let secure_draft = sample_draft("https://example.test/secure")?;
        let https_error = proxy
            .replay(&secure_draft)
            .err()
            .ok_or("HTTPS replay without inspection must fail")?;
        assert!(
            matches!(https_error, ReplayError::HttpsInspectionDisabled),
            "{https_error:?}"
        );
        assert_eq!(
            https_error.to_string(),
            "Enable HTTPS inspection before replaying HTTPS"
        );

        proxy.halt_for_test()?;

        let plain_draft = sample_draft("http://example.test/plain")?;
        let stopped_error = proxy
            .replay(&plain_draft)
            .err()
            .ok_or("replay on stopped proxy must fail")?;
        assert!(
            matches!(stopped_error, ReplayError::ProxyNotRunning),
            "{stopped_error:?}"
        );
        assert_eq!(stopped_error.to_string(), "Start the proxy before sending");
        Ok(())
    }
}
