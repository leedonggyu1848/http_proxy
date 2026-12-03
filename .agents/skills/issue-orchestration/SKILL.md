---
name: issue-orchestration
description: "이슈 해결을 맡은 메인 agent가 탐색·작성·캡처·리뷰 agent를 조율하는 절차. 단계, 역할별 지시 템플릿, 브리프 전달, PR 분할, 동시 실행 수, 사용할 AI와 역할별 모델 선택, 재리뷰 범위, 정리를 정한다. 이슈 해결 요청을 받았을 때 사용한다."
---

# 이슈 조율

메인 agent는 직접 코드를 쓰지 않고 subagent를 조율한다. 컨텍스트를 작게 유지하고, 큰 컨텍스트로 도는 턴을 줄인다.

## 단계

역할별 지시는 [templates/](templates/)의 파일을 scratchpad에 복사해 이슈별 값(이슈 번호, 파트, 결정 사항)만 채워 경로로 넘긴다. 템플릿은 AGENTS.md에 없는 역할별 규칙을 담는다.

1. **탐색**: [explore.md](templates/explore.md)로 탐색 agent를 띄운다. 파일을 써야 하므로 쓰기 가능한 타입으로 띄운다. 작성용 브리프 `brief-<N>-<part>.md`와 리뷰용 요약 `review-<N>-<part>.md`를 받는다.
2. **작성**: 파트마다 [writer.md](templates/writer.md)로 작성 agent 하나를 띄운다. 브랜치·워크트리 생성부터 구현, 검증, PR 생성까지 맡긴다. 화면 모양이 바뀌는 파트는 커밋까지 마치고 멈춘다.
3. **캡처**(화면 모양 변경 시): [capture.md](templates/capture.md)로 캡처 agent를 새로 띄운다. 돌려받은 시트 경로와 점검 결과를 같은 작성 agent에게 보내 PR을 만들게 한다. 위반이 나오면 작성 agent가 고치고 캡처 agent를 새로 띄워 다시 찍는다.
4. **리뷰**: PR이 생기면 [reviewer.md](templates/reviewer.md)로 리뷰 agent를 새로 띄운다. 문제가 없으면 리뷰 agent가 자동 머지를 걸고 CI를 기다리지 않고 끝낸다.
5. **수정**: 코멘트가 남으면 같은 작성 agent(같은 세션)에게 코멘트 링크와 고칠 내용을 보낸다.
6. **반복**: PR이 머지될 때까지 4~5단계를 반복한다. 재리뷰는 매번 새 리뷰 agent가 맡고, 이전 코멘트와 수정 커밋만 본다.

코드를 옮기기만 하는 리팩터링(파일 분할, 테스트 분리)은 작성·리뷰 agent 지시에 `.agents/skills/move-only-refactor/SKILL.md`를 추가한다.

## 브리프 전달

- 탐색 agent에게는 부모 대화를 물려주지 않는다. 응답은 경로와 10줄 이하 요약, 결정할 쟁점만 받는다.
- 메인 agent는 요약만 보고 결정하고, 결정 사항만 템플릿에 채운다. 브리프는 경로로 넘기고 다시 쓰지 않는다.
- 리뷰 agent에게는 리뷰용 요약만 넘긴다. 코드 발췌는 diff로 보므로 작성용 브리프를 넘기지 않는다.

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

1. **사용 가능 확인**: `command -v claude codex agy gemini`로 설치를 보고, 모델 목록과 한도를 확인한다(`agy models`, `codex exec -m`의 기본값과 설정, Agent 도구의 `model` 선택지, `gemini -m`). 한도 오류(429, usage limit)가 최근에 났던 AI는 제외한다.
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

- 백그라운드로 띄우고 `$!`로 받은 PID를 `while kill -0 $PID`로 기다린다(`pgrep -f`는 대기 셸 자신과 매치된다). 시간 제한 옵션도 건다.
- 수정 요청은 같은 세션을 이어 쓴다(`codex exec resume <id>`, `agy --conversation <id>`, `gemini --resume`).
- Codex는 `-s danger-full-access`로 실행한다(이 머신은 AppArmor 때문에 `workspace-write`가 실패한다). `resume`에는 `-c sandbox_mode='"danger-full-access"'`를 다시 준다.
- 결과의 토큰·시간 값은 세션 누적값일 수 있다.

## 리뷰와 머지

- 머지는 GitHub가 한다. `main` ruleset의 필수 체크 `pr-gate`가 통과하면 자동 머지가 실행된다.
- 메인 agent는 다음 agent가 끝날 때나 다음 파트를 시작하기 전에 `gh pr view <N> --json state,statusCheckRollup`으로 확인한다. CI가 실패하면 실패한 job과 로그 링크를 같은 작성 agent에게 보낸다. 기다려야 할 다음 작업이 없을 때만 `gh pr checks <N> --watch --fail-fast`를 백그라운드로 돌린다.
- 이슈 전체가 끝나면 다음 일정 실행 또는 `workflow_dispatch`의 전체 검사가 통과한 것을 확인하고 이슈를 닫는다.

## 정리와 기록

- 머지 후 `scripts/agent/cleanup-merged.sh`로 로컬 워크트리와 브랜치를 정리한다. 원격 브랜치는 GitHub가 지운다.
- agent별 AI·모델, 토큰, 도구 호출 수, 소요 시간을 모은다. 끝나면 가장 큰 agent를 확인하고, 이 문서에 없는 낭비 원인이 있으면 문서를 고친다.
