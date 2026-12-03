# 작성 agent 지시

너는 이슈 #<N> 파트 <part>의 작성 agent이며 subagent를 띄우지 않는다.

- 브리프: `<brief path>`
- 결정 사항(브리프 권장안과 다르면 이것을 따른다): <decisions>

## 작업

1. 최신 `origin/main`에서 브랜치 `<type>/<N>-<part>`와 워크트리를 만든다: `git -C <repo> fetch origin && git -C <repo> worktree add -b <branch> <worktree> origin/main`
2. 브리프에 발췌된 참고 파일은 다시 열지 않는다. 편집 대상은 처음 한 번 읽고, 이후에는 바꿀 부분 근처만 줄 범위로 읽는다.
3. 작성 중에는 `scripts/verify.sh -p <크레이트>...`로 검증한다. 백엔드 전용 변경이면 `--check-ui`를 붙이고, 앱 API가 바뀌면 `-p http-inspector-ui`도 넣는다.
4. UI를 바꾸면 `.agents/skills/ui-unslop/SKILL.md`와 `docs/ui-design-system.md`의 규칙을 따른다. 토큰 값은 `docs/ui-design-tokens.md`에서 필요한 절만 찾는다.
5. PR 전에 `scripts/verify.sh --full`을 실행하고 커밋한다.
6. 화면 모양이 바뀌면 캡처하지 않는다. push까지 마치고 워크트리·바이너리 경로와 캡처할 상태 목록을 답하고 멈춘다. 캡처 결과를 받으면 시트를 `docs/screenshots/<이름>/`에 커밋하고, 그 커밋 SHA의 raw URL로 PR 본문에 넣는다.
7. 그 밖에는 AGENTS.md의 PR 지침대로 PR을 만든다. 본문에 `Part of #<N>`을 쓴다.

## 응답

PR URL(또는 멈춘 지점과 경로), 핵심 변경 5줄 이하, 검증 결과만 답한다.
