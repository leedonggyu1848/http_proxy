# UI 디자인 시스템

HTTP Inspector UI에만 적용하는 디자인 규칙과 값을 정한다. 어떤 UI에도 적용되는 슬롭 방지 규칙과 PR 전 캡처 점검 절차는 [ui-unslop 스킬](../.agents/skills/ui-unslop/SKILL.md)에 있다. UI를 바꾸는 작성 agent와 UI PR을 리뷰하는 리뷰 agent는 두 문서를 모두 따른다.

HTTP Inspector는 개발 도구다. 디자인 시스템은 정밀 도킹 워크벤치이고 테마는 Slate Navy & Muted Teal이고 다크와 라이트 두 가지다. 화면을 1px 선으로 나눈 평면 패널로 채우고, 면적의 95% 이상을 무채색으로 둔다. 빽빽함과 글자 중심의 기준은 DevTools Network 패널, Wireshark, mitmproxy, Charles다.

규칙 번호 `D1`, `D2`…는 리뷰에서 인용하는 고정 식별자다. `S` 번호는 ui-unslop 스킬의 규칙이다. 삭제된 규칙의 번호는 빈 채로 두고, 새 규칙은 다음 번호를 받아 해당 절 끝에 둔다. 각 규칙은 캡처나 코드를 보고 예나 아니오로 판정한다.

규칙이 가리키는 색 값, 글자 크기, 치수, 컴포넌트 규격과 그 Rust 이름은 [UI 디자인 토큰](ui-design-tokens.md)에 있다. 스타일 토큰이나 위젯을 만들거나 바꿀 때, 리뷰에서 값을 대조할 때 필요한 절만 찾아 읽는다.

## 규칙

### 색

- **D1.** 정상 응답(2xx)·완료 단계는 의미 색을 칠하지 않고 기본 글자색으로 쓴다(S7). 메서드 이름은 범주 색 글자(D9)로 구분하며, 색만으로 구분하지 않고 이름을 함께 쓴다(D7). `status.ok`는 연결됨, 실행 중 같은 상태 도트에만 쓴다.
- **D2.** 의미 색을 쓰는 예외와 상태 변화(S8)는 4xx·5xx 응답, 연결 실패, 취소, 프록시 중지다.
- **D3.** `accent.primary`는 선택 바, 켜진 토글 바, 활성 경로, 차트 선에 쓴다. `accent.secondary`는 포커스 링, 교차 강조, 스플리터 호버에 쓴다.
- **D4.** 실패 행은 레프트 틱과 상태 글자색 중 하나만 쓴다(S15). 선택 행과 켜진 토글의 배경과 2px 바 조합(D23, D25)은 한 표시로 센다. 선택은 실패와 다른 정보이므로 함께 써도 되고, 행 왼쪽 끝은 선택 바가 쓰며 레프트 틱은 상태 셀의 글자 앞에 둔다.
- **D5.** 그림자는 팝업과 드롭다운 메뉴의 경계 그림자만 허용한다. 반투명 색은 `surfaces.hover`, `surfaces.selected`, `surfaces.cross_highlight` 토큰으로만 쓴다.
- **D6.** 색 값은 `crates/http-inspector-ui/src/style/tokens/` 모듈(`tokens.rs`와 그 하위 파일, 원색 값은 `tokens/colors.rs`)에만 정의한다. 화면 코드는 토큰 이름이나 `Tone`으로 의미를 고르고 `Color32::from_rgb`·`from_rgba_unmultiplied`를 직접 쓰지 않는다. Clippy의 `disallowed_methods`가 색 생성자를 검사한다. `Color32::BLACK` 같은 상수는 리뷰에서 확인한다.
- **D7.** 색만으로 의미를 전달하지 않는다. 상태는 `404 Not Found`처럼 글자로도 보인다. 글자와 그 글자가 실제로 놓이는 배경의 대비는 라이트·다크 테마 모두 WCAG AA(4.5:1) 이상이다. 도트, 틱, 바, 포커스 링은 인접 배경과 3:1 이상이다. `crates/http-inspector-ui/src/style/theme.rs`의 `status_text_meets_aa_on_all_widget_backgrounds`가 글자 대비를 검사한다. 새 글자색은 그 테스트의 글자색 목록에, 글자가 놓이는 새 배경은 `text_backgrounds()`에 추가한다. D8로 데이터 표면에만 쓰는 글자색은 `data_backgrounds()`로 검사하고, `marks_meet_three_to_one_on_every_surface`가 도트·틱·바 색의 3:1을 검사한다.
- **D8.** 다음 토큰은 4.5:1에 못 미치는 배경이 있으므로 정한 용도에만 쓴다. 토큰 값을 바꾸지 않고 용도를 줄인다. 계산값은 [대비](ui-design-tokens.md#대비)에 있다.
  - `text.muted`: 비활성 아이콘, 키-값 콜론, 줄 번호·오프셋 거터, 라벨이나 툴팁이 따로 있는 입력의 힌트, 관계도 비활성 노드 테두리와 간선(글자 아님, 3:1 이상)
  - `text.disabled`: 비활성 컨트롤 글자
  - `accent.primary`, `accent.secondary`, `status.ok`: 글자에 쓰지 않는다. 바, 도트, 틱, 링, 선에만 쓴다.
  - `status.warn`, `status.error`, 범주 색 글자: `pane`, `elevated`, `hover`, `selected` 배경에만 쓴다. `chrome`과 `cross_highlight` 위에서는 도트나 틱과 기본 글자색을 쓴다.
- **D9.** 범주 색(Cat-1~6)은 글자나 6px 도트에만 쓰고 면을 채우지 않는다. Cat-5는 도트에만 쓴다.

### 모양

- **D10.** 영역은 `borders.structural` 1px 선으로 나눈 도킹 패널이다(S12).
- **D11.** 패널, 툴바, 표, 분할 영역, 상세 패널의 모서리는 0(`Radius::PANE`)이다. 버튼, 입력, 드롭다운, 팝업, 메뉴는 4pt(`Radius::CONTROL`)다. 단축키 칩과 스크롤바 썸만 2pt(`Radius::MICRO`)다. 양 끝이 반원인 pill 모양은 쓰지 않는다.
- **D12.** 간격, 모서리, 글자 크기, 치수, 선 굵기는 `Space`, `Radius`, `TypeScale`, `StrokeWidth`(`tokens/scale.rs`)와 `Layout`(`tokens/layout.rs`) 값만 쓴다. 토큰 값이 다른 규칙을 어기면 화면 코드에서 우회하지 말고 해당 토큰 파일의 값을 고친다. 새 값이 필요하면 해당 토큰 파일에 더하고 PR 본문에 이유를 적는다. Clippy의 `disallowed_methods`가 `FontId` 생성자를 검사한다. 화면에서는 테마의 글자 스타일이나 `style::fonts`의 함수를 쓴다.

### 글

- **D13.** 툴팁보다 긴 설명(S1)은 `docs/guide/`에 둔다.
- **D14.** 화면 문구는 영어와 한국어를 지원하고 **unslop** 스킬의 원칙을 따른다. 프로토콜·표준·고유 기술 용어(`HTTP`, `HTTPS`, `CONNECT`, `CA`, `HAR`, `cURL`, `URL`, `JSON`, `XML`, HTTP 메서드·헤더 이름, `200 OK` 등)는 원문을 유지한다.

### 서체와 아이콘

서체와 아이콘 도입은 아직 정하지 않았다. D16과 D17이 그 결정의 조건이다.

- **D15.** UI 글자는 sans, 데이터는 mono로 쓴다. 시간, 크기, 개수, 상태 코드, 포트처럼 바뀌거나 세로로 비교하는 숫자는 mono로 써서 자릿수 폭을 고정한다. 글자 크기와 굵기는 [글자](ui-design-tokens.md#글자)의 타입 스케일을 따른다.
- **D16.** 서체를 바꾸거나 더하는 결정은 재디자인 PR 한 곳에서 내린다. 그 PR은 라이선스(OFL 여부), 바이너리 크기 변화, 현대 한글 11,172자 커버리지, 굵기 500·600 표현 방법을 비교해 본문에 적는다. 그 밖의 PR은 글꼴을 추가하지 않는다.
- **D17.** 아이콘 없이 글자 라벨만으로 모든 규칙을 지킬 수 있다. 아이콘을 들이면 14 또는 16px, 1.5px 라인 아이콘 세트 하나만 쓰고, 컨트롤의 글자 라벨을 대신할 때만 쓴다. 아이콘만 있는 버튼에는 1~3단어 툴팁과 접근성 라벨을 단다. 아이콘 글꼴이나 크레이트를 추가하는 PR은 라이선스를 적고 `cargo deny check`를 통과한다.

### 배치

- **D18.** 밀도를 우선한다. 표 행은 `Layout::TABLE_ROW_HEIGHT`(26pt), 표 헤더는 28pt, 트리 행은 24pt다. 행 전체를 클릭 영역으로 두어 24pt 이상의 대상 크기를 지킨다. 데이터 영역 안의 여백은 `Space::SM`(8pt) 이하다.
- **D19.** 차트 선은 1.5px 단색이고 면을 채우지 않는다.
- **D20.** 호버, 선택, 포커스 전환은 즉시이거나 80ms 이하다. 패널 접기 같은 레이아웃 전환만 140ms 이하다. 테마는 애니메이션 없이 바꾼다.
- **D21.** 목록, 표, 트리는 ↑·↓, ←·→, Enter, Esc로 다룰 수 있다. 한 패널의 선택과 연관된 다른 패널의 항목은 `surfaces.cross_highlight` 배경으로 보인다.
- **D22.** 화면은 툴바(42pt), 선택적 보조 스트립, 주 패널과 인스펙터 분할, 상태 바(24pt) 순서다. 분할 패널마다 28pt 패널 헤더를 두고 왼쪽에 이름이나 탭, 오른쪽에 그 패널의 행동만 둔다. 스플리터는 1px 선과 5px 히트 영역, 스크롤바는 6pt다.
- **D23.** 표 헤더는 `surfaces.chrome` 배경으로 위에 고정한다. 행은 `borders.subtle` 1px 선으로 나누고 줄무늬를 쓰지 않는다. 근거는 [데이터 표](ui-design-tokens.md#데이터-표)에 있다. 선택 행은 `surfaces.selected` 배경과 왼쪽 2px `accent.primary` 바로 표시한다. 숫자, 크기, 시간 열은 오른쪽에 맞춘다.
- **D24.** 트리와 키-값 인스펙터는 깊이마다 16pt 들여쓰고 1px 가이드를 그린다. 키는 `text.secondary`, 값은 mono `text.primary`다. 원시 뷰어의 범위 강조는 테두리 없는 배경 하나다.
- **D25.** 버튼은 Ghost, Outline, Primary 세 종류이고 높이는 툴바 28pt, 패널 안 24pt다. 입력은 28pt이고, 포커스는 `accent.secondary` 테두리와 1px 바깥 선으로, 잘못된 값은 `status.error` 테두리와 오른쪽 끝 한 줄로 보인다.
- **D26.** 보조 스트립과 핵심 수치(`TypeScale::KPI`)는 표나 상태 바에 없는 값을 비교하거나 판단해야 할 때만 쓴다. 이미 보이는 개수를 크게 다시 적는 장식 숫자를 만들지 않는다. 수치마다 1~3단어 라벨을 붙인다.

## 이 저장소의 예

아래 나쁜 예는 `docs/screenshots/request-list-dark.png`(PR #228)와 PR #229의 `start-checklist.png`, `https-setup.png`에서 확인한 화면이다.

| 나쁜 예 | 어긴 규칙 | 좋은 예 |
| --- | --- | --- |
| 모든 행에 파란 `GET` 배지와 초록 `200 OK` pill이 있어 `403`·`500` 행이 묻힌다. 실패 행은 왼쪽 띠와 빨간 pill로 두 번 표시된다. | S7, D1, S15, D4, S11, D11 | `GET`은 상자 없는 범주 색 글자, `200 OK`는 `text.primary` 글자다. `403 Forbidden`은 `status.warn`, `500 Internal Server Error`는 `status.error` 글자색 하나로 표시한다. |
| 빈 화면의 `Start capturing` 카드에 부제, 번호 동그라미, `Done`·`Needed`·`Optional` pill, 단계별 설명 문단이 있다. | S12, S1, S2, S3, S17 | 표 자리에 `No requests yet. Proxy listening on 127.0.0.1:18930` 한 줄과 `Open Browser`, `Copy proxy URL` 버튼을 둔다. |
| HTTPS 설정 패널의 단계마다 2~3줄 설명이 있고 권한 경고가 늘 보인다. | S1, S4, S17 | `Create CA`, `Register CA`, `Restart with decryption`을 순서대로 두고 앞 단계가 끝나지 않은 항목은 비활성으로 둔다. 이유는 한 문장 툴팁으로 쓴다. 경고는 복호화를 켜는 확인 단계에서 한 번 보인다. |
| 요청 수가 `Requests 17`, `All 17`, `17 requests`로 세 번 보이고 `Open Browser`가 상단 바와 체크리스트에 두 번 있다. | S16 | 요청 수는 상태 바에만, `Open Browser`는 상단 바에만 둔다. |

## 프로젝트 점검 항목

ui-unslop 스킬의 PR 전 점검 절차에 아래 항목을 더한다. 결과는 같은 "UI 디자인 점검" 절에 적는다.

- 캡처: 색이나 스타일 토큰을 바꿨다면 라이트·다크 테마를 모두 찍는다. 캡처에는 테스트 트래픽을 쓴다.
- 아래 질문에 모두 아니오여야 한다.
  - 2xx 행, 메서드, 완료된 단계에 의미 색이 있거나 `status.ok`를 도트 밖에 썼는가? (D1, D2)
  - 둥근 패널·표가 있는가? (D11)
  - 토큰 밖 색이나 줄무늬가 있는가? (D5, D6, D23)
  - 대비 미달 토큰을 D8의 용도 밖에 썼거나 `accent.*`·`status.ok`로 칠한 글자가 있는가? (D7, D8)
  - 툴바·상태 바·패널 헤더·표·트리의 치수가 `Layout` 값과 다르거나 숫자 리터럴로 정해졌는가? 라이트와 다크 캡처에서 경계 위치가 다른가? (D12, D18, D22)
  - 숫자, 크기, 시간이 sans이거나 왼쪽 정렬인가? (D15, D23)
  - 정한 세트 밖의 아이콘이나 80ms를 넘는 상태 전환이 있는가? (D17, D20)
  - DevTools Network 패널 옆에서 혼자 달라 보이는 요소가 있는가? 있으면 어긴 규칙을 찾는다.

## 원칙

원문 명세는 CSS 변수로 쓰였다. egui 앱은 CSS를 읽지 않으므로 각 토큰을 `crates/http-inspector-ui/src/style/tokens.rs`의 Rust 이름 하나에 대응시킨다. 표의 Rust 이름은 재디자인 PR이 만들 이름이다. 지금 코드에 있는 이름과 다르면 재디자인 PR에서 바꾼다.

- 화면은 1px 실선으로 나눈 평면 패널로 채운다. 패널을 둥근 카드로 띄우지 않는다.
- 면적의 95% 이상은 무채색과 딥 슬레이트다. 틸과 스카이 블루는 활성 상태, 선택 항목, 핵심 행동에만 쓴다.
- 다크와 라이트는 색만 다르다. 경계 위치, 위계, 치수는 1px도 다르지 않다.
- 그림자, 글로우, 배경 블러, 그라데이션, pill 배지, 대기 중 애니메이션, 패널 안의 테두리 상자를 쓰지 않는다. 팝업과 드롭다운 메뉴만 예외로 경계 그림자를 쓴다.
