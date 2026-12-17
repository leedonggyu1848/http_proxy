# 사용자 가이드

[README](../../README.md)로 돌아가기

앱을 [설치](../../README.md#설치)한 뒤 [빠른 시작](../../README.md#빠른-시작)으로 첫 요청을 기록한다. 아래 문서에서 필요한 기능의 사용법과 한도를 찾을 수 있다.

| 문서 | 내용 |
| --- | --- |
| [화면과 조작](interface.md) | 화면 구성, 좁은 창 동작, 요청 목록 단축키, 테마, 화면 읽기 프로그램, 글꼴 |
| [프록시 포트와 캡처 범위](proxy-and-capture.md) | 포트 결정 순서, `curl`·환경 변수 사용, 기록되는 트래픽과 기록되지 않는 트래픽 |
| [HTTPS 복호화와 검사 브라우저](https.md) | 복호화 켜기, CA 상태 표시, 검사 브라우저, OS별 CA 등록 위치와 제거, 개인키 주의사항 |
| [요청 검색](search.md) | 검색 범위(URL·헤더·본문), 대소문자·정규식, 본문 검색 범위와 압축 해제, 일치 위치 강조 |
| [본문 보기](body-view.md) | 미리보기 한도, 압축 해제, 형식별 Pretty/Raw/Tree, XML·JSON 트리, 이미지 미리보기 |
| [요청을 수정해 다시 보내기](resend.md) | **Edit and Resend** 편집기, 원본 비교, 민감 헤더와 큰 본문 처리 |
| [요청을 cURL 명령으로 복사하기](copy-as-curl.md) | **Copy as cURL** 명령 형식, 셸 인용, 가려진 헤더와 잘린 본문 처리 |
| [창, 로그와 본문 저장](logs.md) | 창 PNG, 전체 로그, 개별·일괄 본문 저장, 206 응답 합치기, 저장 한도 |
| [HAR로 내보내기](har.md) | **Export HAR…**, 기본 제외 항목, 잘린 본문·`CONNECT` 터널·실패 기록 표현, Chrome DevTools 호환 |
| [파일과 영상 자동 저장](playback.md) | JPEG·HTML 등 여러 형식 선택, 추가 확장자, HLS·DASH 전체 다운로드와 재생분 저장, 라이브 녹화 |
| [HLS 다운로드](hls.md) | 화질 선택, 캡처하지 못한 조각 받기, 직접 입력한 Cookie·Authorization의 범위와 폐기 |
| [DASH 다운로드](dash.md) | 정적 VOD 표현 선택(비디오·오디오), 지원 범위와 차단 사유, MPD 출처 기준 수동 Cookie·Authorization |
| [URL 맵과 관계 그래프](url-map.md) | 호스트·경로 트리, 동적 ID 접기, 엔드포인트별 요청·응답 구조, 서드파티·호출 관계 그래프, 내보내기, 값 비보관 |

기여에 필요한 환경 설정과 코드 구조는 [개발자 가이드](../developer-guide/README.md)에서 확인한다.
