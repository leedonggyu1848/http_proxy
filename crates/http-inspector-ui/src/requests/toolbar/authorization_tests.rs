use std::io;

use super::session_error_text;
use crate::app::state::{DashSessionError, HlsSessionError, RangeMergeError, SessionError};
use crate::i18n::Language;

#[test]
fn session_errors_retranslate_when_language_switches() {
    let missing_dir = || {
        io::Error::new(
            io::ErrorKind::NotADirectory,
            http_inspector_app::storage::MissingSaveDirectory,
        )
    };

    let hls = SessionError::HlsDownload(HlsSessionError::Directory(missing_dir()));
    assert_eq!(
        session_error_text(&hls, Language::English),
        "HLS download failed: Choose an existing save directory in the Save menu"
    );
    assert_eq!(
        session_error_text(&hls, Language::Korean),
        "HLS 다운로드 실패: 저장 메뉴에서 존재하는 저장 폴더를 선택하세요"
    );

    let dash = SessionError::DashDownload(DashSessionError::Directory(missing_dir()));
    assert_eq!(
        session_error_text(&dash, Language::English),
        "DASH download failed: Choose an existing save directory in the Save menu"
    );
    assert_eq!(
        session_error_text(&dash, Language::Korean),
        "DASH 다운로드 실패: 저장 메뉴에서 존재하는 저장 폴더를 선택하세요"
    );

    let merge_dir = SessionError::RangeMerge(RangeMergeError::Directory(missing_dir()));
    assert_eq!(
        session_error_text(&merge_dir, Language::English),
        "Merging ranges failed: Choose an existing save directory in the Save menu"
    );
    assert_eq!(
        session_error_text(&merge_dir, Language::Korean),
        "범위 응답 병합 실패: 저장 메뉴에서 존재하는 저장 폴더를 선택하세요"
    );

    let unavailable = SessionError::RangeMerge(RangeMergeError::SavingUnavailable);
    assert_eq!(
        session_error_text(&unavailable, Language::English),
        "Merging ranges failed: Saving bodies is unavailable"
    );
    assert_eq!(
        session_error_text(&unavailable, Language::Korean),
        "범위 응답 병합 실패: 본문 저장을 사용할 수 없습니다"
    );

    let stopped = SessionError::RangeMerge(RangeMergeError::WorkerStopped);
    assert_eq!(
        session_error_text(&stopped, Language::English),
        "Merging ranges failed: The range planning worker stopped unexpectedly"
    );
    assert_eq!(
        session_error_text(&stopped, Language::Korean),
        "범위 응답 병합 실패: 범위 병합 계획 작업자가 예기치 않게 중지되었습니다"
    );
}
