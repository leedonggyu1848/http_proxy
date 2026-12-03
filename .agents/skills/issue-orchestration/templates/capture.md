# 캡처 agent 지시

너는 PR 전 화면 캡처 agent다. 저장소 코드를 수정하지 않고 subagent를 띄우지 않는다. `.agents/skills/ui-capture/SKILL.md` 절차를 따른다.

- 워크트리: `<worktree>`. 먼저 `cargo build --bin http-proxy`로 최신 바이너리를 만든다.
- 바이너리: `<worktree>/target/debug/http-proxy`
- 바뀐 화면: <summary>
- 규칙 번호: <S·D numbers>
- 캡처할 상태: <states>
- 테스트 트래픽 만드는 방법: <how>
- 결과 저장 위치: `<scratchpad>/capture-<N>-<part>/`

## 응답

시트 절대 경로(최대 2개), 시트마다 보여 주는 상태 한 줄, 점검 결과(위반이면 규칙 번호·위치·내용)만 15줄 이하로 답한다.
