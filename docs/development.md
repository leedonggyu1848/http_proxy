# CI와 릴리스

빌드 환경은 [소스에서 빌드](../README.md#소스에서-빌드)에서 설정한다. PR을 열기 전에 실행할 로컬 명령은 [검증 일괄 실행](code-quality.md#일괄-실행)에 있으며, 이 목록은 Release 빌드를 생략한다. PR CI가 Linux Release 빌드와 패키지·실행 검사를 담당하고, 릴리스 프로필이나 패키징을 바꾸면 로컬에서도 `cargo build --release`로 확인한다.

## CI

[CI 워크플로](../.github/workflows/ci.yml)는 PR, `main` 푸시, `v`와 숫자로 시작하는 태그 푸시, 매일 03:00 한국 표준시 일정, 수동 실행으로 시작한다. 같은 PR이나 연속된 `main` 푸시의 새 실행은 진행 중인 이전 실행을 취소한다. 태그·일정·수동 실행은 취소하지 않는다.

| 러너와 대상 | PR의 `quality` 기본 검사 | PR의 Release 빌드·패키지·실행 검사 | `main` 푸시 | 일정·수동·태그 실행 |
| --- | --- | --- | --- | --- |
| `ubuntu-24.04` · `x86_64-unknown-linux-gnu` | 실행, macOS 대상 교차 Clippy 포함 | 실행 | Release 빌드·패키지·실행 검사 | 기본 검사와 패키지 검사 모두 실행 |
| `macos-15` · `aarch64-apple-darwin` | 플랫폼 관련 변경이 있을 때만 실행 | 생략 | 기본 검사와 패키지 검사 모두 실행 | 기본 검사와 패키지 검사 모두 실행 |
| `macos-15-intel` · `x86_64-apple-darwin` | 생략 | 생략 | 기본 검사와 패키지 검사 모두 실행 | 기본 검사와 패키지 검사 모두 실행 |

- `quality` 기본 검사는 포맷, 모든 기능을 활성화한 워크스페이스 Clippy·테스트·문서 빌드를 실행한다. Clippy와 rustdoc 경고는 오류로 처리한다.
- 패키지 검사 대상에서 `quality`는 Release 바이너리로 `.tar.gz`와 SHA-256 체크섬을 만든다. Linux에서는 `cargo deb --no-build`로 같은 바이너리를 담은 `.deb`를 만들고 체크섬을 생성한다. `package-smoke`는 별도 러너에서 패키지를 내려받아 체크섬을 확인한 뒤 바이너리를 실행해 로컬 HTTP 요청 한 건을 전달한다. Linux에서는 Xvfb로 실행하며 `.deb` 설치, 메뉴 항목, 아이콘과 설치된 바이너리도 확인한다.
- PR에서 `pr-platform`은 판정 스크립트의 단위 테스트를 실행하고 macOS 검증 여부와 무거운 job 실행 여부(`code`)를 정한다. [`scripts/ci-scope.rs`](../scripts/ci-scope.rs)는 변경 파일이 모두 `.agents/`, `AGENTS.md`, `docs/`, `graphify-out/` 안이면 `cli-only`, `quality`, `package-smoke`, `dependencies`를 건너뛴다. 단 `docs/cli.md`는 CLI 코드가 `include_str!`로 읽으므로 실행한다. 목록 밖 파일이 하나라도 있거나 변경이 없으면 모두 실행한다. `main` 푸시·태그·일정·수동 실행에서 `pr-platform`의 `code` 값은 항상 `true`다. `README.md`, `CHANGELOG.md`, `LICENSE`는 패키지 검사가 읽으므로 목록에 없다. 모듈 의존 방향은 `dependencies`의 `cargo deny check`가 `deny.toml` `[bans]`로 검사한다.
- PR·일정·수동·태그 실행에서 `cli-only`는 `ubuntu-24.04`에서 기본 기능을 끈 명령줄 전용 빌드, Clippy, UI 크레이트를 제외한 워크스페이스 테스트를 실행하고 일반 의존성 트리에 GUI·오디오 라이브러리가 없는지 검사한다. `dependencies`는 `ubuntu-latest`에서 `cargo deny check`를 실행한다. `main` 푸시는 두 작업을 건너뛴다. 보안 권고는 코드 변경 없이도 바뀌므로 일정 실행에서는 `dependencies`를 유지한다.

### Nightly 개발 빌드

`main` 푸시에서 세 대상의 `package-smoke`가 모두 성공하면 `nightly` 사전 배포 릴리스를 갱신한다. 같은 실행의 `.tar.gz` 세 개, Linux `.deb` 한 개와 각 파일의 `.sha256`을 모아 개수와 체크섬을 확인한다. 기존 `nightly` 릴리스와 태그를 지운 뒤 현재 커밋을 대상으로 다시 만들므로 게시 사이에 잠시 내려받을 수 없고 다운로드 통계가 초기화된다. 릴리스 본문에는 커밋 SHA, UTC 빌드 시각과 검증되지 않은 개발 빌드라는 안내를 적는다. `contents: write` 권한은 `nightly` 작업에만 준다.

`nightly`가 게시되지 않으면 [CI 실행 목록](https://github.com/leedonggyu1848/http_proxy/actions/workflows/ci.yml)에서 해당 `main` 실행의 `quality`, `package-smoke`, `nightly` 결과를 확인한다. 패키지 검사가 실패한 경우 문제를 고친 뒤 새 `main` 푸시로 다시 게시한다.

### 플랫폼 관련 변경 판정

[`scripts/pr-platform.rs`](../scripts/pr-platform.rs)는 PR 병합 커밋을 첫 부모와 비교한다. 아래 경로나 Rust 파일을 바꾸면 macOS 검증을 요청한다.

- 변경 전후 어느 쪽에라도 플랫폼 조건이 있는 Rust 파일. `cfg`, `cfg_attr`, `cfg!`의 조건에서 `unix`, `windows`, `target_*`를 찾는다. 파일의 다른 줄을 고치거나 파일을 삭제해도 검증한다.
- `tests/macos_integration.rs`, `.github/workflows/` 안의 파일
- `Cargo.toml`, `Cargo.lock`, `build.rs`, `rust-toolchain.toml`, `.cargo/config`, `.cargo/config.toml`
- `packaging/` 안의 파일, `scripts/package.sh`, `scripts/smoke-package.rs`

CI는 Ubuntu에서 판정 스크립트를 `rustc`로 빌드해 단위 테스트와 판정을 실행하고 결과로 검증 대상을 정한다. macOS 작업은 필요할 때만 생성되므로 필수 체크를 설정할 때는 모든 PR에서 실행하는 Linux 작업을 사용한다.

### macOS 대상 교차 Clippy

Linux의 PR 검증은 `aarch64-apple-darwin` 대상으로 `http-inspector-settings`, `http-inspector-exchange`, `http-inspector-file`의 코드와 테스트 코드를 컴파일하고 Clippy로 검사한다. 테스트 바이너리 실행은 macOS 러너에서 한다.

macOS SDK와 교차 C 컴파일러가 없는 Linux에서 워크스페이스 전체를 교차 검사하면 `ring`과 `zstd-sys`의 C 빌드가 실패한다. CLI 전용 구성도 두 의존성을 사용한다.

## 릴리스와 버전

### 버전 정책

앱은 [SemVer 2.0.0](https://semver.org/lang/ko/)을 따르며 모든 크레이트가 루트 [`Cargo.toml`](../Cargo.toml)의 `[workspace.package] version`을 공유한다. 버전은 앱 단위로 매긴다.

호환성은 사용자가 쓰는 명령줄 옵션, 설정·CA의 저장 위치와 형식, HAR·URL 맵 같은 내보내기 형식, 기능 제공 여부를 기준으로 판단한다. `1.0.0` 전에는 기존 사용법과 호환되지 않는 변경에 MINOR를 올리고, 호환되는 기능 추가와 수정에 PATCH를 올린다. `1.0.0`부터는 SemVer의 MAJOR·MINOR·PATCH 규칙을 따른다.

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
5. `quality`, `package-smoke`, `dependencies`, `cli-only`가 모두 성공하면 태그의 `release` 작업이 압축 파일 세 개, Debian 패키지 한 개, 각각의 체크섬을 확인한다. 해당 버전의 CHANGELOG 내용과 GitHub가 생성한 PR 목록을 릴리스 노트로 써서 패키지를 공개한다. `v1.2.0-rc.1` 같은 태그는 사전 릴리스로 표시한다.
