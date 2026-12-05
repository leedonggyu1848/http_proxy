# 프로젝트 목표

HTTP Inspector는 로컬 프록시로 HTTP 요청·응답과 선택적으로 복호화한 HTTPS 트래픽을 보여 주는 Linux 데스크톱 앱이다. 전달의 정확성과 이해하기 쉬운 화면을 우선한다.

## 개발 환경

- 명령은 저장소 루트 또는 작업 워크트리 루트에서 실행한다.
- Linux 시스템 패키지는 README의 설치 명령을 따른다. UI 확인에는 X11 디스플레이가 필요하다.
- `XDG_DATA_HOME` 또는 `HOME`이 CA 저장 위치를 정한다. CA 개인키 파일은 열어 출력하거나 공유하지 않는다.

개발 중 실행:

```bash
cargo run
```

릴리스 빌드:

```bash
cargo build --release
```

릴리스 모드 실행:

```bash
cargo run --release
```

## 개발 테스트

- 문서만 바꾸면 `git diff --check`를 실행한다.
- Rust 코드를 바꾸면 `cargo fmt --all --check`를 실행한다. 작성 중에는 변경 크레이트와 그 역의존 크레이트에 `cargo clippy -p <크레이트> --all-targets --all-features -- -D warnings`와 `cargo test -p <크레이트> --all-features`를 실행한다.
- 의존성이나 `deny.toml`을 바꾸면 `cargo deny check`도 실행한다. 없으면 `cargo install --locked cargo-deny`로 설치한다.
- 릴리스 자동화 스크립트를 바꾸면 [릴리스 자동화 테스트](docs/code-quality.md#릴리스-자동화)를 실행한다.
- PR을 열기 전에 아래 전체 검증을 한 번에 실행한다. CI가 무엇을 검사하는지는 [CI 실행 범위](docs/development.md#ci)에 있다.

```bash
git diff --check "$(git merge-base origin/main HEAD)" &&
cargo fmt --all --check &&
cargo clippy --workspace --all-targets --all-features -- -D warnings &&
cargo test --workspace --all-features &&
cargo test --workspace --exclude http-inspector-ui --no-default-features &&
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps &&
cargo deny check
```

- 릴리스 프로필이나 패키징을 바꾸면 위 검증 뒤에 `cargo build --release`도 실행한다. 그 밖의 변경은 Release 빌드를 일정 실행 CI에 맡긴다.

## 이슈 해결 지침

이슈 해결 요청을 받은 메인 agent는 직접 코드를 쓰지 않고 아래 순서로 subagent를 조율한다. 시작 전에 `.agents/skills/issue-orchestration/SKILL.md`(브리프 전달, PR 분할, 동시 실행 수, 모델 선택, 재리뷰 범위)를 읽고 따른다. 코드를 옮기기만 하는 리팩터링(파일 분할, 테스트 분리)은 작성 agent와 리뷰 agent가 모두 `.agents/skills/move-only-refactor/SKILL.md`를 따른다.

1. **탐색**: 탐색 agent를 먼저 생성해 관련 구조와 영향 범위를 파악하게 한다. 탐색 agent는 저장소를 수정하지 않지만 브리프 파일을 써야 하므로 파일을 쓸 수 있는 타입으로 띄운다. 탐색 agent는 아래 항목만 담은 브리프를 파일로 쓰고 종료한다. 브리프는 작성 agent가 참고 파일을 다시 열지 않아도 되게 쓴다. 저장소 전체 규칙을 조사할 때는 `git ls-files`로 범위를 잡아 `tests/`, `benches/`를 빠뜨리지 않는다.
   - 수정 대상 파일 목록과 핵심 심볼·라인 범위·시그니처
   - 수정 지점마다 실제 코드 발췌(시그니처와 핵심 10~20줄). 재사용할 헬퍼와 대표 테스트 헬퍼도 시그니처와 사용 예 한 줄을 넣는다.
   - 호출·의존 관계(영향받는 테스트·CLI·직렬화 지점 포함)
   - 변경 크레이트 이름 목록과 앱 서비스(`http-inspector-app`) 공개 API 변경 여부(`yes`/`no`). 변경 크레이트에 `http-inspector-ui`가 없고 앱 API 변경이 `no`인 백엔드 전용 변경이면 UI 변경은 `no`이며, UI 설계 문서 열람, 캡처 agent, UI 테스트·렌더 테스트 작성과 실행을 모두 생략한다.
   - UI 변경 여부(`yes`/`no`)와 화면 모양 변경 여부(`yes`/`no`). 화면 모양 변경은 새 위젯, 배치, 스타일 토큰, 화면 문구가 바뀌는 경우다. UI 변경이 `yes`면 해당 `S`·`D` 규칙 번호를, 화면 모양 변경이 `yes`면 캡처할 상태 목록을 넣는다.
2. **작성**: 작성 agent 하나를 생성해 탐색 브리프 경로를 전달하고, 브랜치·워크트리 생성부터 구현, 검증, PR 생성까지 맡긴다.
   - 백엔드 전용 변경은 작성 중 `cargo check -p http-inspector-ui --all-targets --all-features`로 UI 컴파일을 확인한다. 앱 API가 바뀌면 UI 테스트도 실행한다.
   - 브리프에 발췌된 참고 파일은 다시 열지 않는다.
   - 화면 모양이 바뀌면 캡처를 직접 하지 않는다. 전체 검증과 커밋까지 마친 뒤 워크트리·바이너리 경로와 캡처할 상태 목록을 반환하고 멈춘다. 화면 모양이 바뀌지 않으면 캡처 없이 PR을 만든다.
3. **캡처**(화면 모양 변경 시): 메인 agent가 캡처 agent를 새로 생성해 `.agents/skills/ui-capture/SKILL.md` 절차를 맡긴다. 돌려받은 시트 경로와 점검 결과를 같은 작성 agent에게 보내 캡처를 넣은 PR을 만들게 한다. 점검에서 위반이 나오면 작성 agent가 먼저 고치고 캡처 agent를 새로 생성해 다시 찍는다.
4. **리뷰**: PR이 생성되면 리뷰 agent를 새로 생성해 리뷰하게 한다. 리뷰 agent는 PR 본문의 합성 시트만 열고 개별 캡처는 열지 않는다.
   - 문제가 없으면 [일반 PR의 자동 머지](docs/development.md#자동-머지와-필수-체크) 또는 [릴리스 준비 PR의 승인과 병합](docs/development.md#릴리스-준비와-게시) 절차를 따른다. 자동 머지를 걸면 CI를 기다리지 않고 종료한다. `main`과 충돌하거나 자동 머지 설정이 거부되면 코멘트를 남긴다.
   - 문제가 있으면 PR에 코멘트를 남기고 머지하지 않는다.
5. **수정**: 코멘트가 남으면 새 agent를 만들지 않고 2단계의 같은 작성 agent에게 메시지를 보내 코멘트를 해결해 같은 PR에 push하게 한다. 화면 모양이 바뀌면 3단계처럼 새 캡처 agent로 다시 찍는다.
6. **반복**: PR이 머지될 때까지 4~5단계를 반복한다. 메인 agent는 자동 머지를 건 PR의 상태를 확인하고, CI가 실패하면 실패한 job과 로그 링크를 같은 작성 agent에게 보낸다. 리뷰는 매번 새 리뷰 agent가 맡는다. 재리뷰 agent는 이전 코멘트와 수정 커밋만 확인하고, 이전 리뷰가 통과시킨 항목은 다시 검사하지 않는다.

## 코드 작성 지침

- **코드 탐색**: 메인 저장소 루트의 `graphify-out/`으로 구조를 좁힌 뒤 필요한 파일만 읽는다(워크트리에 없으면 메인 저장소 것을 조회한다).
  - 그래프를 조회만 할 때는 `.agents/skills/graphify/SKILL.md`를 읽지 않는다. 그래프를 빌드하거나 갱신할 때만 읽는다.
  - `graphify query`에 `http`, `forward`, `stream` 같은 범용 단어를 섞지 않는다. 심볼명으로 `explain`/`path`/`--dfs`를 쓰거나 `graphify-out/graph.json`에서 심볼·파일의 1-hop 호출 관계를 직접 조회한다.
  - 편집하지 않을 참고 파일은 `rg -n`이나 줄 범위로 필요한 심볼 주변만 읽는다. 테스트 패턴은 대표 테스트 파일 1개의 헬퍼 구간만 본다.
  - `main`에 큰 변경이 반영되면 `graphify update .`로 `graphify-out/`을 갱신한다.
- **일괄 실행**: 여러 검증 명령은 한 번의 셸 호출로 묶는다. 서로 의존하지 않는 조회·편집·명령은 한 턴에 함께 호출한다. 한 파일의 여러 수정은 한 번의 편집으로 끝내고, 편집한 파일을 확인용으로 다시 읽지 않는다.
- **로그 부분 읽기**: 빌드·테스트 로그는 전체를 읽지 않는다. 성공하면 종료 코드와 요약만, 실패하면 `tail -n 40`이나 오류 줄만 읽는다.
- **기능은 테스트로, 화면은 시트로**: 무엇을 보여 줄지(분기, 상태 구분, 값 형식)는 뷰모델 단위 테스트로, 위젯에 그려지는 글자·값은 `egui_kittest` 렌더 테스트(`docs/code-quality.md`의 "UI 렌더 테스트")로 확인한다. 스크린샷으로 기능을 확인하지 않는다. 색, 배치, 잘림은 [UI 캡처](.agents/skills/ui-capture/SKILL.md) 절차의 합성 시트로 확인한다.
- **캡처 데이터 확인**: 프록시가 실제로 받은 데이터는 [CLI의 `--json` 출력](.agents/skills/http-inspector-cli/SKILL.md)으로 확인한다.
- 함수·타입·모듈은 명확한 책임 하나를 가진다.
- 외부 입력은 경계에서 검증하고 내부에는 도메인 타입을 전달한다.
- AGENTS.md나 `.agents/skills/*/SKILL.md`를 만들거나 고칠 때는 `.agents/skills/agent-instructions/SKILL.md`를 따른다.

## UI 디자인 지침

- `crates/http-inspector-ui/src`의 화면, 위젯, 스타일, 화면 문구를 바꾸는 작성 agent(이슈 해결 지침 2·5단계)와 그 PR의 리뷰 agent(4단계)는 작업 전에 다음 두 문서를 읽고 따른다. `docs/ui-design-system.md`는 "규칙"과 "프로젝트 점검 항목"까지 읽고, 토큰·컴포넌트 절은 값을 만들거나 대조할 때만 찾아 읽는다.
  - 범용 슬롭 방지 규칙(`S` 번호)과 PR 전 점검 절차: `.agents/skills/ui-unslop/SKILL.md`
  - 이 프로젝트의 디자인 시스템과 전용 규칙(`D` 번호): [docs/ui-design-system.md](docs/ui-design-system.md)
- 순수 뷰모델·로직만 바뀌거나 UI 변경이 없는 작업(탐색 브리프에서 `no`)에서는 두 문서를 열지 않는다.
- 캡처는 화면 모양이 바뀔 때만 캡처 agent(3단계)가 만든다.

## Git과 커밋 지침

- 깨끗한 `main`에서 `git pull --ff-only origin main`으로 갱신한다. 갱신할 수 없으면 강제 초기화나 임의 stash를 하지 말고 상태를 보고한다.
- 새 코드 작업은 최신 `main`에서 별도 브랜치와 워크트리를 만들어 진행한다. `main`에 직접 커밋하지 않는다.
- 커밋 전 `git status --short`와 diff로 해당 작업의 변경만 들어가는지 확인한다. 생성물, 로그, 사용자의 기존 변경, 비밀정보를 넣지 않는다.
- 커밋 제목은 `<type>: <imperative summary>` 형식의 영어 명령형으로 쓴다.
- 구현·설계·의존성에서 선택한 사항이 있으면 무엇을 왜 골랐는지 커밋 본문에 짧게 적는다. 대안을 검토했다면 선택을 가른 제약도 적는다. 선택이 없는 단순 수정에는 이유를 만들지 않는다.
- 작업이 끝나면 PR을 만든다.

## PR 지침

- 작성자는 [릴리스 라벨 기준](docs/development.md#릴리스-라벨)에 따라 `release:patch`, `release:minor`, `release:none` 중 하나를 붙이고 리뷰어는 분류를 확인한다.
- 사용자가 체감하는 동작을 바꾸면 `CHANGELOG.md`의 `## [Unreleased]`에 항목을 추가한다. 작성 규칙은 [릴리스와 버전](docs/development.md#릴리스와-버전)에 있다.
- PR 제목과 본문은 한국어로 쓴다. 변경한 사용자 동작, 변경 이유, 실행한 검증, 보안·호환성 영향을 설명한다.
- 본문에 자료를 넣고 각각 무엇을 보여 주는지 한 줄로 적는다. 화면 모양이 바뀌면 실제 화면의 합성 시트(최대 두 장)를, 전달 흐름이나 상태 변경은 Mermaid 도식을 넣는다. 로직이나 뷰모델만 바뀌면 캡처 대신 테스트 이름과 결과를 적는다.
- 성능 차트에는 실제 측정값과 조건을 쓴다. 확인하지 않은 화면이나 수치를 만들지 않는다. 캡처에는 테스트용 트래픽만 쓰고 민감정보가 보이지 않는지 확인한다.
- PR이 병합되면 해당 작업의 워크트리와 로컬·원격 브랜치를 정리한다. 미커밋 변경이나 다른 작업이 남았으면 삭제하지 않는다.
