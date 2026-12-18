//! Unit tests for language detection, preference persistence, catalog
//! completeness, and UI copy policy (`S1`: single-sentence tooltips).

use std::ffi::OsString;
use std::io;

use http_inspector_app::analysis::filter::{FilterKey, FilterProblem};

use super::{
    Language, LanguagePreference, LanguageSetting, detail, detect_system_language, dialogs, domain,
    language_from_locale, requests, toolbar,
};

const LANGUAGES: [Language; 2] = [Language::English, Language::Korean];

fn env_from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl FnMut(&str) -> Option<OsString> + 'a {
    move |name| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(value))
    }
}

fn is_closing_punctuation(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '”' | '’' | ')' | ']' | '»' | '」' | '』')
}

/// Checks the `S1` tooltip policy from `.agents/skills/ui-unslop/SKILL.md`:
/// a tooltip must be a single line and at most one sentence.
fn is_single_sentence(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return false;
    }
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    for (pos, &(byte_idx, ch)) in chars.iter().enumerate() {
        if !matches!(ch, '.' | '!' | '?') {
            continue;
        }
        if ch == '.' && is_abbreviation_before(trimmed, byte_idx) {
            continue;
        }
        let mut after = pos + 1;
        while let Some(&(_, closing)) = chars.get(after) {
            if is_closing_punctuation(closing) {
                after += 1;
            } else {
                break;
            }
        }
        let Some(&(_, next)) = chars.get(after) else {
            continue;
        };
        if !next.is_whitespace() {
            // Part of a filename, extension, IP address, or HTTP version (e.g. `.har`, `1.1`).
            continue;
        }
        // Any remaining non-whitespace characters after this terminal punctuation
        // (and optional closing quote/bracket) indicate a second sentence.
        if chars
            .iter()
            .skip(after + 1)
            .any(|&(_, trailing)| !trailing.is_whitespace())
        {
            return false;
        }
    }
    true
}

fn is_abbreviation_before(text: &str, dot_index: usize) -> bool {
    let prefix = &text[..dot_index];
    prefix.ends_with("e.g") || prefix.ends_with("i.e")
}

/// Collects `(catalog_name, field_name, value)` for every static catalog entry.
fn all_static_entries(lang: Language) -> Vec<(&'static str, &'static str, &'static str)> {
    let mut all = Vec::new();
    let mut push = |catalog: &'static str, entries: Vec<(&'static str, &'static str)>| {
        for (field, value) in entries {
            all.push((catalog, field, value));
        }
    };

    push("shared", lang.shared().entries());
    push("shared.tooltips", lang.shared().tooltips.entries());
    push("toolbar", lang.toolbar().entries());
    push("toolbar.tooltips", lang.toolbar().tooltips.entries());
    push("requests", lang.requests().entries());
    push("requests.tooltips", lang.requests().tooltips.entries());
    push("detail", lang.detail().entries());
    push("detail.tooltips", lang.detail().tooltips.entries());
    push("process", lang.process().entries());
    push("map", lang.map().entries());
    push("map.tooltips", lang.map().tooltips.entries());
    push("dialogs::browser", lang.browser().entries());
    push(
        "dialogs::browser.tooltips",
        lang.browser().tooltips.entries(),
    );
    push("dialogs::terminal", lang.terminal().entries());
    push(
        "dialogs::terminal.tooltips",
        lang.terminal().tooltips.entries(),
    );
    push("dialogs::ca", lang.ca().entries());
    push("dialogs::ca.tooltips", lang.ca().tooltips.entries());
    push(
        "dialogs::ca",
        vec![("keychain_help", dialogs::ca::keychain_help(lang))],
    );
    push("dialogs::copy_curl", lang.copy_curl().entries());
    push(
        "dialogs::copy_curl.tooltips",
        lang.copy_curl().tooltips.entries(),
    );
    push("dialogs::har", lang.har().entries());
    push("dialogs::har.tooltips", lang.har().tooltips.entries());
    push("dialogs::save", lang.save().entries());
    push("dialogs::save.tooltips", lang.save().tooltips.entries());
    push("dialogs::bulk_save", lang.bulk_save().entries());
    push(
        "dialogs::bulk_save.tooltips",
        lang.bulk_save().tooltips.entries(),
    );
    push("dialogs::body_saving", lang.body_saving().entries());
    push(
        "dialogs::body_saving.tooltips",
        lang.body_saving().tooltips.entries(),
    );
    push("dialogs::range_merge", lang.range_merge().entries());
    push(
        "dialogs::range_merge.tooltips",
        lang.range_merge().tooltips.entries(),
    );
    push("dialogs::replay", lang.replay().entries());
    push("dialogs::replay.tooltips", lang.replay().tooltips.entries());
    push("dialogs::hls", lang.hls().entries());
    push("dialogs::dash", lang.dash().entries());
    push("dialogs::downloads", lang.downloads().entries());
    push("websocket", lang.websocket().entries());

    all
}

/// Collects `(catalog_name, field_name, value)` for every static tooltip field.
fn all_static_tooltips(lang: Language) -> Vec<(&'static str, &'static str, &'static str)> {
    let mut all = Vec::new();
    let mut push = |catalog: &'static str, entries: Vec<(&'static str, &'static str)>| {
        for (field, value) in entries {
            all.push((catalog, field, value));
        }
    };

    push("shared.tooltips", lang.shared().tooltips.entries());
    push("toolbar.tooltips", lang.toolbar().tooltips.entries());
    push("requests.tooltips", lang.requests().tooltips.entries());
    push("detail.tooltips", lang.detail().tooltips.entries());
    push("process", lang.process().entries());
    push("map.tooltips", lang.map().tooltips.entries());
    push(
        "dialogs::browser.tooltips",
        lang.browser().tooltips.entries(),
    );
    push(
        "dialogs::terminal.tooltips",
        lang.terminal().tooltips.entries(),
    );
    push("dialogs::ca.tooltips", lang.ca().tooltips.entries());
    push(
        "dialogs::copy_curl.tooltips",
        lang.copy_curl().tooltips.entries(),
    );
    push("dialogs::har.tooltips", lang.har().tooltips.entries());
    push("dialogs::save.tooltips", lang.save().tooltips.entries());
    push(
        "dialogs::bulk_save.tooltips",
        lang.bulk_save().tooltips.entries(),
    );
    push(
        "dialogs::body_saving.tooltips",
        lang.body_saving().tooltips.entries(),
    );
    push(
        "dialogs::range_merge.tooltips",
        lang.range_merge().tooltips.entries(),
    );
    push("dialogs::replay.tooltips", lang.replay().tooltips.entries());

    all
}

#[test]
fn all_catalog_strings_are_non_empty_in_every_language() {
    for lang in LANGUAGES {
        let entries = all_static_entries(lang);
        assert!(
            !entries.is_empty(),
            "catalog entry list must not be empty for {lang:?}"
        );
        for (catalog, field, value) in entries {
            assert!(
                !value.trim().is_empty(),
                "{catalog}.{field} resolved to empty text for {lang:?}"
            );
        }
    }
}

#[test]
fn all_static_tooltips_follow_s1_single_sentence_rule() {
    for lang in LANGUAGES {
        for (catalog, field, value) in all_static_tooltips(lang) {
            assert!(
                is_single_sentence(value),
                "S1 violation: tooltip {catalog}.{field} for {lang:?} must be at most one sentence: {value:?}"
            );
        }
    }
}

fn all_curl_unavailable_variants() -> Vec<http_inspector_app::interop::curl::CurlUnavailable> {
    use http_inspector_app::interop::curl::CurlUnavailable;

    let variants = vec![
        CurlUnavailable::Tunnel,
        CurlUnavailable::TruncatedUrl,
        CurlUnavailable::UnsupportedUrl,
        CurlUnavailable::OmittedHeaders,
        CurlUnavailable::UnreproducibleHeader("X-Raw".to_owned()),
        CurlUnavailable::BodyInProgress,
        CurlUnavailable::BodyIncomplete,
        CurlUnavailable::BodyTruncated {
            retained: 8192,
            observed: 65536,
        },
        CurlUnavailable::BodyNotCaptured,
    ];
    for variant in &variants {
        // Exhaustive match so new `CurlUnavailable` variants must be added to this test.
        match variant {
            CurlUnavailable::Tunnel
            | CurlUnavailable::TruncatedUrl
            | CurlUnavailable::UnsupportedUrl
            | CurlUnavailable::OmittedHeaders
            | CurlUnavailable::UnreproducibleHeader(_)
            | CurlUnavailable::BodyInProgress
            | CurlUnavailable::BodyIncomplete
            | CurlUnavailable::BodyTruncated { .. }
            | CurlUnavailable::BodyNotCaptured => {}
        }
    }
    variants
}

fn all_matcher_error_variants() -> Vec<http_inspector_app::analysis::search::MatcherError> {
    use http_inspector_app::analysis::search::MatcherError;

    let variants = vec![
        MatcherError::Empty,
        MatcherError::Regex("unclosed group".to_owned()),
    ];
    for variant in &variants {
        match variant {
            MatcherError::Empty | MatcherError::Regex(_) => {}
        }
    }
    variants
}

const FULL_LOG_RUNTIME_SAMPLES: &[&str] = &[
    "Session logging stopped because its writer disconnected; the log is incomplete",
    "The session journal queue is unavailable; the log is incomplete",
    "Session logging failed; the log is incomplete: disk full",
    "Session logging is busy; retry saving the log shortly",
    "The session journal snapshot ended early",
];

const HLS_SEGMENT_FAILURE_SAMPLES: &[&str] = &[
    "HTTP 403 Forbidden on segment #1 (seg001.ts)",
    "Too many redirects on segment #2 (seg002.ts)",
    "Invalid redirect on segment #3 (seg003.ts): missing Location",
    "Network error on segment #4 (seg004.ts): connection reset",
    "Decoding failed on segment #5 (seg005.ts): invalid gzip",
    "Cached segment #6 (seg006.ts) could not be read: permission denied",
    "Segment #7 (seg007.image) is not MPEG-TS: no 0x47 sync pattern found",
    "TLS setup failed: certificate error",
    "File write failed: disk full",
];

fn filter_diagnostic_samples() -> [FilterProblem; 6] {
    [
        FilterProblem::UnclosedQuote,
        FilterProblem::EmptyTerm,
        FilterProblem::ReservedKey("body".into()),
        FilterProblem::UnknownKey("foo".into()),
        FilterProblem::MissingValue(FilterKey::Status),
        FilterProblem::InvalidValue {
            key: FilterKey::Status,
            value: "abc".into(),
        },
    ]
}

fn dynamic_tooltip_samples(lang: Language) -> Vec<(&'static str, String)> {
    let mut samples = vec![
        ("detail::focus_filter", detail::focus_filter(lang, "Ctrl+F")),
        (
            "detail::background_search_unavailable",
            detail::background_search_unavailable(lang, "worker stopped"),
        ),
        (
            "detail::search_coverage_detail",
            detail::search_coverage_detail(lang, 2, 1, 1, 256).unwrap_or_default(),
        ),
        (
            "detail::search_coverage_notice",
            detail::search_coverage_notice(lang, 2, 1, 1, 8).unwrap_or_default(),
        ),
        (
            "toolbar::switch_to_requests",
            toolbar::switch_to_requests(lang, "Ctrl+1"),
        ),
        (
            "toolbar::switch_to_map",
            toolbar::switch_to_map(lang, "Ctrl+2"),
        ),
        (
            "toolbar::older_removed_hint",
            toolbar::older_removed_hint(lang, 5000),
        ),
        (
            "toolbar::url_map_limit_hint",
            toolbar::url_map_limit_hint(lang, 2000),
        ),
        (
            "toolbar::log_body_limit_hint",
            toolbar::log_body_limit_hint(lang, "64 MiB"),
        ),
        (
            "dialogs::copy_curl::redacted_placeholders_hint",
            dialogs::copy_curl::redacted_placeholders_hint(lang),
        ),
        (
            "dialogs::body_saving::init_open_failed",
            dialogs::body_saving::init_open_failed(lang, "permission denied"),
        ),
        (
            "requests::save_body_tooltip",
            requests::save_body_tooltip(lang, "/tmp/captures"),
        ),
        (
            "requests::save_body_tooltip_empty",
            requests::save_body_tooltip(lang, ""),
        ),
        (
            "domain::full_log_error",
            domain::full_log_error(lang, &io::Error::other("disk full")),
        ),
    ];

    push_domain_tooltip_samples(lang, &mut samples);
    samples
}

fn push_domain_tooltip_samples(lang: Language, samples: &mut Vec<(&'static str, String)>) {
    for variant in &all_curl_unavailable_variants() {
        samples.push((
            "domain::curl_unavailable",
            domain::curl_unavailable(lang, variant),
        ));
    }
    for variant in &all_matcher_error_variants() {
        samples.push((
            "domain::matcher_error",
            domain::matcher_error(lang, variant),
        ));
    }
    for raw in FULL_LOG_RUNTIME_SAMPLES {
        samples.push((
            "domain::localize_full_log_runtime_error",
            domain::localize_full_log_runtime_error(lang, raw),
        ));
    }
    for raw in HLS_SEGMENT_FAILURE_SAMPLES {
        samples.push((
            "domain::localize_hls_segment_failure",
            domain::localize_hls_segment_failure(lang, raw),
        ));
    }
    for problem in filter_diagnostic_samples() {
        samples.push((
            "domain::localize_filter_diagnostic",
            domain::localize_filter_diagnostic(lang, &problem),
        ));
    }
}

#[test]
fn dynamic_tooltips_follow_s1_single_sentence_rule() {
    for lang in LANGUAGES {
        for (name, value) in dynamic_tooltip_samples(lang) {
            assert!(
                !value.trim().is_empty() && is_single_sentence(&value),
                "S1 violation: dynamic tooltip {name} for {lang:?} must be a non-empty single sentence: {value:?}"
            );
        }
    }
}

#[test]
fn single_sentence_detector_accepts_one_sentence_and_rejects_multiple() {
    let valid_cases = [
        "Save the listed requests as a HAR 1.2 file, without bodies.",
        "Loopback port to listen on; 0 picks a free port.",
        "Save bodies into a new folder with a manifest.json.",
        "What is captured?",
        "무엇이 캡처되나요?",
        "디코딩된 본문을 저장 폴더에 저장합니다.",
        "Use e.g. 127.0.0.1 for local HTTP/1.1 tests.",
        "Click \"Save.\"",
        "Save bodies (e.g. manifest.json) to disk.",
        "Use \"manifest.json\" here.",
    ];
    for case in valid_cases {
        assert!(is_single_sentence(case), "expected valid: {case:?}");
    }

    let invalid_cases = [
        "",
        "   ",
        "First sentence. Second sentence.",
        "첫 번째 문장입니다. 두 번째 문장입니다.",
        "Question? Answer.",
        "Warning! Do not proceed.",
        "Click \"Save.\" Then reopen.",
        "(First sentence.) Second sentence.",
        "\"복사했습니다.\" 다시 시도하세요.",
        "Is it \"ready?\" Yes.",
        "Watch out!) Now stop.",
        "Line one\nLine two",
    ];
    for case in invalid_cases {
        assert!(!is_single_sentence(case), "expected invalid: {case:?}");
    }
}

#[test]
fn language_preference_converts_to_and_from_the_stored_setting() {
    for preference in LanguagePreference::ALL {
        assert_eq!(
            LanguagePreference::from(LanguageSetting::from(preference)),
            preference
        );
    }
}

#[test]
fn detects_system_language_following_posix_precedence() {
    assert_eq!(
        detect_system_language(env_from(&[
            ("LC_ALL", "ko_KR.UTF-8"),
            ("LC_MESSAGES", "en_US.UTF-8"),
            ("LANG", "en_US.UTF-8"),
        ])),
        Language::Korean
    );
    assert_eq!(
        detect_system_language(env_from(&[
            ("LC_ALL", "C"),
            ("LC_MESSAGES", "ko_KR.UTF-8"),
            ("LANG", "ko_KR.UTF-8"),
        ])),
        Language::English
    );
    assert_eq!(
        detect_system_language(env_from(&[
            ("LC_ALL", "   "),
            ("LC_MESSAGES", "ko-KR"),
            ("LANG", "en_US.UTF-8"),
        ])),
        Language::Korean
    );
    assert_eq!(
        detect_system_language(env_from(&[
            ("LC_ALL", ""),
            ("LC_MESSAGES", ""),
            ("LANG", "ko"),
        ])),
        Language::Korean
    );
    assert_eq!(detect_system_language(env_from(&[])), Language::English);
}

#[test]
fn parses_locale_variants_without_false_positives() {
    for korean in [
        "ko",
        "KO",
        "ko_KR",
        "ko-KR",
        "ko_KR.UTF-8",
        "ko_KR.utf8@modifier",
    ] {
        assert_eq!(language_from_locale(korean), Language::Korean, "{korean}");
    }
    for english in [
        "en_US.UTF-8",
        "C",
        "POSIX",
        "ja_JP.UTF-8",
        "kok_IN.UTF-8",
        "koi8-r",
        "",
    ] {
        assert_eq!(
            language_from_locale(english),
            Language::English,
            "{english}"
        );
    }
}

#[test]
fn language_menu_labels_preserve_native_endonyms() {
    for active in LANGUAGES {
        assert_eq!(LanguagePreference::English.menu_label(active), "English");
        assert_eq!(LanguagePreference::Korean.menu_label(active), "한국어");
    }
    assert_eq!(
        LanguagePreference::System.menu_label(Language::English),
        "System"
    );
    assert_eq!(
        LanguagePreference::System.menu_label(Language::Korean),
        "시스템"
    );
}

#[test]
fn replay_row_labels_name_the_row_without_values() {
    use dialogs::replay::{PairKind, remove_row_label, send_row_label};
    let en = Language::English;
    let ko = Language::Korean;
    assert_eq!(
        remove_row_label(en, PairKind::Header, "Accept", 1),
        "Remove header Accept"
    );
    assert_eq!(
        remove_row_label(en, PairKind::Query, "page", 1),
        "Remove query parameter page"
    );
    assert_eq!(
        remove_row_label(en, PairKind::Cookie, "sid", 1),
        "Remove cookie sid"
    );
    assert_eq!(
        remove_row_label(en, PairKind::Form, "name", 1),
        "Remove form field name"
    );
    assert_eq!(
        send_row_label(en, PairKind::Header, "Accept", 1),
        "Send header Accept"
    );
    assert_eq!(
        remove_row_label(en, PairKind::Query, "", 3),
        "Remove empty row 3"
    );
    assert_eq!(
        remove_row_label(ko, PairKind::Header, "Accept", 1),
        "Accept 헤더 삭제"
    );
    assert_eq!(
        remove_row_label(ko, PairKind::Query, "page", 1),
        "page 쿼리 매개변수 삭제"
    );
    assert_eq!(
        remove_row_label(ko, PairKind::Cookie, "sid", 1),
        "sid 쿠키 삭제"
    );
    assert_eq!(
        remove_row_label(ko, PairKind::Form, "name", 1),
        "name 폼 필드 삭제"
    );
    assert_eq!(
        send_row_label(ko, PairKind::Header, "Accept", 1),
        "Accept 헤더 전송"
    );
    assert_eq!(remove_row_label(ko, PairKind::Query, "", 3), "빈 행 3 삭제");
}

#[test]
fn replay_send_tooltips_explain_exclusion_without_deletion() {
    assert_eq!(
        Language::English.replay().tooltips.send_toggle_hint,
        "Turn off to leave it out without deleting"
    );
    assert_eq!(
        Language::Korean.replay().tooltips.send_toggle_hint,
        "끄면 삭제하지 않고 전송에서 제외"
    );
}

#[test]
fn deep_body_search_copy_is_localized_and_single_sentence() {
    let en = Language::English;
    let ko = Language::Korean;

    assert_eq!(en.requests().search_full_bodies, "Search full bodies");
    assert_eq!(ko.requests().search_full_bodies, "전체 본문 검색");

    for lang in LANGUAGES {
        assert!(is_single_sentence(
            lang.requests().tooltips.search_full_bodies
        ));
        assert!(is_single_sentence(
            lang.requests()
                .tooltips
                .search_full_bodies_storage_unavailable
        ));
    }
    for lang in LANGUAGES {
        assert!(is_single_sentence(
            lang.requests()
                .tooltips
                .search_full_bodies_worker_unavailable
        ));
    }
    assert!(en.requests().tooltips.search_full_bodies.contains("-token"));
    assert!(ko.requests().tooltips.search_full_bodies.contains("-token"));

    assert_eq!(
        toolbar::deep_search_progress(en, 12, 40),
        "Searching full bodies… 12/40"
    );
    assert_eq!(
        toolbar::deep_search_progress(ko, 12, 40),
        "전체 본문 검색 중… 12/40"
    );

    assert_eq!(
        toolbar::deep_search_summary(en, 0, 0),
        "Searched full bodies: 0 more matches"
    );
    assert_eq!(
        toolbar::deep_search_summary(en, 1, 1),
        "Searched full bodies: 1 more match; 1 body was only partly stored"
    );
    assert_eq!(
        toolbar::deep_search_summary(en, 3, 2),
        "Searched full bodies: 3 more matches; 2 bodies were only partly stored"
    );
    assert_eq!(
        toolbar::deep_search_summary(ko, 0, 0),
        "전체 본문 검색 완료: 추가 일치 0건"
    );
    assert_eq!(
        toolbar::deep_search_summary(ko, 3, 2),
        "전체 본문 검색 완료: 추가 일치 3건, 일부만 보관된 본문 2건"
    );
}

#[test]
fn search_coverage_notice_formats_every_non_empty_combination() {
    for lang in LANGUAGES {
        assert_eq!(detail::search_coverage_notice(lang, 0, 0, 0, 8), None);
    }

    let korean_cases = [
        ((5, 0, 0), "본문 5건은 앞 8 KiB만 검색했습니다."),
        ((0, 2, 0), "바이너리 2건은 건너뛰고 검색했습니다."),
        (
            (0, 0, 1),
            "디코딩할 수 없는 본문 1건은 건너뛰고 검색했습니다.",
        ),
        (
            (5, 2, 0),
            "본문 5건은 앞 8 KiB만, 바이너리 2건은 건너뛰고 검색했습니다.",
        ),
        (
            (5, 0, 1),
            "본문 5건은 앞 8 KiB만, 디코딩할 수 없는 본문 1건은 건너뛰고 검색했습니다.",
        ),
        (
            (0, 2, 1),
            "바이너리 2건과 디코딩할 수 없는 본문 1건은 건너뛰고 검색했습니다.",
        ),
        (
            (5, 2, 1),
            "본문 5건은 앞 8 KiB만, 바이너리 2건과 디코딩할 수 없는 본문 1건은 건너뛰고 검색했습니다.",
        ),
    ];
    for ((partial, binary, undecodable), expected) in korean_cases {
        let actual =
            detail::search_coverage_notice(Language::Korean, partial, binary, undecodable, 8);
        assert_eq!(actual.as_deref(), Some(expected));
        assert!(is_single_sentence(expected));
    }

    let english_cases = [
        ((1, 0, 0), "1 body was searched only in its first 8 KiB."),
        (
            (5, 2, 0),
            "5 bodies were searched only in their first 8 KiB, 2 binary bodies were skipped.",
        ),
        ((0, 1, 0), "1 binary body was skipped."),
        ((0, 0, 1), "1 body could not be decoded."),
        (
            (2, 1, 3),
            "2 bodies were searched only in their first 8 KiB, 1 binary body was skipped, 3 bodies could not be decoded.",
        ),
    ];
    for ((partial, binary, undecodable), expected) in english_cases {
        let actual =
            detail::search_coverage_notice(Language::English, partial, binary, undecodable, 8);
        assert_eq!(actual.as_deref(), Some(expected));
        assert!(is_single_sentence(expected));
    }
}

#[test]
fn timeline_copy_is_localized_and_single_sentence() {
    let en = Language::English.requests();
    let ko = Language::Korean.requests();

    assert_eq!(en.timeline_overview, "Timeline");
    assert_eq!(ko.timeline_overview, "타임라인");
    assert_eq!(en.timeline_reset_range, "Reset range");
    assert_eq!(ko.timeline_reset_range, "구간 해제");

    for lang in LANGUAGES {
        let tooltips = &lang.requests().tooltips;
        assert!(is_single_sentence(tooltips.timeline_overview));
        assert!(is_single_sentence(tooltips.timeline_reset_range));
    }
}

#[test]
fn delete_domains_copy_is_localized_and_single_sentence() {
    use super::map::{GraphMenuItem, delete_domains_list, delete_domains_prompt, graph_menu_label};

    assert_eq!(
        graph_menu_label(Language::English, GraphMenuItem::DeleteFromSession, 1),
        "Delete from session…"
    );
    assert_eq!(
        graph_menu_label(Language::English, GraphMenuItem::DeleteFromSession, 2),
        "Delete 2 from session…"
    );
    assert_eq!(
        graph_menu_label(Language::Korean, GraphMenuItem::DeleteFromSession, 1),
        "세션에서 삭제…"
    );
    assert_eq!(
        graph_menu_label(Language::Korean, GraphMenuItem::DeleteFromSession, 2),
        "세션에서 2개 삭제…"
    );

    let many = ["a.test", "b.test", "c.test", "d.test", "e.test", "f.test"];
    assert_eq!(
        delete_domains_list(Language::English, &["a.test", "b.test"]),
        "a.test, b.test"
    );
    assert_eq!(
        delete_domains_list(Language::English, &many),
        "a.test, b.test, c.test, d.test, e.test (+1 more)"
    );
    assert_eq!(
        delete_domains_list(Language::Korean, &many),
        "a.test, b.test, c.test, d.test, e.test 외 1개"
    );

    for lang in LANGUAGES {
        for (domains, eligible, live) in [(1, 0, 0), (1, 0, 2), (1, 1, 0), (2, 5, 0), (2, 5, 1)] {
            let prompt = delete_domains_prompt(lang, domains, eligible, live);
            assert!(is_single_sentence(&prompt), "{lang:?}: {prompt}");
            assert!(prompt.contains(&domains.to_string()), "{lang:?}: {prompt}");
            assert!(prompt.contains(&eligible.to_string()), "{lang:?}: {prompt}");
            if live > 0 {
                assert!(prompt.contains(&live.to_string()), "{lang:?}: {prompt}");
            }
        }
    }
}

#[test]
fn dash_download_errors_never_echo_error_details() {
    use http_inspector_app::dash::{
        DashDownloadError, DashResource, DashSegmentRole, DashTrackKind,
    };

    assert_eq!(dialogs::dash::duration_label(3_000), "0:03");
    assert_eq!(dialogs::dash::duration_label(65_001), "1:06");
    assert_eq!(dialogs::dash::duration_label(3_661_000), "1:01:01");

    let secret = "https://cdn.test/seg.m4s?sig=synthetic-secret-token";
    let video_init = DashResource {
        track: DashTrackKind::Video,
        role: DashSegmentRole::Init,
    };
    let audio_seg = DashResource {
        track: DashTrackKind::Audio,
        role: DashSegmentRole::Media(2),
    };
    let errors = [
        DashDownloadError::EmptyTrack(DashTrackKind::Video),
        DashDownloadError::MissingInit(DashTrackKind::Audio),
        DashDownloadError::HttpStatus {
            resource: video_init,
            status: 403,
        },
        DashDownloadError::Transfer {
            resource: audio_seg,
            detail: secret.to_owned(),
        },
        DashDownloadError::CacheRead {
            resource: audio_seg,
            detail: secret.to_owned(),
        },
        DashDownloadError::InvalidMedia {
            resource: video_init,
        },
        DashDownloadError::TooLarge,
        DashDownloadError::FfmpegMissing,
        DashDownloadError::Conversion(secret.to_owned()),
        DashDownloadError::TlsSetup(secret.to_owned()),
        DashDownloadError::Io(secret.to_owned()),
    ];

    for lang in LANGUAGES {
        for err in &errors {
            let text = domain::dash_download_error(lang, err);
            assert!(!text.trim().is_empty(), "{lang:?}: {err:?}");
            assert!(
                !text.contains("synthetic-secret-token"),
                "{lang:?}: leaked detail in {text:?}"
            );
            assert!(is_single_sentence(&text), "{lang:?}: {text:?}");
        }
    }
}

#[test]
fn dash_inspect_and_segment_copy_is_localized_and_single_sentence() {
    use http_inspector_app::dash::{
        DashInspectError, DashParseError, DashSegmentRole, DashTrackKind, DashUnsupported,
    };

    for lang in LANGUAGES {
        for reason in [
            DashUnsupported::Dynamic,
            DashUnsupported::MultiplePeriods,
            DashUnsupported::Protected,
            DashUnsupported::Xlink,
            DashUnsupported::ByteRange,
            DashUnsupported::WebM,
            DashUnsupported::UnknownContainer,
            DashUnsupported::NoVideo,
            DashUnsupported::UnsupportedTemplate,
            DashUnsupported::MissingAddressing,
            DashUnsupported::EssentialProperty,
        ] {
            let text = domain::dash_unsupported(lang, &reason);
            assert!(is_single_sentence(text), "{lang:?}: {text:?}");
        }
        for inspect_err in [
            DashInspectError::InvalidUrl,
            DashInspectError::IncompleteManifest,
            DashInspectError::ManifestTooLarge,
            DashInspectError::DecodeFailed,
            DashInspectError::Parse(DashParseError::TooLarge),
            DashInspectError::Parse(DashParseError::NotXml),
            DashInspectError::Parse(DashParseError::Malformed("bandwidth")),
            DashInspectError::Parse(DashParseError::Url),
        ] {
            let text = domain::dash_inspect_error(lang, &inspect_err);
            assert!(is_single_sentence(text), "{lang:?}: {text:?}");
        }
        for role in [
            DashSegmentRole::Init,
            DashSegmentRole::Media(0),
            DashSegmentRole::Whole,
        ] {
            for status in [Some(403), None] {
                let tip = domain::dash_segment_failure(lang, DashTrackKind::Video, role, status);
                assert!(is_single_sentence(&tip), "{lang:?}: {tip:?}");
            }
        }
    }
}
