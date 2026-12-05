# CI와 릴리스

빌드 환경은 [소스에서 빌드](../README.md#소스에서-빌드)에서 설정한다. PR을 열기 전에 실행할 로컬 명령은 [검증 일괄 실행](code-quality.md#일괄-실행)에 있다. 이 목록은 Release 빌드를 생략하므로 릴리스 프로필이나 패키징을 바꾸면 `cargo build --release`도 실행한다.

## CI

[CI 워크플로](../.github/workflows/ci.yml)는 PR, `v`와 숫자로 시작하는 태그 푸시, 매일 03:00 한국 표준시 일정, 수동 실행으로 시작한다. `main`에 머지해도 워크플로는 실행하지 않는다. 같은 PR의 새 실행만 진행 중인 이전 실행을 취소한다.

| 러너와 대상 | PR | 일정·수동·태그 실행 |
| --- | --- | --- |
| `ubuntu-24.04` · `x86_64-unknown-linux-gnu` | `quality` 기본 검사와 macOS 대상 교차 Clippy | `quality` 기본 검사, Release 빌드, `package-smoke` |
| `macos-15` · `aarch64-apple-darwin` | 생략 | `quality` 기본 검사, Release 빌드, `package-smoke` |
| `macos-15-intel` · `x86_64-apple-darwin` | 생략 | `quality` 기본 검사, Release 빌드, `package-smoke` |

- `quality` 기본 검사는 포맷, 모든 기능을 활성화한 워크스페이스 Clippy·테스트·문서 빌드를 실행한다. Clippy와 rustdoc 경고는 오류로 처리한다.
- `quality`는 세 대상에서 데스크톱 앱과 CLI 전용 바이너리를 빌드한다. CLI 전용 의존성 트리에 GUI·오디오 라이브러리가 없는지 검사한다. 두 바이너리를 각각 `.tar.gz`로 압축하고 Linux에서는 `cargo deb --no-build`로 데스크톱 바이너리를 담은 `.deb`도 만든다. 모든 패키지에 SHA-256 체크섬을 생성한다.
- `package-smoke`는 별도 러너에서 패키지를 내려받아 체크섬과 실행 권한을 확인한다. CLI 전용 바이너리에서 인자 없이 실행했을 때의 안내와 `schema` 결과를 검사한다. 데스크톱 앱으로 로컬 HTTP 요청 한 건을 전달한다. Linux에서는 Xvfb로 데스크톱 앱을 실행하며 `.deb` 설치, 메뉴 항목, 아이콘과 설치된 바이너리도 확인한다.
- PR에서 `pr-platform`은 [`scripts/ci-scope.rs`](../scripts/ci-scope.rs)의 단위 테스트를 실행하고 무거운 job 실행 여부(`code`)를 정한다. 변경 파일이 모두 `.agents/`, `AGENTS.md`, `docs/`, `graphify-out/` 안이면 `quality`와 `dependencies`를 건너뛴다. 단 `docs/cli.md`는 CLI 코드가 `include_str!`로 읽으므로 실행한다. 목록 밖 파일이 하나라도 있거나 변경이 없으면 두 작업을 실행한다. 태그·일정·수동 실행에서 `code`는 항상 `true`다. `README.md`, `CHANGELOG.md`, `LICENSE`는 패키지 검사가 읽으므로 목록에 없다. 모듈 의존 방향은 `dependencies`의 `cargo deny check`가 `deny.toml` `[bans]`로 검사한다.
- 일정·수동·태그 실행에서 `cli-only`는 `ubuntu-24.04`에서 기본 기능을 끈 Clippy와 UI 크레이트를 제외한 워크스페이스 테스트를 실행한다. PR에서는 실행하지 않는다. `dependencies`는 PR·일정·수동·태그 실행에서 `cargo deny check`를 실행한다. 보안 권고는 코드 변경 없이도 바뀌므로 일정 실행에서도 `dependencies`를 유지한다.

### Nightly 개발 빌드

매일 03:00 한국 표준시 일정이나 `main` 브랜치의 수동 실행에서 세 대상의 `package-smoke`가 모두 성공하면 `nightly` 사전 배포 릴리스를 갱신한다. 같은 실행의 `.tar.gz` 여섯 개와 Linux `.deb` 한 개를 모아 필요한 패키지가 모두 있는지와 각 체크섬이 맞는지 확인한다. 기존 `nightly` 릴리스와 태그를 지운 뒤 현재 커밋을 대상으로 다시 만들므로 게시 사이에 잠시 내려받을 수 없고 다운로드 통계가 초기화된다. 릴리스 본문에는 커밋 SHA, UTC 빌드 시각과 개발 빌드라는 안내를 적는다. `nightly` 작업은 게시에 필요한 `contents: write` 권한을 사용한다.

`nightly`가 게시되지 않으면 [CI 실행 목록](https://github.com/leedonggyu1848/http_proxy/actions/workflows/ci.yml)에서 해당 일정이나 `main` 수동 실행의 `quality`, `package-smoke`, `nightly` 결과를 확인한다. 패키지 검사가 실패한 경우 문제를 고친 뒤 `main`에서 수동으로 워크플로를 실행해 다시 게시한다.

### 자동 머지와 필수 체크

저장소는 **Allow auto-merge**와 머지 후 브랜치 자동 삭제를 켜 둔다. `main` ruleset은 `pr-gate`와 `release-label`을 요구한다.

- `pr-gate`는 `pr-platform`, `quality`, `dependencies`가 모두 성공하거나 건너뛰었을 때 통과한다. 문서만 바뀌어 빌드 작업을 건너뛴 PR도 통과할 수 있다. 건너뛴 matrix job 이름에는 대상이 붙지 않으므로 `quality (ubuntu-24.04, …)`를 직접 요구하면 이런 PR이 머지되지 않는다.
- `release-label`은 GitHub에서 PR의 현재 라벨을 읽고 [릴리스 라벨](#릴리스-라벨)이 올바른지 확인한다. 라벨을 붙이거나 떼면 이 검사만 다시 실행한다.

`gh pr merge <N> --auto --squash`를 실행하면 GitHub가 필수 체크를 모두 통과한 PR을 머지한다.

### macOS 대상 교차 Clippy

Linux의 PR 검증은 `aarch64-apple-darwin` 대상으로 `http-inspector-settings`, `http-inspector-exchange`, `http-inspector-file`의 코드와 테스트 코드를 컴파일하고 Clippy로 검사한다. PR의 macOS 확인은 이 교차 Clippy 검사이며, 테스트 바이너리 실행은 일정·수동·태그 실행의 macOS 러너에서 한다.

macOS SDK와 교차 C 컴파일러가 없는 Linux에서 워크스페이스 전체를 교차 검사하면 `ring`과 `zstd-sys`의 C 빌드가 실패한다. CLI 전용 구성도 두 의존성을 사용한다.

## 릴리스와 버전

### 버전 정책

앱은 [SemVer 2.0.0](https://semver.org/lang/ko/)을 따르며 모든 크레이트가 루트 [`Cargo.toml`](../Cargo.toml)의 `[workspace.package] version`을 공유한다. 버전은 앱 단위로 매긴다.

호환성은 사용자가 쓰는 명령줄 옵션, 설정·CA의 저장 위치와 형식, HAR·URL 맵 같은 내보내기 형식, 기능 제공 여부를 기준으로 판단한다. `1.0.0` 전에는 기존 사용법과 호환되지 않는 변경에 MINOR를 올리고, 호환되는 기능 추가와 수정에 PATCH를 올린다. `1.0.0`부터는 SemVer의 MAJOR·MINOR·PATCH 규칙을 따른다.

### 릴리스 라벨

`1.0.0` 전에는 PR 변경을 다음 세 라벨 중 하나로 분류한다.

| 라벨 | 변경 |
| --- | --- |
| `release:patch` | 기존 사용법과 호환되는 기능 추가 또는 수정 |
| `release:minor` | 기존 사용법과 호환되지 않는 변경 |
| `release:none` | 사용자 동작이나 배포물에 영향이 없는 변경 |

### CHANGELOG 작성

[CHANGELOG.md](../CHANGELOG.md)는 [Keep a Changelog 1.1.0](https://keepachangelog.com/ko/1.1.0/) 형식을 따른다.

- 사용자 동작이 바뀌면 `## [Unreleased]` 아래의 `### 추가`, `### 변경`, `### 사용 중단`, `### 제거`, `### 수정`, `### 보안` 중 해당하는 절에 적는다. 사용자가 새로 할 수 있는 일이나 달라진 동작을 쓴다.
- 리팩터링, 테스트, CI 등 사용자 동작에 영향이 없는 변경은 생략한다. 배포 형식이나 지원 환경이 바뀌면 기록한다.
- 본문의 크기 단위는 `8KiB`, `64MiB`처럼 적는다. [주석과 문서](code-quality.md#주석과-문서)

### 릴리스 절차

1. 릴리스 PR에서 루트 `Cargo.toml`의 `[workspace.package] version`을 올린 뒤 `cargo update --workspace`로 `Cargo.lock`을 갱신한다.
2. 같은 PR에서 `## [Unreleased]`의 내용을 `## [<버전>] - YYYY-MM-DD` 절로 옮긴다. 날짜는 태그를 만들 날로 적고 파일 위쪽에 빈 `## [Unreleased]` 절을 남긴다.
3. PR이 병합되면 최신 `main`에서 `git tag v<버전>`으로 태그를 만든다. `git push origin v<버전>`으로 태그를 푸시한다.
4. 태그에서 시작한 CI의 `quality`는 빌드 전에 [패키지 스크립트](../scripts/package.sh)의 `--validate`로 태그가 `v<버전>` 형식이고 Cargo 버전과 일치하는지 확인한다. 같은 검사는 해당 버전의 날짜가 있는 제목이 정확히 하나 있고 본문이 비어 있지 않은지 확인한다.
5. `quality`, `package-smoke`, `dependencies`, `cli-only`가 모두 성공하면 태그의 `release` 작업이 데스크톱 앱과 CLI 전용 압축 파일 각 세 개, Debian 패키지 한 개, 각각의 체크섬을 확인한다. 해당 버전의 CHANGELOG 내용과 GitHub가 생성한 PR 목록을 릴리스 노트로 써서 패키지를 공개한다. `v1.2.0-rc.1` 같은 태그는 사전 릴리스로 표시한다.
