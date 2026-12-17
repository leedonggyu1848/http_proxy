# HTTP Inspector

HTTP Inspector는 로컬 HTTP 프록시를 거치는 요청과 응답을 기록하는 Linux와 macOS 데스크톱 앱이다. HTTPS 복호화를 켜면 URL, 헤더와 본문도 확인할 수 있다.

![로컬 테스트 서버로 보낸 요청과 502 응답의 Headers 탭을 보여 주는 어두운 테마 화면](docs/screenshots/workbench-dark.png)

## 주요 기능

- **요청 검사.** HTTP/1.1 요청을 스트리밍으로 전달하면서 URL, 헤더, 본문과 응답 시간을 기록한다. 바이너리 본문은 Hex로 받은 원본을 64MiB까지 끝까지 볼 수 있다. 목록 검색은 압축을 푼 텍스트 본문의 앞 8KiB까지 찾는다. [요청 검색](docs/guide/search.md) · [본문 보기](docs/guide/body-view.md)
- **HTTPS 복호화.** 기본값은 `CONNECT` 터널이다. 복호화를 켜면 Firefox, Chrome 또는 Chromium 검사 창이나 로컬 CA를 신뢰하는 다른 클라이언트의 HTTP/1.1·HTTP/2 요청을 읽는다. 클라이언트와 업스트림 서버 각각 ALPN으로 `h2` 또는 `http/1.1`을 협상하며, 두 쪽 버전이 달라도 전달한다. 앱은 업스트림 서버 인증서와 호스트 이름을 검증한다. [HTTPS 복호화와 검사 브라우저](docs/guide/https.md)
- **요청 재현.** 기록한 요청을 수정해 다시 보내고 원본과 비교하거나, 셸에서 실행할 `curl` 명령으로 복사한다. [요청 재전송](docs/guide/resend.md) · [cURL 명령으로 복사](docs/guide/copy-as-curl.md)
- **URL 맵.** **Map**에서 호스트와 경로별로 요청을 묶는다. 메서드별 요청·응답 구조와 도메인 간 호출 관계를 확인하고 텍스트, JSON, Mermaid 또는 Graphviz DOT로 저장한다. [URL 맵과 관계 그래프](docs/guide/url-map.md)
- **저장.** 앱 창은 PNG로, 세션 전체 로그는 텍스트로, 목록 기록은 HAR 1.2로 저장한다. 본문은 개별 또는 일괄 저장할 수 있고, 같은 파일의 `206 Partial Content` 응답은 위치 순서로 합칠 수 있다. [로그와 본문 저장](docs/guide/logs.md) · [HAR 내보내기](docs/guide/har.md)
- **형식별 자동 저장.** JPEG, HTML, PDF 등 원하는 형식을 체크하면 프록시가 받은 파일을 저장한다. HLS와 DASH를 함께 선택하면 재생한 영상이나 라이브 방송도 MP4로 저장할 수 있다. [파일과 영상 자동 저장](docs/guide/playback.md)
- **HLS 다운로드.** 캡처한 재생목록에서 화질을 선택하고 **MP4 다운로드**를 누르면 TS 조각을 순서대로 합쳐 MP4로 저장한다. TS 변환에는 앱의 실행 경로(`PATH`)에 FFmpeg가 필요하다. [HLS 다운로드](docs/guide/hls.md) · [CLI 사용법](docs/cli.md#http-proxy-records-hls)
- **DASH 다운로드.** 캡처한 정적 VOD MPEG-DASH 매니페스트(`.mpd`)에서 비디오와 오디오 표현을 선택하고 **MP4 다운로드**를 누르면 fMP4·MPEG-TS 조각을 받아 로컬 MP4로 합친다. 변환에는 앱의 실행 경로(`PATH`)에 FFmpeg가 필요하며, HTTPS 매니페스트에서는 일회성 `Cookie`·`Authorization`을 직접 입력할 수 있다. [DASH 다운로드](docs/guide/dash.md)

## 설치

### 빠른 설치(스크립트)

Linux x86_64와 macOS(Apple Silicon·Intel)에서는 설치 스크립트로 최신 정식 릴리스를 내려받아 SHA-256 체크섬을 확인한 뒤 `~/.local/bin/http-proxy`에 설치할 수 있다. `sudo`를 쓰지 않으며 셸 설정 파일도 자동으로 수정하지 않는다.

```bash
curl -fsSL https://raw.githubusercontent.com/leedonggyu1848/http_proxy/main/install.sh | sh
```

파이프로 바로 실행하기 전에 스크립트를 내려받아 내용을 먼저 확인할 수 있다.

```bash
curl -fsSLO https://raw.githubusercontent.com/leedonggyu1848/http_proxy/main/install.sh
less install.sh
sh install.sh
```

같은 명령을 다시 실행하면 최신 버전으로 업데이트한다. 이미 같은 버전이 설치돼 있으면 아무것도 바꾸지 않고 종료한다.

```bash
# CLI 전용 판 설치
curl -fsSL https://raw.githubusercontent.com/leedonggyu1848/http_proxy/main/install.sh | sh -s -- --cli

# 특정 릴리스 태그 고정 설치
curl -fsSL https://raw.githubusercontent.com/leedonggyu1848/http_proxy/main/install.sh | sh -s -- --version v0.1.0

# main 개발 빌드(검증되지 않은 사전 배포) 설치·업데이트
curl -fsSL https://raw.githubusercontent.com/leedonggyu1848/http_proxy/main/install.sh | sh -s -- --nightly

# 설치 경로 변경 (HTTP_INSPECTOR_INSTALL_DIR 환경 변수로도 지정 가능)
curl -fsSL https://raw.githubusercontent.com/leedonggyu1848/http_proxy/main/install.sh | sh -s -- --prefix "$HOME/bin"

# 제거
curl -fsSL https://raw.githubusercontent.com/leedonggyu1848/http_proxy/main/install.sh | sh -s -- --uninstall
```

- `--uninstall`은 설치한 실행 파일과 설치 메타데이터만 지운다. 사용자 데이터 폴더의 CA·설정과 브라우저에 등록한 CA는 남기므로, 등록한 CA는 제거 전에 앱의 **Remove CA**로 지운다.
- macOS 바이너리는 서명·공증하지 않는다. `--remove-quarantine` 옵션을 주면 설치한 실행 파일 하나의 `com.apple.quarantine` 속성만 제거한다.
- `.deb` 패키지로 `/usr/bin/http-proxy`가 이미 설치돼 있으면 스크립트가 이를 덮어쓰지 않고 안내만 한다.
- 체크섬은 다운로드 손상을 확인하며 서명이나 배포자의 신원 검증을 대신하지 않는다.

### 배포 파일로 실행

운영체제와 아키텍처에 맞는 `.tar.gz`와 해당 `.tar.gz.sha256`을 받는다. 안정 버전은 [GitHub Releases](https://github.com/leedonggyu1848/http_proxy/releases)에서, 매일 패키지 검사에 성공한 `main`의 개발 빌드는 [nightly 릴리스](https://github.com/leedonggyu1848/http_proxy/releases/tag/nightly)에서 받는다. 일정·수동 실행의 빌드는 [CI 실행 목록](https://github.com/leedonggyu1848/http_proxy/actions/workflows/ci.yml)의 **Artifacts**에서 14일 동안 받을 수 있다. GitHub에 로그인한 뒤 artifact ZIP을 풀면 배포 파일이 나온다.

| 대상 | 파일 이름의 대상 식별자 | 빌드·실행 검증 환경 |
| --- | --- | --- |
| Linux x86_64 | `x86_64-unknown-linux-gnu` | Ubuntu 24.04, X11 |
| macOS Apple Silicon | `aarch64-apple-darwin` | macOS 15 arm64 |
| macOS Intel | `x86_64-apple-darwin` | macOS 15 x86_64 |

- 데스크톱 앱과 CLI는 `http-proxy-v버전-대상.tar.gz`에 들어 있다.
- CLI 전용 파일 이름은 `http-proxy-v버전-cli-대상.tar.gz`다. 압축을 푼 디렉터리에서 `./http-proxy --help`를 실행한다. Linux에서 CLI 전용 빌드는 X11 디스플레이, OpenGL, ALSA 없이 실행할 수 있다. [명령줄 인터페이스](docs/cli.md)

개발 빌드 파일 이름에는 버전 뒤에 전체 커밋 ID가 붙는다. Linux는 glibc 2.39 이상인 Ubuntu 24.04 환경을 기준으로 제공한다. 다른 배포판과 이전 macOS의 실행은 보장하지 않는다. Linux에서 데스크톱 앱을 실행하려면 X11 디스플레이와 다음 런타임 라이브러리가 필요하다.

```bash
sudo apt-get install --yes libgl1 libegl1 libx11-6 libxkbcommon0 libxkbcommon-x11-0 libxcursor1 libxi6 libxrandr2 libasound2t64 libnss3-tools
```

**Save** 메뉴의 폴더 선택 창은 `xdg-desktop-portal`과 데스크톱 환경의 포털 백엔드, `libdbus-1-3`을 쓰고, 이들이 없으면 `zenity`로 띄운다. 둘 다 없으면 저장 폴더를 직접 입력한다. `.deb` 패키지는 세 패키지를 권장 패키지로 함께 설치한다.

Ubuntu 24.04 계열 x86_64에서는 데스크톱 앱을 `.deb` 패키지(`http-inspector_버전-1_amd64.deb`)로 설치할 수도 있다. apt가 위 런타임 라이브러리를 함께 설치하고, 애플리케이션 메뉴에 **HTTP Inspector** 항목과 아이콘을 등록한다. 실행 파일은 `/usr/bin/http-proxy`에 설치된다. 아래 파일 이름은 실제 받은 이름으로 바꾼다.

```bash
sha256sum --check http-inspector_0.1.0-1_amd64.deb.sha256
sudo apt-get install ./http-inspector_0.1.0-1_amd64.deb
# 제거
sudo apt-get remove http-inspector
```

패키지를 제거해도 사용자 데이터 폴더의 CA와 설정, 브라우저에 등록한 CA는 남는다. 등록한 CA는 제거 전에 앱의 **Remove CA**로 지운다.

tar.gz는 다운로드한 폴더에서 체크섬을 확인하고 압축을 푼다. 아래 파일 이름은 실제 받은 이름으로 바꾼다.

```bash
# Linux
sha256sum --check http-proxy-v0.1.0-x86_64-unknown-linux-gnu.tar.gz.sha256
tar -xzf http-proxy-v0.1.0-x86_64-unknown-linux-gnu.tar.gz
./http-proxy-v0.1.0-x86_64-unknown-linux-gnu/http-proxy
```

macOS에서는 `sha256sum --check` 대신 `shasum -a 256 --check`를 쓰고 해당 아키텍처 파일을 같은 방법으로 푼다. macOS 바이너리는 서명·공증하지 않는다. 실행이 차단되면 출처와 체크섬을 확인한 파일에 한해 **시스템 설정 → 개인정보 보호 및 보안 → 확인 없이 열기**로 승인한다. 이 항목을 사용할 수 없으면 압축을 푼 실행 파일 하나의 격리 속성만 제거한 뒤 터미널에서 실행한다.

```bash
xattr -d com.apple.quarantine ./http-proxy-v0.1.0-aarch64-apple-darwin/http-proxy
./http-proxy-v0.1.0-aarch64-apple-darwin/http-proxy
```

체크섬은 다운로드 손상을 확인하며 서명이나 배포자의 신원 검증을 대신하지 않는다. 배포 압축에는 실행 파일, README, 코드·폰트 라이선스와 빌드 정보만 포함한다. `.deb`에는 여기에 데스크톱 항목, 아이콘과 `CHANGELOG.md`가 더해진다. CA 개인키·설정·트래픽은 포함하지 않는다. CI는 패키지를 다시 내려받아 체크섬과 실행 권한을 확인한다. 데스크톱 앱으로 로컬 HTTP 요청을 전달하고 CLI 전용 빌드에서 `schema` 명령을 실행한다. `.deb`는 Ubuntu 24.04에 설치한 뒤 데스크톱 앱과 같은 검사를 한다. Gatekeeper 승인, 실제 사용자 화면 조작과 브라우저 CA 등록은 이 자동 검사 범위에 포함되지 않는다.

### 소스에서 빌드

먼저 [rustup](https://rustup.rs/)을 설치한다. `rustup`은 저장소의 `rust-toolchain.toml`에 지정된 Rust 툴체인(1.100.0)을 설치한다.

| | Linux | macOS |
| --- | --- | --- |
| 지원 환경 | X11 (Wayland 미지원) | Apple Silicon, Intel |
| 필수 패키지 | 아래 `apt-get` 명령 | 없음 |
| HTTPS CA 등록 도구 | `libnss3-tools`(NSS `certutil`, 필수 패키지에 포함) | Firefox 검사 창에만 `brew install nss` |
| 한자·가나 표시 | 선택: `fonts-noto-cjk` | 시스템의 Apple SD Gothic Neo 사용 |

한글은 앱에 내장한 폰트로 표시하므로 폰트 패키지가 필요하지 않다. 화면 언어는 영어와 한국어를 지원하며 툴바의 **Settings**(**설정**) 메뉴에서 즉시 전환할 수 있다([화면과 조작](docs/guide/interface.md#화면-언어)).

**Linux GUI 빌드 (Ubuntu 계열)**

```bash
sudo apt-get update
sudo apt-get install --yes \
	libgl1-mesa-dev \
	libx11-dev \
	libxkbcommon-dev \
	libxkbcommon-x11-dev \
	libxcursor-dev \
	libxi-dev \
	libxrandr-dev \
	libasound2-dev \
	libnss3-tools \
	pkg-config
# 선택: 한자·가나 표시
sudo apt-get install --yes fonts-noto-cjk
```

Fedora에서는 NSS 도구를 `sudo dnf install nss-tools`로 설치한다.

**macOS**

```bash
# 선택: Firefox 검사 창에서 HTTPS를 복호화할 때만 필요
brew install nss
```

**CLI 전용 빌드**

화면이 없는 Linux 서버에서는 저장소 루트에서 다음 명령으로 빌드한다. X11, OpenGL, ALSA 개발 패키지는 필요하지 않다. HTTPS CA 등록에는 `libnss3-tools`가 필요하다.

```bash
cargo build --release --no-default-features
```

완성된 `target/release/http-proxy`는 [명령줄 명령](docs/cli.md)을 실행한다. 인자 없이 실행하면 GUI가 빠졌다는 안내를 stderr에 출력하고 종료 코드 `2`로 끝난다.

## 빠른 시작

1. 배포 파일의 `http-proxy`를 실행한다. 소스에서 빌드하려면 저장소 루트에서 다음 명령을 실행한다.

   ```bash
   cargo run --release
   ```

2. 툴바 오른쪽의 **Start**를 눌러 프록시를 시작한다. 왼쪽에 초록 점과 `127.0.0.1:8080`이 표시되면 요청을 받을 수 있다.
3. 툴바 오른쪽의 **Browser** 메뉴에서 설치된 Firefox, Chrome 또는 Chromium을 선택한다. 프록시가 설정된 검사 전용 비공개 창이 열린다.
4. 열린 창에서 확인할 사이트에 접속한다. 요청이 앱의 목록에 나타나며, 행을 선택하면 **Headers**와 **Body** 탭에서 상세를 본다.

명령줄 프로그램은 툴바의 **Terminal**로 앱 안에 연 터미널 패널에서 실행하면 옵션 없이 캡처된다. 이 셸에는 프록시 변수와, HTTPS 복호화가 켜졌을 때 시스템 루트와 로컬 CA를 합친 임시 CA 묶음이 설정되며 셸이 끝나거나 앱을 닫으면 묶음이 지워진다. [검사 터미널](docs/guide/proxy-and-capture.md#검사-터미널)

프록시 주소를 직접 지정할 수도 있다. 툴바의 프록시 주소를 누르면 나오는 메뉴에서 프록시 URL, `curl` 예시, 프록시 환경 변수 설정 예시를 복사할 수 있다.

```bash
curl --proxy http://127.0.0.1:8080 http://example.com/
http_proxy=http://127.0.0.1:8080 https_proxy=http://127.0.0.1:8080 curl http://example.com/
```

HTTPS 복호화를 끈 상태에서는 호스트, 포트, 전송 바이트 수와 연결 시간을 `Tunnel` 행에 기록한다. [프록시 포트와 캡처 범위](docs/guide/proxy-and-capture.md)

## 요청을 보낸 프로세스 보기

Linux에서는 요청을 고른 뒤 **Process** 탭에서 프로그램 이름, PID, 시작 시각, 부모 프로세스와 클라이언트 포트를 확인할 수 있다. **Filter by process**를 누르면 선택한 프로세스의 요청만 남는다. 요청 목록의 **Clear process filter**를 누르면 기존 목록으로 돌아간다.

![로컬 테스트 서버에 요청을 보낸 curl의 프로그램 정보, 부모 프로세스, 연결 정보를 보여 주는 Process 탭](docs/screenshots/process-tab-dark.png)

명령줄은 접힌 상태로 시작한다. 펼치면 토큰·비밀번호·키 이름을 가진 인자, curl의 인증 옵션과 민감 헤더, 변수에 직접 지정한 값, URL마다 포함된 사용자 정보가 `[REDACTED]`로 표시된다. 전체 로그의 프로세스 정보에는 프로그램 이름, PID, 실행 파일 경로만 들어간다.

프록시는 같은 사용자가 소유한 소켓을 조회한다. Linux가 소켓이나 프로세스 정보를 차단하거나 클라이언트가 다른 네트워크 네임스페이스에 있으면 상세를 읽을 수 없다. 짧은 연결은 조회 전에 닫힐 수 있다. 탭은 확인할 수 없는 이유를 보여 주고, 확인을 마친 프로세스는 종료 뒤에도 조회 시점의 정보와 함께 **Exited**로 표시한다. macOS에서는 Process 탭에 지원 여부가 표시된다.

## 명령줄 사용

화면 없이 셸, 스크립트, AI 에이전트에서 같은 기능을 쓴다. X11 디스플레이가 필요하지 않다. 하위 명령을 주면 `http-proxy`가 앱 대신 명령줄로 동작하고, `proxy start`가 백그라운드 데몬을 띄운다. 모든 명령은 `--json`으로 `"schema": 1`이 있는 JSON을 출력한다.

```bash
http-proxy proxy start --port 0 --json      # 빈 포트로 시작하고 주소 출력
http-proxy exec -- curl http://example.test/api/users   # 명령 하나를 프록시·CA 설정으로 실행
http-proxy shell                            # 프록시·CA 설정이 주입된 대화형 셸
http-proxy records wait --filter 'method:GET url:/api/users' --timeout 10s
http-proxy records body <ID> --view pretty --max-bytes 4096
http-proxy records replay <ID> --header 'X-Debug: 1'   # 고쳐서 재전송, 새 기록 출력
http-proxy records curl <ID>                # curl 명령으로 출력
http-proxy records export --output api.har  # HAR 1.2로 저장
http-proxy records endpoints --format openapi > openapi.json   # 엔드포인트 구조를 OpenAPI 3.1로
http-proxy log save ./session.log
http-proxy proxy stop
```

필터 문법, 본문 정리, 헤더 마스킹, 재전송 확인 규칙, cURL 변환은 앱과 같은 코드를 쓴다. 명령줄은 캡처한 요청을 확인하고 고쳐서 재현하는 데 필요한 기능만 제공하며, 검사 브라우저·CA 등록·URL 맵 같은 기능은 앱에서 쓴다. `exec`·`shell`은 셸·명령이 끝나면 임시 CA 묶음을 지우고 종료 코드를 그대로 돌려준다. 제어 채널은 현재 사용자만 열 수 있는 Unix 소켓이다. 전체 명령, 출력 필드, 종료 코드는 [명령줄 인터페이스](docs/cli.md) 또는 `http-proxy schema`에 있다. AI 에이전트에게는 [`http-inspector-cli` 스킬](.agents/skills/http-inspector-cli/SKILL.md)을 준다.

## 요청 필터

툴바의 필터에서 `method:POST url:/api/users status:4xx`를 입력하면 세 조건을 모두 만족하는 요청만 남는다. 공백은 AND, 같은 키 안의 쉼표는 OR로 읽는다. 조건 앞에 `-`를 붙이면 제외한다. 공백이나 쉼표를 포함한 값은 큰따옴표로 감싼다. 키 없는 단어는 선택한 검색 범위에서 찾는다.

| 키 | 검색 대상 | 예시 |
| --- | --- | --- |
| `method` | 요청 메서드 | `method:GET,POST` |
| `url` | 전체 요청 대상 | `url:/api/users` |
| `host`, `domain` | 호스트와 포트 | `host:*.example.com,=example.com` |
| `path` | 경로와 쿼리 | `-path:/static/` |
| `status` | 응답 상태 코드 | `status:4xx,>=500` |
| `type` | Type 열의 응답 형식 | `type:json` |
| `header` | 양쪽 헤더의 이름 또는 이름과 값 | `header:"content-type=application/json"` |
| `req-header`, `res-header` | 요청 헤더 또는 응답 헤더 | `req-header:authorization` |
| `size` | 관측한 응답 본문 크기 | `size:>10kb` |
| `duration`, `time` | 완료까지 걸린 시간 | `duration:>500ms` |
| `is` | 결과 또는 요청 종류 | `is:failed,pending,tunnel,replay,https` |

Ctrl+F(macOS에서는 Cmd+F)로 필터를 연다. 요청 목록의 메서드, 호스트, 상태나 상세의 헤더를 우클릭하면 해당 값의 필터를 추가할 수 있다. [요청 검색 문법과 옵션](docs/guide/search.md)

## HTTPS 복호화

HTTPS 복호화는 기본으로 꺼져 있으며, 사용 권한이 있는 트래픽에만 사용한다.

1. 툴바 맨 오른쪽의 **Stop**을 누른다.
2. 툴바의 `HTTPS off ▼` 메뉴에서 **Decrypt HTTPS**를 선택하면 같은 메뉴에 CA 상태가 나타난다.
3. **Start**를 누른다.
4. **Browser** 메뉴에서 브라우저를 누른다. 앱이 공개 CA를 자동으로 등록한 뒤 검사 창을 연다.

검사 창 대신 기존 Chrome·Chromium을 직접 프록시에 연결하려면 HTTPS 메뉴의 **Register CA**를 누른다. Linux는 현재 사용자의 NSS 저장소에, macOS는 로그인 키체인에 공개 CA를 등록한다(macOS는 인증 창에서 승인한다).

- **확인:** CA 상태가 `● Trusted`(초록)로 바뀌는지 본다. 툴바의 `HTTPS on` 앞 점도 초록이 된다. **CA details** 하위 메뉴에서 `root-ca.pem` 경로와 SHA-256 지문을 확인하고 **Check registration**으로 다시 검사한다.
- **제거:** **CA details** 하위 메뉴의 **Remove CA**를 누른다. Chrome·Chromium 등록은 검사 창을 닫아도 유지되며 개인 브라우저에도 적용되므로, 필요 없으면 제거한다. 등록 상태를 바꾼 뒤에는 브라우저를 다시 시작한다.

> **보안 주의**
>
> - 신뢰 저장소에는 공개 인증서 `root-ca.pem`만 등록한다. 같은 폴더의 `ca-identity.pem`에는 CA 개인키가 있으므로 열거나 복사하거나 공유하지 않는다.
> - 앱을 삭제해도 등록한 CA는 남는다. 삭제 전에 **Remove CA**로 제거한다. 수동으로 등록한 항목은 브라우저 설정에서 직접 제거한다.
> - `Authorization`, `Proxy-Authorization`, `Cookie`, `Set-Cookie` 헤더 값은 기록 전에 `[REDACTED]`로 바뀌어 화면과 로그에 남지 않는다. URL, 다른 헤더와 본문은 가리지 않으므로 저장한 로그를 공유할 때 주의한다.

CA 상태 표시의 의미, OS별 CA 저장 위치, 직접 실행한 Chrome 설정은 [HTTPS 복호화와 검사 브라우저](docs/guide/https.md)를 참고한다.

## 기록과 저장 한도

| 기록 | 범위와 한도 |
| --- | --- |
| 요청 목록 | 최대 2,000건. 일반 본문 미리보기는 요청과 응답 각각 최대 8KiB이며(바이너리 Hex 보기는 본문 저장소에서 64MiB까지 읽는다. CLI·HAR·cURL·목록 검색은 앞 8KiB 기준), 지원하는 이미지 응답은 조건에 따라 최대 8MiB를 보관한다. |
| HAR | 목록에 남은 기록 전체 또는 현재 필터에 맞는 기록. 본문을 포함하면 메모리 미리보기를 쓰며, 가린 헤더는 이름과 `[REDACTED]`만 선택해서 넣을 수 있다. |
| 전체 로그 | 앱 세션 전체. 본문 바이트는 세션당 512MiB까지 기록한다. |
| 본문 저장소 | 파일로 저장할 본문을 별도 보관한다. 세션당 기본 2GiB이며 **Settings**의 **Body store limit**에서 바꿀 수 있다. |

필요한 로그와 본문은 앱을 종료하기 전에 저장한다. **Clear**를 누르면 요청 목록과 URL 맵을 비운다. 전체 로그와 본문 저장소는 세션 종료까지 유지한다. [로그와 본문 저장](docs/guide/logs.md)

## 제한 사항

다음 트래픽은 기록되지 않는다.

- 프록시 설정을 무시하거나 직접 연결하는 프로그램의 통신
- `NO_PROXY`나 프록시 우회 목록에 포함된 호스트(흔히 `localhost` 포함)
- UDP를 사용하는 HTTP/3(QUIC). **Browser**로 연 검사 브라우저는 QUIC을 끈다.
- 이 프록시를 거치지 않고 VPN이나 다른 프록시로 직접 보낸 통신

현재 버전은 다음 기능을 제공하지 않는다.

- 시스템 전체 CA 등록과 기존 Firefox 개인 프로필의 인증서 저장소 변경
- Windows 지원, Wayland 지원
- 평문 HTTP/2(h2c)와 HTTP/3
- 시스템 프록시 자동 변경
- 종료한 앱의 세션 복원과 SQLite 저장소
- macOS 앱 서명, 공증과 `.dmg` 배포

## 문서

화면 조작과 기능별 사용 절차는 [사용자 가이드](docs/guide/README.md)에, 명령줄 사용법은 [명령줄 인터페이스](docs/cli.md)에 있다. 기여에 필요한 환경은 [소스에서 빌드](#소스에서-빌드)에서 설정한다. 검증과 배포 절차는 [CI와 릴리스](docs/development.md)에서, 코드 구조는 [개발자 가이드](docs/developer-guide/README.md)에서 확인한다.

배포 파일에서 이 README를 열었다면 [GitHub의 문서](https://github.com/leedonggyu1848/http_proxy/tree/main/docs)를 참고한다.

## 라이선스

이 프로젝트의 코드는 [MIT License](LICENSE)를 따른다.

앱에 내장한 한글 폰트 `assets/fonts/NotoSansKR-Regular-subset.otf`는 Noto Sans KR의 서브셋이며 코드와 별개로 [SIL Open Font License 1.1](assets/fonts/OFL.txt)을 따른다. 출처와 재생성 방법은 [assets/fonts/README.md](assets/fonts/README.md)에 있다.
