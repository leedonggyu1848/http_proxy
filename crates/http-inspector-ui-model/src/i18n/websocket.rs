//! WebSocket frame inspector tab UI text catalog.

use super::Language;

define_catalog! {
    pub struct WebSocketText {
        websocket,
        frame_time,
        frame_direction,
        frame_type,
        frame_size,
        frame_data,
        sent,
        received,
        compressed,
        binary_summary,
        no_frames,
    }
    en = {
        websocket: "WebSocket",
        frame_time: "Time",
        frame_direction: "Direction",
        frame_type: "Type",
        frame_size: "Size",
        frame_data: "Data",
        sent: "Sent",
        received: "Received",
        compressed: "Compressed",
        binary_summary: "Binary",
        no_frames: "No frames yet",
    }
    ko = {
        websocket: "WebSocket",
        frame_time: "시간",
        frame_direction: "방향",
        frame_type: "종류",
        frame_size: "크기",
        frame_data: "데이터",
        sent: "보냄",
        received: "받음",
        compressed: "압축됨",
        binary_summary: "Binary",
        no_frames: "아직 프레임 없음",
    }
}

/// Notice shown when frames beyond the per-connection limit were omitted.
#[must_use]
pub fn frames_omitted(lang: Language, count: u64) -> String {
    match lang {
        Language::English if count == 1 => "1 later frame not recorded".to_owned(),
        Language::English => format!("{count} later frames not recorded"),
        Language::Korean => format!("이후 프레임 {count}개는 기록되지 않음"),
    }
}

/// Notice shown when frame parsing stopped while the relay continued.
#[must_use]
pub fn frames_parse_error(lang: Language, message: &str) -> String {
    match lang {
        Language::English => format!("Frame parsing stopped: {message}"),
        Language::Korean => format!("프레임 해석 중단: {message}"),
    }
}
