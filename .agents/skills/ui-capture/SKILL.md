---
name: ui-capture
description: "Xvfb에서 앱을 실행해 화면 상태별로 캡처하고 합성 시트와 ui-unslop 점검 결과를 돌려주는 절차. 화면 모양이 바뀐 PR의 캡처 agent(이슈 조율 절차 3단계)가 사용한다."
---

# UI 캡처

캡처는 색, 배치, 잘림을 육안으로 점검하는 데만 쓴다. 표시 내용은 테스트로 확인한다([UI 렌더 테스트](../../../docs/code-quality.md#ui-렌더-테스트)).

## 입력

메인 agent는 캡처 agent에게 아래 항목을 전달한다.

- 작성 agent의 워크트리 경로와 빌드한 앱 바이너리의 절대 경로
- 전후 비교가 필요한 경우 최신 `main`에서 빌드한 바이너리 경로
- 찍을 상태 이름, 테스트 요청과 응답, 누를 위젯과 입력 순서
- 탐색 브리프에 적힌 `S`·`D` 규칙 번호

## 실행과 캡처

1. [ui-unslop의 PR 전 점검 절차](../ui-unslop/SKILL.md#pr-전-점검-절차)와 [UI 디자인 시스템의 프로젝트 점검 항목](../../../docs/ui-design-system.md#프로젝트-점검-항목)을 읽는다.
2. Linux에서 Xvfb, `xauth`, `xdotool`, ImageMagick의 `import`와 `montage`를 준비한다. HTTP 요청이 필요한 상태에는 BusyBox의 `httpd`를 쓸 수 있다.
3. 빈 루프백 포트 두 개를 고른다. 아래 예에서 첫 포트는 앱 프록시, 둘째 포트는 테스트 서버에 쓴다. 바이너리 경로와 포트를 실제 값으로 바꾼 뒤 가상 디스플레이에서 Bash를 연다.

   ```bash
   capture_dir=$(mktemp -d)
   export capture_dir
   export app_binary=/absolute/path/to/target/debug/http-proxy
   export proxy_port=18081 origin_port=18080
   xvfb-run -a -s '-screen 0 1400x900x24' bash --noprofile --norc
   ```

4. 가상 디스플레이의 셸에서 앱과 테스트 서버를 실행한다. 외부 입력에는 테스트용 값만 쓴다.

   ```bash
   unset WAYLAND_DISPLAY
   export XDG_DATA_HOME="$capture_dir/data" XDG_CONFIG_HOME="$capture_dir/config"
   export XDG_CACHE_HOME="$capture_dir/cache" XDG_STATE_HOME="$capture_dir/state"
   mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$capture_dir/origin"
   cd "$capture_dir"
   printf '%s\n' '{"fixture":true}' > origin/known.json
   busybox httpd -f -p "127.0.0.1:$origin_port" -h "$capture_dir/origin" &
   origin_pid=$!
   "$app_binary" --port "$proxy_port" > app.log 2>&1 &
   app_pid=$!
   trap 'kill "$app_pid" "$origin_pid" 2>/dev/null || true; wait "$app_pid" "$origin_pid" 2>/dev/null || true' EXIT
   ```

5. 앱 창을 찾고 중지 상태를 먼저 캡처한다. 캡처에서 툴바 오른쪽 **Start** 위치를 확인한 뒤 버튼을 누르고 테스트 요청을 보낸다. 입력과 캡처는 같은 가상 디스플레이 셸에서 실행한다.

   ```bash
   window=$(timeout 30s xdotool search --sync --onlyvisible --pid "$app_pid" | head -n 1)
   import -window "$window" "$capture_dir/state-00-stopped.png"
   xdotool mousemove --window "$window" <x> <y> click 1
   curl --fail --retry-connrefused --retry 10 --retry-delay 1 --noproxy '' --proxy "http://127.0.0.1:$proxy_port" \
     "http://127.0.0.1:$origin_port/known.json"
   import -window "$window" "$capture_dir/state-requests.png"
   ```

   `<x>`와 `<y>`에는 중지 상태 캡처에서 확인한 **Start** 버튼의 창 기준 좌표를 넣는다. 버튼은 창 오른쪽 끝에서 약 60px, 위에서 약 20px에 있다. 다른 상태도 `xdotool mousemove --window "$window" <x> <y> click 1` 또는 `xdotool key <key>`로 조작한다. 상태마다 파일 이름을 바꿔 캡처한다.

6. `montage "$capture_dir"/state-*.png -tile 2x -geometry +8+8 "$capture_dir/states.png"`로 시트를 만든다. 상태 시트와 전후 비교 시트를 합해 최대 두 장을 연다. 점검을 마치면 `exit`로 앱, 테스트 서버와 가상 디스플레이를 닫는다.
7. 시트에 테스트용 값만 들어 있는지 확인한다. PR에 넣을 시트를 보관한 뒤 임시 디렉터리를 정리한다.

## 결과

- 합성 시트 경로와 시트에 든 상태 이름
- 설명 문장 수와 각 문장의 S1 예외 근거
- 점검 질문별 결과와 위반한 규칙 번호 및 위치
- 다시 찍을 때 실행할 입력 및 캡처 명령
