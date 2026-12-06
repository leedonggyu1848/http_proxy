---
name: issue-orchestration
description: "이슈 해결을 맡은 메인 agent가 탐색·작성·캡처·리뷰 agent를 조율하는 절차. 브리프 전달, PR 분할, 동시 실행 수, 사용할 AI와 역할별 모델 선택, 재리뷰 범위, 정리를 정한다."
---

# 이슈 조율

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
   - 문제가 없으면 [일반 PR의 자동 머지](../../../docs/development.md#자동-머지와-필수-체크) 또는 [릴리스 준비 PR의 승인과 병합](../../../docs/development.md#릴리스-준비와-게시) 절차를 따른다. 자동 머지를 걸면 CI를 기다리지 않고 종료한다. `main`과 충돌하거나 자동 머지 설정이 거부되면 코멘트를 남긴다.
   - 문제가 있으면 PR에 코멘트를 남기고 머지하지 않는다.
5. **수정**: 코멘트가 남으면 새 agent를 만들지 않고 2단계의 같은 작성 agent에게 메시지를 보내 코멘트를 해결해 같은 PR에 push하게 한다. 화면 모양이 바뀌면 3단계처럼 새 캡처 agent로 다시 찍는다.
6. **반복**: PR이 머지될 때까지 4~5단계를 반복한다. 메인 agent는 자동 머지를 건 PR의 상태를 확인하고, CI가 실패하면 실패한 job과 로그 링크를 같은 작성 agent에게 보낸다. 리뷰는 매번 새 리뷰 agent가 맡는다. 재리뷰 agent는 이전 코멘트와 수정 커밋만 확인하고, 이전 리뷰가 통과시킨 항목은 다시 검사하지 않는다.

## 브리프 전달

- 탐색 agent 프롬프트에 저장소를 수정하지 말라고 적는다. 부모 대화는 물려주지 않는다.
- 첫 지시에 함께 적는다: 브리프 경로(scratchpad의 `brief-<issue>-<part>.md`), 응답은 경로와 10줄 이하 요약만, 결정할 쟁점은 요약에 적기.
- 메인 agent는 요약만 보고 결정하고, 결정 사항만 작성 agent 프롬프트에 적는다. 브리프는 경로로 넘기고 다시 쓰지 않는다.
- 여러 agent에 같은 규칙을 줄 때는 scratchpad에 공통 지침 파일 하나를 만들고 프롬프트에는 경로와 차이만 적는다.

## PR 분할

- PR 하나에 크레이트 하나 또는 화면 영역 하나, 편집 파일은 대략 4개 이하.
- 예외: 목적이 같고 선행 파트도 같은 작은 파트는 크레이트가 달라도 PR 하나로 묶는다. 조건은 예상 변경이 합쳐서 100줄(추가+삭제) 이하이고 화면 모양 변경이 없는 것이다. 탐색 agent가 묶을 후보를 표시하고 메인 agent가 정한다.
- 더 크면 상위 이슈에 영역별 계획을 코멘트로 남기고 영역마다 작성 agent와 PR을 만든다. PR에는 `Part of #N`을 쓰고, 이슈는 메인 agent가 닫는다.
- 작성 agent는 동시에 3개까지.
- 사용자 동작이 여러 파트에 걸쳐 바뀌면 `CHANGELOG.md` 항목은 마지막 파트 하나에만 넣는다. 병렬 PR이 같은 절을 고치면 충돌해 rebase와 재리뷰가 생긴다.
- 캡처에 다른 파트의 동작(실제 트래픽 등)이 필요하면 그 파트를 선행으로 둔다.
- 단순 이동 리팩터링은 탐색 agent 하나가 전체 분할 계획만 만든다.

## AI와 모델 선택

메인 agent가 작업 시작 시 사용 가능한 AI를 확인하고, 각 AI 안에서 역할에 맞는 등급의 모델을 고른다.

1. **사용 가능 확인**: `command -v claude codex agy gemini`로 설치를 보고, 모델 목록과 한도를 확인한다(`agy models`, `codex exec -m`의 기본값과 설정, Agent 도구의 `model` 선택지, `gemini -m`). 한도 오류(429, usage limit)가 최근에 났던 AI는 제외한다. 남은 한도는 아래 명령으로 본다. 모델을 호출하지 않아 토큰을 쓰지 않는다.
   - Claude: `claude -p /usage`
   - agy: `agy -p /usage --output-format json --print-timeout 20s`
   - Codex: `codex app-server`에 `initialize`, `initialized`, `account/rateLimits/read`를 차례로 보낸다. `{ printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"probe","version":"0"}}}' '{"jsonrpc":"2.0","method":"initialized"}' '{"jsonrpc":"2.0","id":2,"method":"account/rateLimits/read","params":{}}'; sleep 4; } | timeout 15 codex app-server | grep '"id":2'`
2. **역할별 등급**: 각 AI의 모델 목록에서 아래 등급에 해당하는 모델이나 effort를 고른다.

| 역할 | 등급 | 높이는 경우 |
|---|---|---|
| 탐색 | 중간 | 목록·줄 수만 뽑으면 가벼운 등급 |
| 작성 | 중간 | 분할 경계·설계 판단이 필요하면 강한 등급 |
| 첫 리뷰 | 중간 | 프록시 전달 경로, TLS, CA 키, 동시성을 건드리면 강한 등급 |
| 재리뷰 | 가벼움 | 수정 커밋만 본다 |
| 캡처 | 가벼움 | — |

3. **AI 배정**: 비용이 큰 작성은 외부 AI(Codex, agy 등)에 우선 맡기고, 조율·리뷰는 메인 agent 쪽 AI가 맡는다.
4. **한도 대체**: 외부 AI가 한도에 걸리면 같은 워크트리의 미완성 변경을 다른 AI의 작성 agent가 이어받는다.

### 외부 AI 실행 시 주의

- 프롬프트에 "너는 이슈 조율 절차 2단계의 작성 agent이며 subagent를 띄우지 않는다"를 적는다.
- 백그라운드로 띄우고 `$!`로 받은 PID를 `while kill -0 $PID`로 기다린다(`pgrep -f`는 대기 셸 자신과 매치된다). 시간 제한 옵션도 건다.
- 수정 요청은 같은 세션을 이어 쓴다(`codex exec resume <id>`, `agy --conversation <id>`, `gemini --resume`).
- Codex는 `-s danger-full-access`로 실행한다(이 머신은 AppArmor 때문에 `workspace-write`가 실패한다). `resume`에는 `-c sandbox_mode='"danger-full-access"'`를 다시 준다.
- 결과의 토큰·시간 값은 세션 누적값일 수 있다.

## 리뷰와 머지

- 자동 머지 거부나 `main` 충돌은 리뷰 agent가 직접 고치지 않는다.
- 일반 PR의 리뷰 agent는 CI를 기다리지 않는다. [자동 머지와 필수 체크](../../../docs/development.md#자동-머지와-필수-체크)를 따른다.
- 메인 agent는 다음 agent가 끝날 때나 다음 파트를 시작하기 전에 `gh pr view <N> --json state,statusCheckRollup`으로 확인한다. 기다려야 할 다음 작업이 없을 때만 `gh pr checks <N> --watch --fail-fast`를 백그라운드로 돌린다.
- 커밋이 여러 개인 PR을 squash 머지할 때는 `gh pr merge <N> --auto --squash --subject '<type>: <English summary> (#N)'`로 제목을 커밋 규칙에 맞춘다. 생략하면 한국어 PR 제목이 커밋 제목이 된다.
- 수정 요청은 같은 작성 agent(같은 세션)에게 코멘트 링크와 고칠 내용을 보낸다.
- 재리뷰 프롬프트에는 이전 코멘트, 수정 커밋, 이전 리뷰가 통과시킨 항목을 적어 범위를 좁힌다.
- 이슈 전체가 끝나면 다음 일정 실행 또는 `workflow_dispatch`의 전체 검사가 통과한 것을 확인하고 이슈를 닫는다.

## 정리와 기록

- 머지 후 원격 브랜치는 자동으로 지워진다. `git worktree list`로 남은 로컬 워크트리와 브랜치를 정리한다.
- agent별 AI·모델, 토큰, 도구 호출 수, 소요 시간을 모은다. 끝나면 가장 큰 agent를 확인하고, 이 문서에 없는 낭비 원인이 있으면 문서를 고친다.
