# 프로젝트 목표

HTTP Inspector는 로컬 프록시로 HTTP 요청·응답과 선택적으로 복호화한 HTTPS 트래픽을 보여 주는 Linux 데스크톱 앱이다. 전달의 정확성과 이해하기 쉬운 화면을 우선한다.

## 개발 환경

- 명령은 저장소 루트 또는 작업 워크트리 루트에서 실행한다. 실행은 `cargo run`, 릴리스 빌드는 `cargo build --release`다.
- Linux 시스템 패키지는 README의 설치 명령을 따른다. UI 확인에는 X11 디스플레이가 필요하다.
- `XDG_DATA_HOME` 또는 `HOME`이 CA 저장 위치를 정한다. CA 개인키 파일은 열어 출력하거나 공유하지 않는다.

## 검증

빌드와 테스트는 `scripts/verify.sh`로 실행한다. 단계마다 한 줄만 출력하고, 실패하면 그 단계 로그의 마지막 40줄을 보여 준다. 전체 로그는 `target/verify-logs/`에 남는다.

- 문서만 바꾸면 `scripts/verify.sh --docs`
- 작성 중에는 변경 크레이트와 그 역의존 크레이트에 `scripts/verify.sh -p <크레이트> [-p <크레이트>...]`. UI 크레이트를 바꾸지 않았으면 `--check-ui`, 의존성이나 `deny.toml`을 바꿨으면 `--deny`를 붙인다.
- PR을 열기 전에 `scripts/verify.sh --full`. 릴리스 프로필이나 패키징을 바꿨으면 `--release`를 붙인다. CI가 검사하는 범위는 [CI 실행 범위](docs/development.md#ci)에 있다.

## 이슈 해결

이슈 해결 요청을 받은 메인 agent는 직접 코드를 쓰지 않고 `.agents/skills/issue-orchestration/SKILL.md`에 따라 subagent를 조율한다. subagent는 메인 agent가 준 지시를 따른다.

## 코드 작성 지침

- **코드 탐색**: 구조는 메인 저장소 루트의 `graphify-out/`으로 좁힌다. 편집하지 않을 파일은 `rg -n`이나 줄 범위로 필요한 심볼 주변만 읽고, 같은 파일은 필요한 범위를 한 번에 읽는다.
- **일괄 실행**: 서로 의존하지 않는 조회·편집·명령은 한 턴에 함께 호출한다. 한 파일의 여러 수정은 한 번의 편집으로 끝내고, 편집한 파일을 확인용으로 다시 읽지 않는다.
- **기능은 테스트로, 화면은 시트로**: 무엇을 보여 줄지는 뷰모델 단위 테스트로, 위젯에 그려지는 글자·값은 렌더 테스트(`docs/code-quality.md`의 "UI 렌더 테스트")로 확인한다. 스크린샷으로 기능을 확인하지 않는다.
- **캡처 데이터 확인**: 프록시가 실제로 받은 데이터는 [CLI의 `--json` 출력](.agents/skills/http-inspector-cli/SKILL.md)으로 확인한다.
- 함수·타입·모듈은 명확한 책임 하나를 가진다.
- 외부 입력은 경계에서 검증하고 내부에는 도메인 타입을 전달한다.
- `crates/http-inspector-ui/src`의 화면, 위젯, 스타일, 화면 문구를 바꾸면 `.agents/skills/ui-unslop/SKILL.md`와 [docs/ui-design-system.md](docs/ui-design-system.md)를 따른다. 토큰 값은 [docs/ui-design-tokens.md](docs/ui-design-tokens.md)에서 필요한 절만 찾아 읽는다. UI를 바꾸지 않으면 세 문서를 열지 않는다.
- AGENTS.md나 `.agents/skills/*/SKILL.md`를 만들거나 고칠 때는 `.agents/skills/agent-instructions/SKILL.md`를 따른다.

## Git과 커밋 지침

- 깨끗한 `main`에서 `git pull --ff-only origin main`으로 갱신한다. 갱신할 수 없으면 강제 초기화나 임의 stash를 하지 말고 상태를 보고한다.
- 새 코드 작업은 최신 `main`에서 별도 브랜치와 워크트리를 만들어 진행한다. `main`에 직접 커밋하지 않는다.
- 커밋 전 `git status --short`와 diff로 해당 작업의 변경만 들어가는지 확인한다. 생성물, 로그, 사용자의 기존 변경, 비밀정보를 넣지 않는다.
- 커밋 제목은 `<type>: <Imperative summary>` 형식의 영어 명령형으로 쓴다. 자동 머지 스크립트가 첫 커밋 제목을 squash 제목으로 쓴다.
- 구현·설계·의존성에서 선택한 사항이 있으면 무엇을 왜 골랐는지 커밋 본문에 짧게 적는다. 대안을 검토했다면 선택을 가른 제약도 적는다. 선택이 없는 단순 수정에는 이유를 만들지 않는다.

## PR 지침

- 사용자가 체감하는 동작을 바꾸면 `CHANGELOG.md`의 `## [Unreleased]`에 항목을 추가한다. 작성 규칙은 [릴리스와 버전](docs/development.md#릴리스와-버전)에 있고, 절 구조는 CI가 검사한다.
- PR 제목과 본문은 한국어로 쓴다. 변경한 사용자 동작, 변경 이유, 실행한 검증, 보안·호환성 영향을 설명한다.
- 본문에 자료를 넣고 각각 무엇을 보여 주는지 한 줄로 적는다. 화면 모양이 바뀌면 실제 화면의 합성 시트(최대 두 장)를, 전달 흐름이나 상태 변경은 Mermaid 도식을 넣는다. 로직이나 뷰모델만 바뀌면 캡처 대신 테스트 이름과 결과를 적는다.
- 성능 차트에는 실제 측정값과 조건을 쓴다. 확인하지 않은 화면이나 수치를 만들지 않는다. 캡처에는 테스트용 트래픽만 쓰고 민감정보가 보이지 않는지 확인한다.
- 머지는 `scripts/agent/auto-merge.sh <N>`으로 자동 머지를 걸고 CI를 기다리지 않는다. 머지 후 `scripts/agent/cleanup-merged.sh`로 로컬 워크트리와 브랜치를 정리한다.
