# 프록시 포트와 캡처 범위

[사용자 가이드 목록](README.md) · [README](../../README.md)

## 프록시 포트

프록시는 항상 `127.0.0.1`에서만 연결을 받는다. 포트는 다음 순서로 정한다.

1. `--port <번호>` 또는 `--port=<번호>` 명령줄 인자
2. `HTTP_INSPECTOR_PORT` 환경 변수
3. 툴바에서 마지막으로 입력해 시작에 성공한 포트(`$XDG_CONFIG_HOME/http-inspector/settings`, 없으면 `~/.config/http-inspector/settings`. macOS는 `~/Library/Application Support/http-inspector/settings`)
4. 기본값 `8080`

```bash
cargo run --release -- --port 18080
HTTP_INSPECTOR_PORT=0 cargo run --release
```

앱을 열면 프록시는 중지 상태다. 툴바의 **Start**를 누르면 위 순서로 정한 포트에서 시작한다. `0`은 운영체제가 비어 있는 포트를 고르게 한다. 실제 포트는 툴바 주소에 표시된다. 다른 프로그램이 포트를 쓰고 있으면 **Start**를 누른 뒤 툴바 아래에 `Port 8080 is already in use; enter another port, or 0 for a free one.`처럼 한 줄로 안내한다. 이때 툴바의 `Port` 칸에 다른 번호를 입력하고 **Start**를 다시 누른다. 명령줄 인자와 환경 변수는 그 실행에만 적용되며 저장하지 않는다.

HTTP 요청을 확인하려면 `curl`에 프록시 주소를 지정한다.

```bash
curl --proxy http://127.0.0.1:8080 http://example.com/
```

환경 변수로 명령줄 프로그램에 프록시를 지정할 수도 있다.

```bash
http_proxy=http://127.0.0.1:8080 https_proxy=http://127.0.0.1:8080 curl http://example.com/
```

프로그램이 `NO_PROXY`를 설정하면 로컬 주소나 지정된 호스트가 프록시를 우회할 수 있다.

## 캐시 끄기

`304 Not Modified` 대신 본문을 받으려면 툴바의 **Disable cache**(**캐시 끄기**)를 켜고 페이지를 새로고침한다. 버튼 아래에 밑줄이 보이면 켜진 상태다. 다시 누르면 원래 동작으로 돌아간다. 다음 요청부터 적용되며 프록시를 중지했다가 시작해도 유지된다. 앱을 다시 열면 꺼진다.

프록시는 HTTP와 [복호화한 HTTPS](https.md)의 GET·HEAD 요청에서 `If-None-Match`와 `If-Modified-Since`를 빼고 `Cache-Control: no-cache, no-store`와 `Pragma: no-cache`를 보낸다. 클라이언트에는 `Cache-Control: no-store`로 응답한다. 인스펙터에는 클라이언트가 보낸 요청 헤더와 서버가 보낸 응답 헤더가 원본대로 남는다.

브라우저가 기존 캐시에서 바로 읽으면 요청이 프록시에 도착하지 않는다. 이때는 강력 새로고침으로 다시 요청한다.

## 검사 터미널

툴바의 **Terminal**(**터미널**)은 앱 아래쪽, 상태 바 바로 위에 터미널 패널을 열고 프록시와 CA 설정을 주입한 검사 전용 셸을 실행한다. 별도 창으로 옮겨 가지 않고 같은 화면에서 명령을 보내고 캡처 목록과 요청·응답을 확인한다. `curl`, `wget`, Python(`requests`·`httpx`·`urllib`), Go, Rust `reqwest`, Ruby, `git`, `pip`, `npm`, `gh`, `aws` CLI처럼 표준 프록시·CA 환경 변수를 따르는 프로그램은 옵션 없이 캡처된다. 그 셸과 자식 프로세스만 영향을 받으며, 루트 권한, 시스템 CA 저장소, 방화벽 규칙, `~/.bashrc`·`~/.zshrc`는 바꾸지 않는다.

- **셸:** `$SHELL`이 절대 경로면 그 셸을, 아니면 `/bin/sh`를 홈 디렉터리에서 실행한다. `TERM`은 `xterm-256color`다. 패널 머리줄 왼쪽에 셸 이름이 보인다. 프록시가 멈춰 있으면 **Terminal**은 비활성이다.
- **입력:** 패널을 클릭하면 키 입력이 셸로 간다. Ctrl+C는 실행 중인 명령을 중단하고, Tab·방향키·Esc·Ctrl+D 같은 키도 앱 단축키 대신 셸이 받는다. Ctrl+V는 클립보드 내용을 붙여 넣는다. 다른 곳을 클릭하면 키 입력이 앱으로 돌아온다. 마우스 휠로 지나간 출력(최대 5,000줄)을 본다.
- **크기와 표시:** 패널 위쪽 경계선을 끌어 높이를 바꾸면 셸의 행·열 수도 함께 바뀌어 `stty size`, `less`, `vim`이 새 크기를 쓴다. 요청 목록과 상세 패널에는 최소 높이를 남긴다. **Terminal**을 다시 누르면 패널을 숨기고, 셸은 계속 실행된다. 다시 누르면 같은 셸이 그대로 보인다.
- **변수:** `HTTP_PROXY`·`HTTPS_PROXY`·`ALL_PROXY`와 소문자 변수를 프록시 주소로 정하고, `NO_PROXY`·`no_proxy`를 지워 `localhost`의 테스트 서버도 캡처한다. 프록시 자신의 주소로 가는 요청은 프록시가 루프로 막는다. `HTTP_INSPECTOR_PROXY`에는 프록시 주소가 들어 있다.
- **HTTPS 복호화가 켜졌을 때:** 시스템 루트 CA 묶음 뒤에 로컬 공개 인증서 `root-ca.pem`을 덧붙인 `combined-ca.pem`을 만들어 `SSL_CERT_FILE`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`, `GIT_SSL_CAINFO`, `AWS_CA_BUNDLE`, `DENO_CERT`에 지정하고, `NODE_EXTRA_CA_CERTS`에는 `root-ca.pem`을 지정한다. 시스템 루트를 유지하므로 프록시를 거치지 않는 HTTPS도 인증서 검사를 통과한다. 시스템 묶음을 찾지 못하면 로컬 CA만 담는다.
- **정리:** 묶음은 `$XDG_RUNTIME_DIR`(없으면 시스템 임시 디렉터리) 아래 현재 사용자 전용 `0700` 디렉터리에 `0600` 파일로 만든다. `exit`로 셸을 끝내면 패널이 닫히고 묶음을 지운다. 앱을 끝내면 셸과 그 안에서 실행 중인 명령에 hang-up 신호를 보내 끝내고 묶음을 지운다. CA 개인키 파일(`ca-identity.pem`)은 열지 않고 CA를 새로 만들지도 않는다. 공개 인증서 `root-ca.pem`이 없거나 셸을 시작하지 못하면 툴바 아래에 이유를 한 줄로 보인다.
- **주소가 바뀌면:** 이미 실행 중인 셸의 변수는 바뀌지 않는다. 프록시를 멈추면 패널 머리줄에 **Proxy stopped**(**프록시 중지됨**)가, 다른 포트나 HTTPS 설정으로 다시 시작하면 **Proxy changed**(**프록시 변경됨**)가 보인다. 머리줄의 **Restart**(**다시 시작**)는 지금 셸을 끝내고 현재 프록시로 새 셸을 연다.

프록시 변수를 무시하는 프로그램의 요청은 캡처되지 않는다. Go의 `net/http`는 `localhost`·`127.0.0.1` 요청에 프록시를 쓰지 않는다. 다른 터미널 프로그램에서는 명령줄의 `http-proxy shell`로 같은 셸을, `http-proxy exec -- <명령>`으로 명령 하나를 실행한다. [명령줄 인터페이스](../cli.md#http-proxy-shell)

다음은 터미널 패널에서 옵션 없는 `curl`로 로컬 테스트 서버에 요청을 보낸 실제 화면이다. 요청은 위쪽 목록에 `GET /a.json` 행으로 기록됐고, 오른쪽 상세 패널에 요청·응답 헤더가 보인다.

![터미널 패널에서 실행한 curl 요청이 앱 목록에 기록된 화면](../screenshots/inspection-terminal/terminal.png)

## 캡처 범위

앱은 클라이언트가 이 프록시로 보낸 HTTP 통신만 기록한다. 컴퓨터의 모든 트래픽을 수집하지 않는다.

- HTTP는 메서드, URL, 헤더와 본문을 기록한다.
- **Decrypt HTTPS**를 끄면 HTTPS는 `Tunnel` 행으로 기록한다. 이 행에는 호스트, 포트, 전송 바이트 수와 연결 시간만 있다. URL 경로, 헤더와 본문은 암호화된 채 전달한다.
- **Decrypt HTTPS**를 켜고 클라이언트가 앱 CA를 신뢰하면 연결 안의 HTTP/1.1 요청과 HTTP/2 스트림을 하나씩 기록한다.

다음 트래픽은 기록되지 않는다.

- 프록시 설정을 무시하거나 직접 연결하는 프로그램의 통신
- `NO_PROXY`나 프록시 우회 목록에 포함된 호스트. 이 목록에는 흔히 `localhost`가 들어 있다.
- UDP를 사용하는 HTTP/3(QUIC). 브라우저는 첫 방문 뒤 HTTP/3으로 전환할 수 있다.
- 이 프록시를 거치지 않고 VPN이나 다른 프록시로 직접 보낸 통신

**Browser**로 연 검사 브라우저는 QUIC을 끈다. 프록시 변수를 따르지 않는 프로그램은 **Open Terminal**로 연 셸에서도 캡처되지 않는다. 직접 실행하는 Chrome에는 [HTTPS 복호화와 검사 브라우저](https.md#직접-실행한-chrome에서-http3-막기)의 예처럼 `--disable-quic`을 추가한다.
