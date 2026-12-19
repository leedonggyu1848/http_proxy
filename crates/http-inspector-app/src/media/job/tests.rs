use super::*;

impl Job {
    pub(in crate::media) fn test_published(id: JobId, path: PathBuf, partial: bool) -> Self {
        let mut job = Self::new(
            id,
            path.parent()
                .unwrap_or_else(|| std::path::Path::new(""))
                .to_owned(),
            JobKind::File("JPEG".into()),
            JobState::Recording(JobProgress::default()),
        );
        job.partial = partial;
        job.finish(Completion::File(FileOutcome::Completed(path, 4)));
        job
    }

    pub(in crate::media) fn test_fail(&mut self) {
        self.finish(Completion::Hls(HlsDownloadOutcome::Failed(
            HlsDownloadError::Io("failed".into()),
        )));
    }
}

#[test]
fn only_approved_origins_offer_authentication_and_history_drops_query_strings()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    for (status, origin, expected) in [
        (401, None, Status::Failed),
        (403, Some("https://example.test"), Status::Auth),
        (404, Some("https://example.test"), Status::Failed),
    ] {
        let mut job = Job::stream(
            JobId(1),
            Plan::Hls(Box::new(super::super::tests::hls_plan()?)),
            super::super::tests::target(&directory),
            None,
        );
        job.origin = origin.map(str::to_owned);
        job.finish(Completion::Hls(HlsDownloadOutcome::Failed(
            HlsDownloadError::HttpStatus {
                segment_index: 0,
                segment_number: 1,
                segment_name: "a.ts".into(),
                segment_url: "https://example.test/a.ts?sig=secret".into(),
                status,
                reason: String::new(),
            },
        )));
        assert_eq!(job.status(), expected);
        assert!(!format!("{:?}", job.hls_outcome()).contains("secret"));
        let order = job.finished_order();
        job.forget_request();
        assert!(!job.can_retry());
        assert_eq!(job.status(), Status::Failed);
        assert_eq!(job.finished_order(), order);
        assert!(job.hls_outcome().is_some());
    }
    Ok(())
}

#[test]
fn retry_drops_the_previous_attempt_and_its_progress() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut job = Job::from_recording(
        JobId(1),
        directory.path().to_owned(),
        Recording {
            id: RecordId::next(),
            name: "clip.ts".into(),
            live: false,
            segments: 1,
            bytes: 564,
            hls: true,
            quality: None,
        },
    );
    job.ready(
        Ready {
            plan: Plan::Hls(Box::new(super::super::tests::hls_plan()?)),
            origins: vec![],
            partial: false,
            quality: None,
        },
        super::super::tests::target(&directory),
    );
    assert_eq!((job.completed(), job.reused(), job.bytes()), (1, 1, 564));
    job.test_fail();
    assert!(job.can_retry());
    assert!(job.hls_outcome().is_some());
    job.retry();
    assert_eq!(job.status(), Status::Queued);
    assert_eq!((job.completed(), job.reused(), job.bytes()), (0, 0, 0));
    assert!(job.hls_outcome().is_none());
    assert!(job.finished_order().is_none());
    job.test_fail();
    job.forget_request();
    job.retry();
    assert_eq!(job.status(), Status::Failed);
    assert!(!job.can_retry());
    Ok(())
}

#[test]
fn pruning_an_unstarted_auth_request_keeps_history_without_an_engine_result()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut job = Job::stream(
        JobId(1),
        Plan::Hls(Box::new(super::super::tests::hls_plan()?)),
        super::super::tests::target(&directory),
        None,
    );
    job.require_auth();
    assert!(job.can_retry());
    let order = job.finished_order();
    job.forget_request();
    assert_eq!(job.status(), Status::Cancelled);
    assert_eq!(job.finished_order(), order);
    assert!(!job.can_retry());
    assert!(job.origin.is_none());
    assert!(job.hls_outcome().is_none());
    Ok(())
}
