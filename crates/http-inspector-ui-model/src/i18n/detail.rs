//! Request detail panel, headers, body preview, image viewer, audio player, tree view, and search UI text catalog.

use http_inspector_app::content::audio::{
    AUDIO_PLAYBACK_BYTES, AudioError, AudioInfo, AudioUnavailable,
};
use http_inspector_app::content::format::{BodyFormat, FormatError, Notice};
use http_inspector_app::content::image_file;
use http_inspector_app::content::view;
use http_inspector_app::exchange::capture::{IMAGE_PREVIEW_BUDGET_BYTES, IMAGE_PREVIEW_BYTES};
use http_inspector_app::exchange::{BodyLifecycle, BodySnapshot, ImageFormat};

use super::{Language, domain};

define_catalog! {
    pub struct DetailText {
        request_details,
        copy_url,
        headers,
        body,
        timing,
        no_request_selected,
        hls_media,
        hls_media_compact,
        dash_media,
        dash_media_compact,
        query,
        headers_omitted,
        tunnel_state,
        tunnel_sent,
        tunnel_received,
        duration,
        request_body,
        response_body,
        updating,
        preview_omitted,
        binary,
        receiving_no_bytes,
        ended_no_bytes,
        previous,
        next,
        no_matches,
        filter_keys,
        filter_regex,
        filter_requests,
        invalid_filter,
        invalid_condition,
        exclude,
        phrase,
        image,
        source,
        show_svg_source,
        show_bytes_as_hex,
        audio,
        play,
        pause,
        audio_position,
        audio_loading,
        audio_no_device,
        body_loading,
        hex_as_received,
        search_matches_in_text_views,
        notice_first_8kib_retained,
        notice_first_8kib_decoded,
        notice_incomplete_decoded,
        notice_complete_decoded,
        notice_store_partial,
        notice_css_incomplete,
        svg_text_note,
        svg_external_note,
    }
    tooltips: pub struct DetailTooltips {
        preview_omitted_hint,
        tree_unavailable,
        clear_filter,
        filter_syntax,
        use_regex,
        match_case,
        search_scope,
    }
    en = {
        request_details: "Request details",
        copy_url: "Copy URL",
        headers: "Headers",
        body: "Body",
        timing: "Timing",
        no_request_selected: "No request selected",
        hls_media: "HLS media",
        hls_media_compact: "HLS",
        dash_media: "DASH media",
        dash_media_compact: "DASH",
        query: "Query",
        headers_omitted: "More headers omitted",
        tunnel_state: "State",
        tunnel_sent: "Sent",
        tunnel_received: "Received",
        duration: "Duration",
        request_body: "Request body",
        response_body: "Response body",
        updating: "Updating…",
        preview_omitted: "Preview omitted",
        binary: "Binary",
        receiving_no_bytes: "Receiving; no bytes yet",
        ended_no_bytes: "Ended before any bytes arrived",
        previous: "Previous",
        next: "Next",
        no_matches: "No matches",
        filter_keys: "Find in tree",
        filter_regex: "Filter with regex",
        filter_requests: "Filter requests",
        invalid_filter: "Invalid pattern",
        invalid_condition: "Invalid condition",
        exclude: "Exclude",
        phrase: "Phrase",
        image: "Image",
        source: "Source",
        show_svg_source: "Show SVG source",
        show_bytes_as_hex: "Show bytes as hex",
        audio: "Audio",
        play: "Play",
        pause: "Pause",
        audio_position: "Position",
        audio_loading: "Loading audio…",
        audio_no_device: "No audio output device is available.",
        body_loading: "Loading full body…",
        hex_as_received: "As received (Content-Encoding not removed)",
        search_matches_in_text_views: "Search matches are marked in Pretty and Raw.",
        notice_first_8kib_retained: "first 8 KiB of retained bytes",
        notice_first_8kib_decoded: "first 8 KiB of decoded bytes",
        notice_incomplete_decoded: "decoded prefix; compressed capture is incomplete",
        notice_complete_decoded: "complete decoded preview",
        notice_store_partial: "Showing only what the body store kept",
        notice_css_incomplete: "Incomplete or invalid CSS; showing the available prefix. CSS property values are not validated.",
        svg_text_note: "text is not drawn; use Source to read it",
        svg_external_note: "embedded images and foreign content are not loaded",
    }
    en_tooltips = {
        preview_omitted_hint: "The body was forwarded without keeping a preview, so forwarding never waited.",
        tree_unavailable: "Needs a JSON or XML body",
        clear_filter: "Clear filter",
        filter_syntax: "Filter syntax",
        use_regex: "Use a regular expression",
        match_case: "Match free-text case",
        search_scope: "Search scope for free text",
    }
    ko = {
        request_details: "요청 상세",
        copy_url: "URL 복사",
        headers: "헤더",
        body: "본문",
        timing: "타이밍",
        no_request_selected: "선택된 요청 없음",
        hls_media: "HLS 미디어",
        hls_media_compact: "HLS",
        dash_media: "DASH 미디어",
        dash_media_compact: "DASH",
        query: "쿼리",
        headers_omitted: "추가 헤더 생략됨",
        tunnel_state: "상태",
        tunnel_sent: "보냄",
        tunnel_received: "받음",
        duration: "소요 시간",
        request_body: "요청 본문",
        response_body: "응답 본문",
        updating: "업데이트 중…",
        preview_omitted: "미리보기 생략됨",
        binary: "바이너리",
        receiving_no_bytes: "수신 중, 아직 받은 바이트 없음",
        ended_no_bytes: "바이트를 받기 전에 종료됨",
        previous: "이전",
        next: "다음",
        no_matches: "일치 없음",
        filter_keys: "트리 검색",
        filter_regex: "정규식으로 필터링",
        filter_requests: "요청 필터",
        invalid_filter: "잘못된 패턴",
        invalid_condition: "잘못된 조건",
        exclude: "제외",
        phrase: "구문",
        image: "이미지",
        source: "소스",
        show_svg_source: "SVG 소스 보기",
        show_bytes_as_hex: "바이트를 Hex로 보기",
        audio: "오디오",
        play: "재생",
        pause: "일시정지",
        audio_position: "재생 위치",
        audio_loading: "오디오 불러오는 중…",
        audio_no_device: "사용할 수 있는 오디오 출력 장치가 없습니다.",
        body_loading: "전체 본문 읽는 중…",
        hex_as_received: "수신 원본 그대로 (Content-Encoding 제거 전)",
        search_matches_in_text_views: "검색 일치 항목은 서식 및 원문 보기에서 표시됩니다.",
        notice_first_8kib_retained: "보관된 바이트의 처음 8 KiB",
        notice_first_8kib_decoded: "디코딩된 바이트의 처음 8 KiB",
        notice_incomplete_decoded: "앞부분만 디코딩됨 (압축 캡처 불완전)",
        notice_complete_decoded: "전체 디코딩 미리보기",
        notice_store_partial: "본문 저장소에 보관된 부분만 표시",
        notice_css_incomplete: "불완전하거나 잘못된 CSS입니다. 해석 가능한 앞부분만 표시하며 속성값은 검증하지 않습니다.",
        svg_text_note: "텍스트는 그려지지 않습니다. 소스 보기에서 확인하세요",
        svg_external_note: "외부 이미지와 외부 콘텐츠는 불러오지 않습니다",
    }
    ko_tooltips = {
        preview_omitted_hint: "전달이 지연되지 않도록 미리보기를 보관하지 않고 본문을 전달했습니다.",
        tree_unavailable: "JSON 또는 XML 본문이 필요합니다",
        clear_filter: "필터 비우기",
        filter_syntax: "필터 문법",
        use_regex: "정규식 사용",
        match_case: "자유 텍스트 대소문자 구분",
        search_scope: "자유 텍스트 검색 범위",
    }
}

/// Link from a resent request to the one it was sent from.
#[must_use]
pub fn replay_of(lang: Language, original: u64) -> String {
    match lang {
        Language::English => format!("Replay of #{original} — show original"),
        Language::Korean => format!("#{original}의 재전송 — 원본 보기"),
    }
}

/// Tooltip of the request filter: its keyboard shortcut.
#[must_use]
pub fn focus_filter(lang: Language, shortcut: &str) -> String {
    match lang {
        Language::English => format!("Focus filter ({shortcut})"),
        Language::Korean => format!("필터에 포커스 ({shortcut})"),
    }
}

/// Status bar tooltip when background search falls back to the UI thread.
#[must_use]
pub fn background_search_unavailable(lang: Language, reason: &str) -> String {
    match lang {
        Language::English => {
            format!("Background search is unavailable ({reason}); searching on the UI thread.")
        }
        Language::Korean => {
            format!("백그라운드 검색을 사용할 수 없어({reason}) UI 스레드에서 검색합니다.")
        }
    }
}

/// Notice shown when a stored body fails to decompress for full-body display.
#[must_use]
pub fn body_decode_failed(lang: Language, encodings: &[String]) -> String {
    if encodings.is_empty() {
        return lang
            .pick(
                "Could not decompress the body.",
                "본문 압축을 해제하지 못했습니다.",
            )
            .to_owned();
    }
    let names = encodings.join(", ");
    match lang {
        Language::English => format!("Could not decompress the body ({names})."),
        Language::Korean => format!("본문 압축({names})을 해제하지 못했습니다."),
    }
}

/// Notice shown when Pretty or Tree view is skipped for a large body and Raw is shown instead.
#[must_use]
pub fn raw_fallback_too_large(lang: Language, limit_bytes: usize) -> String {
    let kib = limit_bytes / 1024;
    match lang {
        Language::English => format!("Showing raw text: body is larger than {kib} KiB."),
        Language::Korean => format!("원문으로 표시: 본문이 {kib} KiB보다 큽니다."),
    }
}

/// Warning notice when Tree view falls back to Pretty because parsing failed.
#[must_use]
pub fn tree_fallback_error(lang: Language, format: BodyFormat, reason: &FormatError) -> Notice {
    match lang {
        Language::English => view::tree_fallback_notice(format, Some(reason)),
        Language::Korean => {
            let detail = domain::format_error(lang, reason);
            Notice::warning(format!(
                "서식 보기로 표시: 트리를 읽을 수 없습니다({detail})."
            ))
        }
    }
}

/// Warning notice when Tree view is unavailable for `format`.
#[must_use]
pub fn tree_fallback_unsupported(lang: Language, format: BodyFormat) -> Notice {
    match lang {
        Language::English => view::tree_fallback_notice(format, None),
        Language::Korean => {
            let format_name = domain::body_format(lang, format);
            Notice::warning(format!(
                "{format_name} 형식에는 트리 보기를 사용할 수 없어 서식 보기로 표시합니다."
            ))
        }
    }
}

/// Context-menu copy label for a tree node path or value.
#[must_use]
pub fn tree_copy_label(lang: Language, raw: &'static str) -> &'static str {
    match lang {
        Language::English => raw,
        Language::Korean => match raw {
            "Copy JSONPath" => "JSONPath 복사",
            "Copy XPath" => "XPath 복사",
            "Copy path" => "경로 복사",
            "Copy value" => "값 복사",
            other => other,
        },
    }
}

/// Error when an image exceeds the display's maximum GPU texture dimension.
#[must_use]
pub fn image_texture_too_large(lang: Language, width: u32, height: u32, max_side: usize) -> String {
    match lang {
        Language::English => format!(
            "The image is {width}×{height} px, larger than this display's {max_side} px texture limit."
        ),
        Language::Korean => format!(
            "이미지 크기가 {width}×{height} px로 이 디스플레이의 최대 텍스처 한도({max_side} px)를 초과합니다."
        ),
    }
}

/// Notice when the declared image `Content-Type` disagrees with the decoded header.
#[must_use]
pub fn image_mismatch(
    lang: Language,
    declared: ImageFormat,
    format: ImageFormat,
) -> Option<String> {
    match lang {
        Language::English => image_file::mismatch_text(declared, format),
        Language::Korean => (declared != format).then(|| {
            format!(
                "Content-Type은 {}(으)로 선언되었지만 본문 시작은 {} 형식이어서 {}(으)로 표시합니다.",
                declared.name(),
                format.name(),
                format.name(),
            )
        }),
    }
}

/// Header summary for the SVG text source tab.
#[must_use]
pub fn svg_source_summary(lang: Language, file_bytes: usize, source_limit_bytes: usize) -> String {
    if file_bytes > source_limit_bytes {
        match lang {
            Language::English => format!(
                "First {} KiB of {file_bytes} bytes of SVG source, shown as text and never run.",
                source_limit_bytes / 1024,
            ),
            Language::Korean => format!(
                "SVG 소스 {file_bytes}바이트 중 처음 {} KiB를 텍스트로 표시합니다(실행하지 않음).",
                source_limit_bytes / 1024,
            ),
        }
    } else {
        match lang {
            Language::English => {
                format!("{file_bytes} bytes of SVG source, shown as text and never run.")
            }
            Language::Korean => {
                format!("SVG 소스 {file_bytes}바이트를 텍스트로 표시합니다(실행하지 않음).")
            }
        }
    }
}

/// Image format, pixel dimensions, and byte size summary line.
#[must_use]
pub fn image_meta_summary(
    lang: Language,
    format_name: &str,
    width: u32,
    height: u32,
    file_bytes: usize,
) -> String {
    match lang {
        Language::English => format!("{format_name} · {width}×{height} px · {file_bytes} bytes"),
        Language::Korean => format!("{format_name} · {width}×{height} px · {file_bytes}바이트"),
    }
}

/// Additional compressed wire-size note when `received_bytes` differs from decoded `file_bytes`.
#[must_use]
pub fn image_received_text(lang: Language, file_bytes: usize, received_bytes: u64) -> String {
    match lang {
        Language::English => image_file::received_text(file_bytes, received_bytes),
        Language::Korean => {
            if u64::try_from(file_bytes).unwrap_or(u64::MAX) == received_bytes {
                String::new()
            } else {
                format!(" · Content-Encoding 적용 수신 크기 {received_bytes}바이트")
            }
        }
    }
}

/// Explains why an image body cannot be drawn yet, or `None` when it can be decoded.
#[must_use]
pub fn image_unavailable_reason(lang: Language, snapshot: &BodySnapshot) -> Option<String> {
    match lang {
        Language::English => image_file::unavailable_reason(snapshot),
        Language::Korean => {
            if snapshot.lifecycle() == BodyLifecycle::Streaming {
                return Some(format!(
                    "본문 수신이 끝나면 이미지를 표시합니다(현재 {}바이트 수신됨).",
                    snapshot.observed_bytes()
                ));
            }
            if matches!(
                snapshot.lifecycle(),
                BodyLifecycle::Interrupted | BodyLifecycle::Cancelled
            ) {
                return Some(
                    "이미지 본문이 중간에 종료되었습니다. 보관된 바이트를 보려면 Hex를 사용하세요."
                        .to_owned(),
                );
            }
            (!snapshot.is_complete()).then(|| {
                format!(
                    "{}바이트 중 {}바이트만 보관되어 이미지를 표시할 수 없습니다. 이미지 미리보기는 응답당 최대 {} MiB, 전체 응답 합계 최대 {} MiB까지 보관합니다. 보관된 바이트는 Hex에서 확인하세요.",
                    snapshot.observed_bytes(),
                    snapshot.bytes().len(),
                    IMAGE_PREVIEW_BYTES / (1024 * 1024),
                    IMAGE_PREVIEW_BUDGET_BYTES / (1024 * 1024),
                )
            })
        }
    }
}

/// Why an audio body is not played, as one line.
#[must_use]
pub fn audio_unavailable(lang: Language, reason: AudioUnavailable) -> String {
    let limit_mib = AUDIO_PLAYBACK_BYTES / (1024 * 1024);
    match (lang, reason) {
        (Language::English, AudioUnavailable::Receiving { observed_bytes }) => {
            format!("Playable when the body finishes ({observed_bytes} bytes so far).")
        }
        (Language::Korean, AudioUnavailable::Receiving { observed_bytes }) => {
            format!("본문 수신이 끝나면 재생할 수 있습니다(현재 {observed_bytes}바이트 수신됨).")
        }
        (Language::English, AudioUnavailable::EndedEarly) => {
            "The audio body ended early, so it is not a complete file.".to_owned()
        }
        (Language::Korean, AudioUnavailable::EndedEarly) => {
            "오디오 본문이 중간에 끊겨 완전한 파일이 아닙니다.".to_owned()
        }
        (Language::English, AudioUnavailable::PartlyStored) => {
            "Only part of the audio body was kept, so it cannot be played.".to_owned()
        }
        (Language::Korean, AudioUnavailable::PartlyStored) => {
            "오디오 본문의 일부만 보관되어 재생할 수 없습니다.".to_owned()
        }
        (Language::English, AudioUnavailable::TooLarge) => {
            format!("Audio larger than {limit_mib} MiB is not played here.")
        }
        (Language::Korean, AudioUnavailable::TooLarge) => {
            format!("{limit_mib} MiB보다 큰 오디오는 여기서 재생하지 않습니다.")
        }
        (Language::English, AudioUnavailable::Encoding) => {
            "The Content-Encoding could not be removed, so the audio cannot be played.".to_owned()
        }
        (Language::Korean, AudioUnavailable::Encoding) => {
            "Content-Encoding을 제거할 수 없어 오디오를 재생할 수 없습니다.".to_owned()
        }
        (Language::English, AudioUnavailable::Unreadable) => {
            "The kept audio body could not be read.".to_owned()
        }
        (Language::Korean, AudioUnavailable::Unreadable) => {
            "보관된 오디오 본문을 읽을 수 없습니다.".to_owned()
        }
        (Language::English, AudioUnavailable::Audio(AudioError::Unsupported)) => {
            "This audio format cannot be played; only MP3 and WAV can.".to_owned()
        }
        (Language::Korean, AudioUnavailable::Audio(AudioError::Unsupported)) => {
            "MP3와 WAV가 아닌 오디오 형식은 재생할 수 없습니다.".to_owned()
        }
        (Language::English, AudioUnavailable::Audio(AudioError::Damaged(format))) => {
            format!(
                "The {} data is damaged and cannot be played.",
                format.name()
            )
        }
        (Language::Korean, AudioUnavailable::Audio(AudioError::Damaged(format))) => {
            format!("{} 데이터가 손상되어 재생할 수 없습니다.", format.name())
        }
    }
}

/// Format, sample rate, and channel count of a playable audio file.
#[must_use]
pub fn audio_meta(lang: Language, info: &AudioInfo) -> String {
    let format = info.format.name();
    let rate = info.sample_rate;
    let channels = info.channels;
    match lang {
        Language::English => format!("{format} · {rate} Hz · {channels} ch"),
        Language::Korean => format!("{format} · {rate} Hz · {channels}채널"),
    }
}

/// Tooltip detailing bodies that could not be fully searched, or `None` if all were covered.
#[must_use]
pub fn search_coverage_detail(
    lang: Language,
    partial: usize,
    binary: usize,
    undecodable: usize,
    preview_kib: usize,
) -> Option<String> {
    let mut parts = Vec::new();
    if partial > 0 {
        parts.push(match lang {
            Language::English => format!("{partial} only in their first {preview_kib} KiB"),
            Language::Korean => format!("{partial}건은 처음 {preview_kib} KiB만 검색"),
        });
    }
    if binary > 0 {
        parts.push(match lang {
            Language::English => format!("{binary} binary, skipped"),
            Language::Korean => format!("{binary}건은 바이너리여서 건너뜀"),
        });
    }
    if undecodable > 0 {
        parts.push(match lang {
            Language::English => format!("{undecodable} could not be decoded"),
            Language::Korean => format!("{undecodable}건은 디코딩할 수 없음"),
        });
    }
    (!parts.is_empty()).then(|| {
        let joined = parts.join(", ");
        match lang {
            Language::English => format!(
                "Captured previews were searched after decompression ({joined}); the full-session log keeps the rest."
            ),
            Language::Korean => format!(
                "압축 해제 후 캡처된 미리보기에서 검색했으며({joined}), 나머지는 전체 세션 로그에 보관됩니다."
            ),
        }
    })
}

/// Notice under the empty request list explaining bodies not fully searched,
/// or `None` when every body was searched in full.
#[must_use]
pub fn search_coverage_notice(
    lang: Language,
    partial: usize,
    binary: usize,
    undecodable: usize,
    preview_kib: usize,
) -> Option<String> {
    if partial == 0 && binary == 0 && undecodable == 0 {
        return None;
    }
    Some(match lang {
        Language::English => {
            let mut parts = Vec::new();
            if partial > 0 {
                parts.push(if partial == 1 {
                    format!("1 body was searched only in its first {preview_kib} KiB")
                } else {
                    format!("{partial} bodies were searched only in their first {preview_kib} KiB")
                });
            }
            if binary > 0 {
                parts.push(if binary == 1 {
                    "1 binary body was skipped".to_owned()
                } else {
                    format!("{binary} binary bodies were skipped")
                });
            }
            if undecodable > 0 {
                parts.push(if undecodable == 1 {
                    "1 body could not be decoded".to_owned()
                } else {
                    format!("{undecodable} bodies could not be decoded")
                });
            }
            format!("{}.", parts.join(", "))
        }
        Language::Korean => match (partial, binary, undecodable) {
            (p, 0, 0) => format!("본문 {p}건은 앞 {preview_kib} KiB만 검색했습니다."),
            (0, b, 0) => format!("바이너리 {b}건은 건너뛰고 검색했습니다."),
            (0, 0, u) => format!("디코딩할 수 없는 본문 {u}건은 건너뛰고 검색했습니다."),
            (p, b, 0) => {
                format!(
                    "본문 {p}건은 앞 {preview_kib} KiB만, 바이너리 {b}건은 건너뛰고 검색했습니다."
                )
            }
            (p, 0, u) => format!(
                "본문 {p}건은 앞 {preview_kib} KiB만, 디코딩할 수 없는 본문 {u}건은 건너뛰고 검색했습니다."
            ),
            (0, b, u) => {
                format!("바이너리 {b}건과 디코딩할 수 없는 본문 {u}건은 건너뛰고 검색했습니다.")
            }
            (p, b, u) => format!(
                "본문 {p}건은 앞 {preview_kib} KiB만, 바이너리 {b}건과 디코딩할 수 없는 본문 {u}건은 건너뛰고 검색했습니다."
            ),
        },
    })
}
