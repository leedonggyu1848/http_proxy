#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "synthetic fixtures in tests"
)]

use http::header::{AUTHORIZATION, COOKIE};
use tokio::sync::watch;

use super::*;
use crate::download::HlsDownloadConfig;
use crate::fetch::{
    FetchError, FetchRequest, SegmentFetcher, build_http_request, fetch_segment_to_file,
};
use crate::headers::SafeRequestHeaders;
use crate::plan::{SegmentPlan, SegmentSource};
use crate::playlist::{MediaPlaylist, MediaSegment};

const COOKIE_VALUE: &str = "sid=synthetic-cookie";
const AUTH_VALUE: &str = "Bearer synthetic-token";
const ORIGIN: &str = "https://cdn.example";

fn url(raw: &str) -> HlsUrl {
    HlsUrl::parse_absolute(raw).expect("synthetic url parses")
}

pub(crate) fn plan(playlist_url: &str) -> MediaDownloadPlan {
    let playlist_url = url(playlist_url);
    let segment = MediaSegment {
        index: 0,
        media_sequence: 0,
        duration_secs: 4.0,
        title: None,
        raw_uri: "seg0.ts".to_owned(),
        url: playlist_url.resolve("seg0.ts").expect("resolves"),
    };
    MediaDownloadPlan {
        playlist: MediaPlaylist {
            url: playlist_url,
            target_duration_secs: Some(4.0),
            media_sequence: 0,
            end_list: true,
            init_map: None,
            segments: vec![segment.clone()],
            unsupported: None,
        },
        segments: vec![SegmentPlan {
            segment,
            source: SegmentSource::Fetch {
                headers: SafeRequestHeaders::default(),
            },
        }],
        cached_count: 0,
        missing_count: 1,
        reference: None,
        blocked: None,
        convert_to_mp4: true,
        suggested_file_name: "out.mp4".to_owned(),
    }
}

pub(crate) fn credentials(cookie: &str, authorization: &str) -> ManualCredentials {
    ManualCredentials::for_plan(
        &plan("https://cdn.example/v/index.m3u8"),
        ORIGIN,
        cookie,
        authorization,
    )
    .expect("valid")
    .expect("present")
}

fn request_headers(manual: Option<&ManualCredentials>, target: &str) -> http::HeaderMap {
    build_http_request(&url(target), &SafeRequestHeaders::default(), manual)
        .expect("request builds")
        .headers()
        .clone()
}

#[test]
fn field_combinations_set_only_supplied_headers() {
    let both = credentials(COOKIE_VALUE, AUTH_VALUE);
    let headers = request_headers(Some(&both), "https://cdn.example/a.ts");
    assert_eq!(headers.get(COOKIE).unwrap(), COOKIE_VALUE);
    assert_eq!(headers.get(AUTHORIZATION).unwrap(), AUTH_VALUE);
    assert!(headers.get(COOKIE).unwrap().is_sensitive());
    assert!(headers.get(AUTHORIZATION).unwrap().is_sensitive());

    let cookie_only = credentials(COOKIE_VALUE, "  ");
    let headers = request_headers(Some(&cookie_only), "https://cdn.example/a.ts");
    assert!(headers.get(COOKIE).is_some());
    assert!(headers.get(AUTHORIZATION).is_none());

    let auth_only = credentials("", AUTH_VALUE);
    let headers = request_headers(Some(&auth_only), "https://cdn.example/a.ts");
    assert!(headers.get(COOKIE).is_none());
    assert!(headers.get(AUTHORIZATION).is_some());
}

#[test]
fn blank_inputs_and_absent_credentials_attach_nothing() {
    let plan = plan("https://cdn.example/v/index.m3u8");
    assert!(
        ManualCredentials::for_plan(&plan, ORIGIN, "", "  ")
            .expect("blank is valid")
            .is_none()
    );
    let headers = request_headers(None, "https://cdn.example/a.ts");
    assert!(headers.get(COOKIE).is_none());
    assert!(headers.get(AUTHORIZATION).is_none());
}

#[test]
fn control_characters_are_rejected_without_echoing_values() {
    let plan = plan("https://cdn.example/v/index.m3u8");
    let bad = "x=1\r\nX-Injected: yes";
    let cookie = ManualCredentials::for_plan(&plan, ORIGIN, bad, "").unwrap_err();
    assert_eq!(cookie, ManualCredentialsError::InvalidCookie);
    let auth = ManualCredentials::for_plan(&plan, ORIGIN, "", "Bearer a\nb").unwrap_err();
    assert_eq!(auth, ManualCredentialsError::InvalidAuthorization);
    for error in [cookie, auth] {
        let text = format!("{error} {error:?}");
        assert!(!text.contains("Injected") && !text.contains("Bearer"));
    }
}

#[test]
fn debug_output_never_contains_values() {
    let manual = credentials(COOKIE_VALUE, AUTH_VALUE);
    let text = format!("{manual:?}");
    assert!(!text.contains("synthetic"), "{text}");
}

#[test]
fn eligibility_requires_https_downloadable_fetch_plan() {
    let https = plan("https://cdn.example:8443/v/index.m3u8");
    assert_eq!(
        https.manual_credentials_origin().as_deref(),
        Some("https://cdn.example:8443")
    );
    assert!(
        plan("http://cdn.example/v/index.m3u8")
            .manual_credentials_origin()
            .is_none()
    );

    let mut blocked = plan("https://cdn.example/v/index.m3u8");
    blocked.blocked = Some(crate::plan::HlsBlockedReason::NoSegments);
    assert!(blocked.manual_credentials_origin().is_none());

    let http = plan("http://cdn.example/v/index.m3u8");
    assert_eq!(
        ManualCredentials::for_plan(&http, "http://cdn.example", COOKIE_VALUE, "").unwrap_err(),
        ManualCredentialsError::NotEligible
    );
    assert_eq!(
        ManualCredentials::for_plan(&https, ORIGIN, COOKIE_VALUE, "").unwrap_err(),
        ManualCredentialsError::OriginMismatch
    );
}

#[test]
fn headers_attach_only_to_exact_approved_origin() {
    let manual = credentials(COOKIE_VALUE, AUTH_VALUE);
    for target in [
        "https://other.example/a.ts",
        "https://cdn.example:8443/a.ts",
        "http://cdn.example/a.ts",
        "https://sub.cdn.example/a.ts",
    ] {
        let headers = request_headers(Some(&manual), target);
        assert!(headers.get(COOKIE).is_none(), "{target}");
        assert!(headers.get(AUTHORIZATION).is_none(), "{target}");
    }
}

fn chain_sends(chain: &ManualChain, target: &str) -> bool {
    chain.credentials_for(&url(target)).is_some()
}

#[test]
fn chain_keeps_same_origin_relative_redirects() {
    let manual = credentials(COOKIE_VALUE, AUTH_VALUE);
    let first = url("https://cdn.example/a.ts");
    let mut chain = ManualChain::start(Some(&manual), &first);
    assert!(chain_sends(&chain, first.as_str()));
    let next = first.resolve("/other/b.ts").unwrap();
    chain.redirect(&first, &next);
    assert!(chain_sends(&chain, next.as_str()));
}

#[test]
fn chain_clears_permanently_after_leaving_origin() {
    let manual = credentials(COOKIE_VALUE, AUTH_VALUE);
    let a = url("https://cdn.example/a.ts");
    for detour in [
        "https://other.example/x.ts",
        "https://cdn.example:8443/x.ts",
        "http://cdn.example/x.ts",
    ] {
        let mut chain = ManualChain::start(Some(&manual), &a);
        let b = url(detour);
        chain.redirect(&a, &b);
        assert!(!chain_sends(&chain, b.as_str()));
        let back = url("https://cdn.example/y.ts");
        chain.redirect(&b, &back);
        assert!(!chain_sends(&chain, back.as_str()), "{detour}");
    }
}

#[test]
fn chain_never_enables_when_first_url_is_not_approved() {
    let manual = credentials(COOKIE_VALUE, AUTH_VALUE);
    let b = url("https://other.example/x.ts");
    let mut chain = ManualChain::start(Some(&manual), &b);
    let a = url("https://cdn.example/a.ts");
    chain.redirect(&b, &a);
    assert!(!chain_sends(&chain, a.as_str()));
}

#[test]
fn credentials_for_another_plan_origin_are_rejected_at_start() {
    let manual = credentials(COOKIE_VALUE, AUTH_VALUE);
    // Plan B on another origin whose segment lives on the approved origin A.
    let mut other = plan("https://other.example/v/index.m3u8");
    for seg in &mut other.segments {
        seg.segment.url = url("https://cdn.example/v/seg0.ts");
    }
    assert!(!manual.approves_plan(&other));
    assert!(manual.approves_plan(&plan("https://cdn.example/x/index.m3u8")));
    let config = HlsDownloadConfig::new(other, std::path::PathBuf::new(), None);
    let result = crate::start_hls_download_with_manual(config, Some(manual), || {});
    assert!(matches!(
        result,
        Err(ManualStartError::Credentials(
            ManualCredentialsError::OriginMismatch
        ))
    ));
}

#[test]
fn control_characters_at_edges_or_inside_are_rejected_per_field() {
    let plan = plan("https://cdn.example/v/index.m3u8");
    for bad in [
        "\r\n", "\n", "abc\r\n", "\ra=1", "a=1\tb", "\t", " \t ", "\u{7f}",
    ] {
        assert_eq!(
            ManualCredentials::for_plan(&plan, ORIGIN, bad, "").unwrap_err(),
            ManualCredentialsError::InvalidCookie,
            "{bad:?}"
        );
        assert_eq!(
            ManualCredentials::for_plan(&plan, ORIGIN, "", bad).unwrap_err(),
            ManualCredentialsError::InvalidAuthorization,
            "{bad:?}"
        );
    }
    for blank in ["", " ", "   "] {
        assert!(
            ManualCredentials::for_plan(&plan, ORIGIN, blank, blank)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn segment_jobs_share_one_allocation_and_release_it_on_cancel() {
    let manual = credentials(COOKIE_VALUE, AUTH_VALUE);
    assert_eq!(manual.handle_count(), 1);
    let cloned = manual.clone();
    assert_eq!(manual.handle_count(), 2);
    drop(cloned);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    cancel_tx.send(true).unwrap();
    let result = runtime.block_on(fetch_segment_to_file(
        &SegmentFetcher::new(None, None),
        FetchRequest {
            url: &url("https://cdn.example/a.ts"),
            headers: &SafeRequestHeaders::default(),
            manual: Some(&manual),
        },
        std::path::Path::new("unused"),
        &mut cancel_rx,
        |_| {},
    ));
    assert!(matches!(result, Err(FetchError::Cancelled)));
    assert_eq!(manual.handle_count(), 1);
}

#[test]
fn url_origin_validation_matches_plan_rules() {
    let manifest = url("https://cdn.example/v/manifest.mpd");
    let manual = ManualCredentials::for_url_origin(Some(&manifest), ORIGIN, COOKIE_VALUE, "")
        .unwrap()
        .unwrap();
    assert!(manual.approves(&url("https://cdn.example/v/seg.m4s")));
    assert!(!manual.approves(&url("https://media.example/v/seg.m4s")));
    assert_eq!(
        ManualCredentials::for_url_origin(None, ORIGIN, COOKIE_VALUE, "").unwrap_err(),
        ManualCredentialsError::NotEligible
    );
    let http = url("http://cdn.example/v/manifest.mpd");
    assert_eq!(
        ManualCredentials::for_url_origin(Some(&http), "http://cdn.example", COOKIE_VALUE, "")
            .unwrap_err(),
        ManualCredentialsError::NotEligible
    );
    assert_eq!(
        ManualCredentials::for_url_origin(Some(&manifest), "https://other.example", "", AUTH_VALUE)
            .unwrap_err(),
        ManualCredentialsError::OriginMismatch
    );
    assert!(
        ManualCredentials::for_url_origin(None, "", " ", "")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        ManualCredentials::for_url_origin(Some(&manifest), ORIGIN, "a\r\nb", "").unwrap_err(),
        ManualCredentialsError::InvalidCookie
    );
}
