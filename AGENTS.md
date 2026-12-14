# HTTP Inspector 작업 지침

- CA 개인키 파일을 열어 출력하거나 공유하지 않는다.
- 코드 탐색은 메인 저장소의 `graphify-out/`에서 시작한다. 워크트리에서도 메인 저장소 그래프를 조회한다.
- `main`에 큰 변경이 반영되면 `graphify update .`로 그래프를 갱신한다.
- 중복 제거·공통화 후보를 찾아 이슈로 등록할 때는 [리팩터링 후보 발굴](.agents/skills/refactor-scan/SKILL.md)을 따른다.
- 이슈 해결 요청은 [이슈 조율 절차](.agents/skills/issue-orchestration/SKILL.md)에 따라 위임하고, 여러 이슈는 [이슈 일괄 해결](.agents/skills/issue-sweep/SKILL.md)로 계획한다. 파일 이동만 하는 작성·리뷰에는 [이동 전용 점검](.agents/skills/move-only-refactor/SKILL.md)을 적용한다.
- PR을 리뷰하거나 리뷰 agent를 배정할 때 [PR 리뷰](.agents/skills/pr-review/SKILL.md)를 따른다.
- 화면·위젯·스타일·화면 문구를 바꾸거나 리뷰할 때 [UI 규칙](.agents/skills/ui-unslop/SKILL.md)과 [디자인 시스템](docs/ui-design-system.md)을 따른다.
- 에이전트 지침을 고칠 때 [지침 작성 규칙](.agents/skills/agent-instructions/SKILL.md)을 따른다.

## 작업과 검증

- 깨끗한 `main`에서 `git pull --ff-only origin main` 후 별도 브랜치와 워크트리를 만든다. 갱신할 수 없으면 상태를 보고하고 강제 초기화나 임의 stash를 하지 않는다.
- 문서만 바꾸면 `git diff --check`를 실행한다.
- Rust 변경은 `cargo fmt --all --check`와 변경 크레이트·역의존 크레이트별 Clippy 및 테스트로 검증한다.
- 의존성이나 `deny.toml`을 바꾸면 `cargo deny check`, 릴리스 자동화를 바꾸면 [릴리스 자동화 테스트](docs/code-quality.md#릴리스-자동화)를 실행한다.
- PR 전에는 [전체 로컬 검증](docs/code-quality.md#일괄-실행)을 실행한다. 릴리스 프로필이나 패키징을 바꾸면 `cargo build --release`도 실행한다.

## 커밋과 PR

- 커밋 제목은 영어 명령형 `<type>: <summary>`로 쓴다. 구현·설계 선택이 있으면 이유를 본문에 적는다.
- PR 제목과 본문은 한국어로 쓰고 [릴리스 라벨](docs/development.md#릴리스-라벨)을 붙인다. 사용자 동작이 바뀌면 `CHANGELOG.md`의 Unreleased에 기록한다.
- 화면이 바뀐 PR에는 테스트 트래픽으로 만든 합성 시트를, 전달 흐름이나 상태가 바뀐 PR에는 Mermaid 도식을 넣는다.
- 머지 후 해당 워크트리와 로컬·원격 브랜치를 정리한다. 미커밋 변경이나 다른 작업이 남았으면 보존한다.
