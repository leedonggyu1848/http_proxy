---
name: ui-driver
description: "HTTP Inspector 데스크톱 앱을 Xvfb 가상 디스플레이에 띄우고 AT-SPI 접근성 트리로 위젯 이름을 찾아 클릭·입력·키 입력하고 화면 상태를 텍스트로 읽는다. 사용자 화면과 마우스를 쓰지 않고 실제 앱에서 변경이 동작하는지 확인할 때, 화면에 보이는 문구·선택 상태·본문 텍스트를 확인할 때 사용한다."
---

# 앱 화면 조작(AT-SPI 드라이버)

`scripts/ui-driver.py`는 앱을 Xvfb가 직접 고른 빈 X 디스플레이 번호(`-displayfd`)에 띄우고, 앱이 AccessKit으로 내보내는 AT-SPI 트리에서 위젯을 이름으로 찾는다. 사용자의 `DISPLAY`, 마우스, CA, 설정은 쓰지 않는다. 앱은 임시 `XDG_DATA_HOME`·`XDG_CONFIG_HOME`·`XDG_CACHE_HOME`·`XDG_STATE_HOME`과 비어 있는 프록시 포트로 실행된다.

## 무엇으로 확인할지

1. **데이터**(요청·응답 헤더, 본문, 상태, 타이밍 값)는 먼저 명령줄 `--json`으로 확인한다([http-inspector-cli](../http-inspector-cli/SKILL.md)). 화면을 거치지 않아 가장 정확하고 싸다.
2. **화면 상태**(어느 탭이 선택됐는지, 목록에 보이는 행, 상태 바 문구, 본문 뷰어에 보이는 텍스트)는 `tree` 출력으로 확인한다.
3. **스크린샷**(`shot`)은 색·배치·잘림처럼 육안 확인이 꼭 필요할 때만 찍는다. 여러 장이면 `sheet`로 합쳐 합성 시트만 연다.

## 준비

시스템 패키지 `xvfb`, `python3-gi`, `gir1.2-atspi-2.0`이 필요하다. `key`는 `xdotool`, `shot`은 `ffmpeg`이 필요하다. 접근성 버스(`org.a11y.Bus`)가 세션 D-Bus에 있어야 한다.

```bash
cargo build                                        # target/debug/http-proxy
python3 scripts/ui-driver.py start                 # {"display": ":N", "proxy": "127.0.0.1:PORT", ...}
```

`start`는 앱이 AT-SPI 데스크톱에 나타날 때까지 기다린 뒤(기본 60초, `--timeout`) 한 줄 JSON을 출력한다. `.proxy`가 앱 프록시 주소다. `--binary`로 다른 바이너리(예: `target/release/http-proxy`), `--size 1400x900`으로 화면 크기, `--port`로 프록시 포트를 지정한다. 세션 정보는 상태 디렉터리(기본 `$TMPDIR/http-inspector-ui-driver-<uid>`, `--state-dir`로 변경)의 `session.json`에 남아 이후 명령이 같은 앱을 찾는다.

## 명령

```bash
curl -s -x http://127.0.0.1:PORT http://127.0.0.1:18765/a.json   # 테스트 트래픽

python3 scripts/ui-driver.py tree                       # 역할 "이름" value=… [상태], 텍스트는 | 줄
python3 scripts/ui-driver.py tree --json                # 중첩 JSON: role, name, value, text, states, actions, children
python3 scripts/ui-driver.py click "a.json · 200"       # 이름 부분 일치(대소문자 무시)
python3 scripts/ui-driver.py click Body --role "page tab"
python3 scripts/ui-driver.py click Raw --exact --role "toggle button"
python3 scripts/ui-driver.py type "Filter requests" "status:404"   # 입력란 내용을 바꾼다
python3 scripts/ui-driver.py key ctrl+f Escape           # xdotool 키 이름, 가상 디스플레이에만 보낸다
python3 scripts/ui-driver.py shot /tmp/…/screen.png      # 필요할 때만
python3 scripts/ui-driver.py sheet /tmp/…/sheet.png /tmp/…/a.png /tmp/…/b.png --cols 2   # 여러 장을 한 장으로
python3 scripts/ui-driver.py stop                        # 앱·Xvfb 종료, 임시 디렉터리 삭제
```

- 이름이 여러 위젯과 맞으면 후보 목록과 함께 실패한다. `--exact`, `--role`, `--nth N`(0부터)으로 좁힌다.
- 맞는 위젯이 없으면 비슷한 이름을 보여 주고 실패한다. `tree`로 이름을 확인한다.
- 기본 `tree`는 이름 없는 레이아웃 컨테이너를 숨긴다. 모두 보려면 `--all`을 붙인다.
- 상태 표기: `selected`(탭·행 선택), `checked`·`pressed`(토글), `expanded`, `focused`, `editable`, `read-only`, `disabled`.

## 앱 화면이 내보내는 이름

| 화면 | 역할 | 이름·텍스트 |
| --- | --- | --- |
| 요청 행 | `list item` | `GET http://… · 200 OK (success)` |
| 툴바·목록·상세 탭 | `page tab list` 안의 `page tab` | `View`, `Request outcome`, `Request details`, `Map view` |
| 본문 뷰어(Pretty·Raw) | `entry` [read-only] | `Request body`·`Response body`, 본문은 `| ` 줄 |
| Headers 행 | `tree item` | `content-type: application/json` |
| Timing 행 | `label` | `Wait (TTFB): 0.8 ms` |
| 창·열 크기 조절 | `separator` | `Resize panes`, `Resize Path column` |

이름은 앱 언어를 따른다(한국어면 `응답 본문`, `창 크기 조절`). 이름이 없거나 텍스트를 읽을 수 없는 위젯을 찾으면 앱의 접근성 이름을 보강하는 것이 우선이다. 화면 읽기 프로그램 사용자도 같은 트리를 쓴다.

## 규칙

- 사용자 `DISPLAY`나 실제 마우스를 쓰는 도구(`xdotool mousemove`, 사용자 화면 캡처)를 쓰지 않는다.
- 고정 대기(`sleep`) 대신 `tree`를 다시 읽어 상태를 확인한다. 클릭 뒤 화면은 다음 프레임에 바뀐다.
- 작업이 끝나면 `stop`으로 정리한다. 격리한 데이터 디렉터리의 CA 파일은 열거나 출력하지 않는다.
- 캡처나 PR 본문에는 테스트 트래픽만 쓴다.
