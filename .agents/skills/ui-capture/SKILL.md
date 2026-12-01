---
name: ui-capture
description: "화면 모양이 바뀐 PR에 넣을 캡처를 작성 agent 밖의 일회성 캡처 agent가 만드는 절차. ui-driver로 앱을 가상 디스플레이에 띄워 찍고 sheet로 합친 뒤 시트만 열어 ui-unslop 점검 결과를 돌려준다. 이슈 해결 지침의 캡처 단계에서 사용한다."
---

# UI 캡처

캡처는 코드와 무관한 반복 작업이다. 작성 agent가 직접 하면 이미 커진 컨텍스트로 수십 턴을 돌고 스크린샷이 컨텍스트에 쌓인다. 그래서 캡처는 새 캡처 agent가 맡고, 작성 agent는 시트 경로와 점검 결과만 받는다.

## 언제 찍나

- 화면 모양이 바뀔 때만 찍는다. 새 위젯, 배치, 스타일 토큰, 화면 문구가 바뀐 경우다.
- `crates/http-inspector-ui/src`의 로직이나 뷰모델만 바뀌었으면 찍지 않는다. 무엇을 보여 줄지는 단위 테스트가, 화면에 그려지는 글자와 값은 `egui_kittest` 렌더 테스트가 확인한다.
- 캡처는 기능을 확인하는 수단이 아니다. 바이트 일치, 상태 구분, 문구 표시 여부는 테스트나 `ui-driver.py tree`로 확인하고, 캡처는 S·D 규칙의 육안 점검과 PR 설명에만 쓴다.

## 입력

메인 agent는 캡처 agent에게 아래만 전달한다. 코드 설명이나 diff는 넘기지 않는다.

- 워크트리 경로와 바뀐 앱 바이너리 경로. 작성 agent가 빌드한 `target/debug/http-proxy`를 재사용한다.
- 전/후 비교가 필요하면 기준 바이너리 경로. 메인 저장소의 `target/debug/http-proxy`가 최신 `main`과 다르면 기준 비교를 생략하고 그 사실을 결과에 적는다.
- 찍을 상태 목록. 상태마다 이름, 보낼 테스트 요청(로컬 테스트 서버 경로와 응답), 누를 위젯의 접근성 이름 순서를 적는다.
- 점검할 `S`·`D` 규칙 번호. 탐색 브리프의 UI 규칙 목록을 그대로 쓴다.

## 절차

1. `.agents/skills/ui-driver/SKILL.md`, `.agents/skills/ui-unslop/SKILL.md`의 "PR 전 점검 절차", `docs/ui-design-system.md`의 "프로젝트 점검 항목"만 읽는다. 토큰·컴포넌트 절은 값 대조가 필요할 때만 `rg -n`으로 찾는다.
2. 테스트 서버는 스크래치 디렉터리에 둔 작은 `http.server` 스크립트로 `127.0.0.1`에서 띄운다. 응답에는 테스트용 값만 쓴다.
3. 실행부터 합성까지 한 번의 셸 호출로 끝낸다. 위젯은 좌표가 아니라 접근성 이름으로 누른다.

   ```bash
   D=scripts/ui-driver.py
   proxy=$(python3 $D start --binary target/debug/http-proxy | python3 -c 'import json,sys; print(json.load(sys.stdin)["proxy"])')
   curl -s -x "http://$proxy" http://127.0.0.1:18080/known.bin -o /dev/null
   python3 $D click "known.bin" && python3 $D click Body --role "page tab"
   python3 $D shot "$S/cap/new-known.png"
   # 상태마다 click·shot
   python3 $D sheet "$S/cap/states.png" "$S"/cap/new-*.png --cols 2
   python3 $D stop
   ```

4. 합성 시트만 연다. 시트는 최대 두 장(상태 시트, 전/후 비교 시트)이다. 개별 PNG는 열지 않는다.
5. 원하는 화면이 아니면 `tree`로 위젯 이름과 선택 상태를 확인해 해당 상태만 다시 찍고 시트를 다시 만든다. 다시 연 시트도 한 장으로 센다.
6. 시트로 ui-unslop 점검 절차 3·4단계와 프로젝트 점검 항목에 답한다.
7. 끝나면 `ui-driver.py stop`과 테스트 서버 종료로 정리한다.

## 결과

캡처 agent는 아래만 돌려주고 끝낸다. 화면을 길게 묘사하지 않는다.

- 합성 시트 경로와 시트에 든 상태 이름
- 설명 문장 수와 문장마다 S1 예외 근거
- 점검 질문별 결과. 위반은 규칙 번호와 화면 위치를 적는다.
- 다시 찍을 때 쓸 명령(테스트 서버 실행과 `click`·`shot` 줄)

위반이 있으면 작성 agent가 고친 뒤 메인 agent가 새 캡처 agent로 다시 찍는다.
