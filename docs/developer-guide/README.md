# HTTP Inspector 코드베이스 가이드

HTTP Inspector에 처음 기여하는 개발자를 위한 가이드다. 로컬 HTTP 요청 한 건을 따라가면서 네트워크 전달, 캡처, 화면 표시가 어디서 이어지는지 살펴본다.

[소스 빌드 환경](../../README.md#소스에서-빌드)을 설정한다. PR을 준비할 때는 [로컬 검증 일괄 실행](../code-quality.md#일괄-실행)과 [CI와 릴리스](../development.md)를 참고한다.

## 처음 읽을 순서

1. [요청의 수명](request-lifecycle.md)에서 프록시가 언제 요청 행을 만들고 언제 응답과 본문을 기록하는지 확인한다.
2. [캡처와 저장](capture-and-storage.md)에서 화면, 로그, 내보내기가 서로 다른 데이터를 보여 줄 수 있는 이유를 확인한다.
3. [UI와 분석](ui-and-analysis.md)에서 같은 요청이 목록, 검색 결과, URL 맵에 반영되는 흐름을 살펴본다.
4. [테스트 선택](testing.md)에서 수정하려는 동작을 다루는 테스트를 찾는다.

## 핵심 파일 해설

각 문서는 함수의 호출 순서, 상태를 소유하는 코드, 동작을 확인할 테스트를 함께 짚는다.

| 파일 | 확인할 동작 |
| --- | --- |
| [`interception/handle.rs`](source/proxy-handle.md) | 프록시 시작, 연결 슬롯, 요청 분기와 중지 |
| [`interception/forward.rs`](source/http-forwarding.md) | 요청 변환, 응답 헤더 도착과 본문 스트리밍 |
| [`exchange/record.rs`](source/exchange-record.md) | 공유 읽기 핸들, 결과 확정, 진행 상태와 시간 계산 |
| [`ui/app/mod.rs`](source/app-ui.md) | 프레임에서의 레코드 수신, 다시 그리기와 화면 상태 |
| [`http-inspector-analysis/src/pipeline.rs`](source/analysis-pipeline.md) | URL 맵 배치, 분석 이벤트와 워커 결과 반영 |

## 코드의 책임

| 위치 | 맡는 일 |
| --- | --- |
| [앱 바이너리](../../src/) | eframe 시작, 프록시와 분석기 연결, 화면 상태와 사용자 동작 |
| [`http-inspector-app`](../../crates/http-inspector-app/) | 화면이 프레임마다 확인하는 앱 서비스: 프록시 시작·중지, 포트, 기록 수신·보존 한도, 분석 파이프라인 |
| [`http-inspector-core`](../../crates/http-inspector-core/) | 프록시 런타임, 재전송 |
| [`http-inspector-host`](../../crates/http-inspector-host/) | 브라우저 연동, 검사 셸, 터미널 |
| [`http-inspector-hls`](../../crates/http-inspector-hls/) | HLS 재생목록 분석과 미디어 다운로드 |
| [`http-inspector-trust`](../../crates/http-inspector-trust/) | CA 생성, 인증서 발급, OS 신뢰 저장소 등록 |
| [`http-inspector-settings`](../../crates/http-inspector-settings/) | 설정 파일 위치, 프록시 포트, 본문 저장 한도, 언어와 테마 설정 |
| [`http-inspector-store`](../../crates/http-inspector-store/) | 세션 로그와 본문 저장 |
| [`http-inspector-exchange`](../../crates/http-inspector-exchange/) | 공유 캡처 타입, 헤더 가림, 미리보기 한도와 상태 |
| [`http-inspector-content`](../../crates/http-inspector-content/) | 압축 해제, 본문 형식 감지와 정리, 이미지 디코딩 |
| [`http-inspector-analysis`](../../crates/http-inspector-analysis/) | 레코드 목록과 필터, 검색, URL 맵과 엔드포인트 집계 |
| [`http-inspector-interop`](../../crates/http-inspector-interop/) | HAR, cURL 명령, URL 맵의 내보내기 형식 |

UI 크레이트는 `http-inspector-app`에만 의존하고 `std::fs`·스레드 생성·소켓·`tokio`를 쓰지 못한다([UI 크레이트 경계](../code-quality.md#ui-크레이트-경계)). 크레이트별로 허용되는 워크스페이스 의존성은 [경계 검사 스크립트](../../scripts/check-boundaries.py)의 `ALLOWED_WORKSPACE_DEPS`에 있다. 캡처 쓰기 핸들의 소유자는 [레코드의 상태](capture-and-storage.md#레코드의-상태)에서 확인한다.

## 증상별로 처음 볼 곳

| 증상 | 코드에서 시작할 곳 |
| --- | --- |
| 브라우저가 요청을 보냈지만 전달에 실패한다 | [`proxy_request`가 있는 프록시 진입점](../../crates/http-inspector-core/src/interception/handle.rs)과 [업스트림 연결](../../crates/http-inspector-core/src/interception/upstream.rs) |
| 상태 코드는 있지만 본문이 끝나지 않았다 | [`Exchange::is_live`](../../crates/http-inspector-exchange/src/exchange/record.rs)와 [`ObservedBody`](../../crates/http-inspector-core/src/interception/capture.rs) |
| 화면에 보이는 본문의 뒷부분을 검색할 수 없다 | [검색 문서 생성과 본문 범위](../../crates/http-inspector-analysis/src/search/document.rs) |
| 요청 행은 있지만 엔드포인트 구조가 아직 비어 있다 | [`AnalysisPipeline::update`](../../crates/http-inspector-analysis/src/pipeline.rs)와 [본문 분석 작업](../../crates/http-inspector-analysis/src/endpoint_analysis.rs) |
| **Clear** 뒤에도 전체 로그에서 요청을 찾을 수 있다 | [`InspectorApp::clear_session`](../../crates/http-inspector-ui/src/app/mod.rs)과 [세션 저널](../../crates/http-inspector-store/src/journal.rs) |
| UI 문구를 추가하거나 번역 경계 검사에 걸린다 | [UI 번역 카탈로그](ui-and-analysis.md#ui-번역-카탈로그-crateshttp-inspector-uisrci18n)와 [`crates/http-inspector-ui/src/i18n/`](../../crates/http-inspector-ui/src/i18n/mod.rs) |
