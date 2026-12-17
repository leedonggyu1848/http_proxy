//! DASH media dialog UI text catalog.

use crate::i18n::Language;

define_catalog! {
    pub struct DashText {
        worker_disconnected,
        heading,
        inspecting_manifest,
        download_mp4,
        refresh,
        close,
        video,
        audio,
        no_audio,
        unsupported,
        col_resolution,
        col_bitrate,
        col_codec,
        col_id,
        col_language,
        col_segment,
        col_duration,
        init_segment,
        segments,
        phase_downloading,
        phase_assembling,
        phase_muxing,
        phase_finishing,
        download_cancelled,
        manual_invalid,
        manual_unavailable,
        manual_https_only,
    }
    en = {
        worker_disconnected: "DASH inspection worker stopped unexpectedly",
        heading: "DASH media",
        inspecting_manifest: "Inspecting manifest…",
        download_mp4: "Download MP4",
        refresh: "Refresh",
        close: "Close",
        video: "Video",
        audio: "Audio",
        no_audio: "None",
        unsupported: "Unsupported",
        col_resolution: "Resolution",
        col_bitrate: "Bitrate",
        col_codec: "Codec",
        col_id: "ID",
        col_language: "Language",
        col_segment: "Segment",
        col_duration: "Duration",
        init_segment: "Init",
        segments: "Segments",
        phase_downloading: "Downloading",
        phase_assembling: "Assembling",
        phase_muxing: "Converting to MP4",
        phase_finishing: "Finishing",
        download_cancelled: "Download cancelled. No file was saved.",
        manual_invalid: "Invalid value",
        manual_unavailable: "Not available for this manifest",
        manual_https_only: "Cookie and Authorization need an HTTPS manifest",
    }
    ko = {
        worker_disconnected: "DASH 검사 작업자가 예기치 않게 중지되었습니다",
        heading: "DASH 미디어",
        inspecting_manifest: "매니페스트 검사 중…",
        download_mp4: "MP4 다운로드",
        refresh: "새로고침",
        close: "닫기",
        video: "비디오",
        audio: "오디오",
        no_audio: "없음",
        unsupported: "미지원",
        col_resolution: "해상도",
        col_bitrate: "비트레이트",
        col_codec: "코덱",
        col_id: "ID",
        col_language: "언어",
        col_segment: "세그먼트",
        col_duration: "길이",
        init_segment: "초기화",
        segments: "세그먼트",
        phase_downloading: "다운로드 중",
        phase_assembling: "조립 중",
        phase_muxing: "MP4 변환 중",
        phase_finishing: "마무리 중",
        download_cancelled: "다운로드가 취소되어 파일이 저장되지 않았습니다.",
        manual_invalid: "올바르지 않은 값",
        manual_unavailable: "이 매니페스트에는 쓸 수 없음",
        manual_https_only: "Cookie와 Authorization은 HTTPS 매니페스트에서만 입력할 수 있습니다",
    }
}

/// Clock-style length: `m:ss`, or `h:mm:ss` from one hour.
#[must_use]
pub fn duration_label(duration_ms: u64) -> String {
    let seconds = duration_ms.div_ceil(1000);
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Pre-download summary of segment counts and the total length when known.
#[must_use]
pub fn planned_segments_summary(
    lang: Language,
    total: usize,
    cached: usize,
    missing: usize,
    duration_ms: Option<u64>,
) -> String {
    let counts = match lang {
        Language::English => format!("{total} total · {cached} cached · {missing} missing"),
        Language::Korean => format!("전체 {total} · 캐시 {cached} · 누락 {missing}"),
    };
    match duration_ms {
        Some(ms) => format!("{} · {counts}", duration_label(ms)),
        None => counts,
    }
}
