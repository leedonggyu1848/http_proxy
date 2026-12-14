//! Save menu and export status UI text catalog.

use std::path::Path;

use crate::i18n::Language;

define_catalog! {
    pub struct SaveText {
        missing_directory,
        worker_stopped,
        save_directory,
        current_directory,
        existing_directory_hint,
        browse,
        change_folder,
        directory_invalid_short,
        picker_stopped,
        save_window_png,
        save_all_logs,
        export_har,
        save_bodies,
    }
    tooltips: pub struct SaveTooltips {
        browse,
        browse_unavailable,
        save_window_png,
        save_all_logs,
        export_har,
        save_bodies,
    }
    en = {
        missing_directory: "Choose an existing save directory in the Save menu",
        worker_stopped: "The save worker stopped unexpectedly",
        save_directory: "Save directory",
        current_directory: "Save location",
        existing_directory_hint: "Existing directory",
        browse: "Browse…",
        change_folder: "Change folder…",
        directory_invalid_short: "No such folder",
        picker_stopped: "The folder picker stopped unexpectedly",
        save_window_png: "Save window PNG",
        save_all_logs: "Save all logs",
        export_har: "Export HAR…",
        save_bodies: "Save bodies…",
    }
    en_tooltips = {
        browse: "Choose the save directory in a folder dialog.",
        browse_unavailable: "No session bus or zenity was found, so type the path or enable a desktop portal or zenity.",
        save_window_png: "Save the visible app content, without the OS window border.",
        save_all_logs: "Save every record since the app started, including ones removed by Clear, with full bodies and regardless of the filter.",
        export_har: "Save the listed requests as a HAR 1.2 file, without bodies or sensitive headers unless you include them.",
        save_bodies: "Save the request and response bodies of many requests into a new folder with a manifest.json.",
    }
    ko = {
        missing_directory: "저장 메뉴에서 존재하는 저장 폴더를 선택하세요",
        worker_stopped: "저장 작업자가 예기치 않게 중지되었습니다",
        save_directory: "저장 폴더",
        current_directory: "현재 저장 위치",
        existing_directory_hint: "존재하는 폴더 경로",
        browse: "찾아보기…",
        change_folder: "폴더 변경…",
        directory_invalid_short: "폴더 없음",
        picker_stopped: "폴더 선택 작업이 중지되었습니다",
        save_window_png: "창 화면 PNG 저장",
        save_all_logs: "전체 로그 저장",
        export_har: "HAR 내보내기…",
        save_bodies: "본문 일괄 저장…",
    }
    ko_tooltips = {
        browse: "폴더 선택 창에서 저장 폴더를 고릅니다.",
        browse_unavailable: "세션 버스와 zenity가 없어 경로를 직접 입력하거나 데스크톱 포털 또는 zenity를 설치해야 합니다.",
        save_window_png: "OS 창 테두리를 제외한 현재 앱 화면을 PNG로 저장합니다.",
        save_all_logs: "앱 시작 이후의 모든 기록과 전체 본문을 Clear로 지운 기록까지 포함해, 필터와 관계없이 저장합니다.",
        export_har: "목록의 요청을 HAR 1.2 파일로 저장하며, 본문과 민감 헤더는 직접 선택하지 않으면 제외됩니다.",
        save_bodies: "여러 요청의 요청·응답 본문을 manifest.json과 함께 새 폴더에 저장합니다.",
    }
}

/// Toolbar notice after a file save succeeds.
#[must_use]
pub fn saved_path(lang: Language, path: &Path) -> String {
    match lang {
        Language::English => format!("Saved: {}", path.display()),
        Language::Korean => format!("저장됨: {}", path.display()),
    }
}

/// Toolbar notice after a file save fails.
#[must_use]
pub fn save_failed(lang: Language, detail: &str) -> String {
    match lang {
        Language::English => format!("Save failed: {detail}"),
        Language::Korean => format!("저장 실패: {detail}"),
    }
}
