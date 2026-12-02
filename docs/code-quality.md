# 코드 품질 기준

이 문서는 저장소가 자동으로 검사하는 코드 품질 기준을 정의한다. 모든 변경은 로컬 검사와 CI 검사를 통과해야 병합할 수 있다.

## Rust 툴체인

`rust-toolchain.toml`은 Rust 1.100.0과 다음 구성 요소를 고정한다.

- `rustfmt`
- Clippy

개발자와 CI는 `rustup`이 선택한 프로젝트 툴체인을 사용한다. 다른 Rust 버전에서만 통과하는 변경은 병합하지 않는다.

## 필수 검사

모든 커밋은 해당 작업 단위에 필요한 검사를 통과해야 한다. PR을 열기 전에 다음 로컬 검사를 실행한다.

```bash
cargo fmt --all --check
python3 scripts/check-boundaries.py
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps
cargo deny check
```

`cargo fmt`가 파일을 바꾸면 포맷 검사에 실패한다. Clippy 경고와 rustdoc 경고도 빌드 실패로 처리한다.

### 일괄 실행

`scripts/verify-pr.py`는 아래 순서로 검사한다. 앞 단계가 실패하면 뒤 단계를 실행하지 않는다. `--keep-going`을 주면 실패해도 선택한 단계를 모두 실행하고 실패를 모두 보고한다.

| 순서 | 단계 | 명령 | `--quick` |
| --- | --- | --- | --- |
| 1 | `diff-check` | `git diff --check <merge-base>` | 실행 |
| 2 | `check-boundaries` | `python3 scripts/check-boundaries.py` | 실행 |
| 3 | `script-tests` | `python3 -m unittest discover -s scripts/tests` | 실행 |
| 4 | `fmt` | `cargo fmt --all --check` | 실행 |
| 5 | `clippy` | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 영향 범위만 실행 |
| 6 | `test` | `cargo test --workspace --all-features` | 영향 범위만 실행 |
| 6a | `clippy-ui`, `test-ui`, `check-ui` | UI 크레이트 `-p http-inspector-ui` clippy·test·`cargo check --all-targets` | `--quick`에서만, 아래 규칙대로 |
| 7 | `cli-only` | `cargo test --workspace --exclude http-inspector-ui --no-default-features` | 생략 |
| 8 | `doc` | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps` | 생략 |
| 9 | `deny` | `cargo deny check` | 생략 |

PR CI는 Linux Release 빌드와 패키지·실행 검사를 수행한다. 릴리스 프로필이나 패키징을 바꾸면 `--release`를 붙여 로컬에서도 Release 빌드를 확인한다. `--release`는 선택한 검사 뒤에 `cargo build --release`를 추가한다. `--quick`이나 `--full-quick`과 함께 쓸 수 있다.

```bash
python3 scripts/verify-pr.py --quick --keep-going   # 개발 중 반복 검사
python3 scripts/verify-pr.py                        # PR 전 전체 검사
python3 scripts/verify-pr.py --release              # 릴리스 프로필 또는 패키징 변경 시
```

`diff-check`는 `origin/main`(없으면 `main`)과 `HEAD`의 merge base를 작업 트리와 비교해 브랜치의 커밋과 미커밋 변경의 공백 오류를 함께 검사한다. 다른 기준이 필요하면 `--base <rev>`를 준다. 추적하지 않는 새 파일은 검사하지 않으므로 먼저 스테이징한다.

#### 영향 범위 모드

`--quick`은 `git diff <merge-base>`와 추적하지 않는 새 파일을 `cargo metadata`의 워크스페이스 의존 그래프(dev 의존 포함)에 대응시켜 `clippy`·`test`를 `-p <크레이트>`로 제한한다. 크레이트 이름 목록은 스크립트에 두지 않으므로 `crates/*`에 새 크레이트를 추가해도 스크립트를 고칠 필요가 없다.

- 영향 크레이트는 변경 크레이트와 그 역의존 닫힘이다. 루트 `src/`, `tests/`, `benches/`는 루트 패키지가 소유한다.
- `docs/`, `scripts/`, `.github/`, `.agents/`, `graphify-out/`, `*.md`만 바뀌면 Rust 단계를 `SKIP: clippy (no Rust-affecting changes)`처럼 생략한다.
- `Cargo.lock`, 루트 `Cargo.toml`, `rust-toolchain.toml`, `deny.toml`, `.cargo/`, 알 수 없는 경로가 바뀌거나 merge base를 구할 수 없으면 워크스페이스 전체를 실행한다(`NOTE: affected-range disabled (...)`).
- UI 크레이트가 앱을 거쳐서만 영향권에 들면 앱 공개 API가 바뀌지 않은 것으로 보고 `clippy-ui`, `test-ui`를 `SKIP: <step> (app API unchanged)`로 생략하고 `check-ui`로 컴파일만 확인한다. UI 크레이트 자체가 바뀌면 항상 실행한다.
- "앱 API 변경 가능"은 `http-inspector-app`의 테스트 전용이 아닌 파일(`src`, `Cargo.toml`) 변경이거나, 앱이 `pub use`로 통째로 재노출하는 크레이트(`crates/http-inspector-app/src/lib.rs`에서 도출)의 변경이다. `cargo public-api`·`cargo-semver-checks`는 설치와 nightly가 필요해 `--quick`에 맞지 않아 쓰지 않고 이 보수적 휴리스틱을 쓴다.
- 앱 파일이 그대로인 채 백엔드 동작 변화가 UI 테스트에만 드러나는 경우는 놓칠 수 있다. 전체 모드와 CI가 이를 잡는다.
- `--full-quick`은 이전처럼 워크스페이스 전체 quick 검사를 실행한다. 기본(전체) 모드와 CI는 영향 범위 모드를 쓰지 않는다.

로그 확인 기준은 다음과 같다.

- 각 단계의 전체 출력은 `/tmp/verify-pr-*/NN-<step>.log`에 저장된다. 성공하면 단계마다 `PASS: <step> (<elapsed>s)` 한 줄과 마지막 `OK:` 요약만 출력한다.
- 실패하면 `FAIL: <step>`, 핵심 오류 줄(최대 20줄), 로그 마지막 40줄, `Full log:` 경로를 출력하고 그 단계의 종료 코드로 끝난다.
- `--keep-going`이면 실패한 단계마다 같은 보고를 출력하고 다음 단계로 넘어간다. 마지막에 `FAILED: <실패 수> of <전체 수> ... (<단계 이름>)` 요약을 출력하고 첫 실패 단계의 종료 코드로 끝난다. 개발 중에는 이 보고로 `fmt`·`clippy`·`test` 오류를 한 번에 고친다.
- 출력만으로 원인을 알 수 없을 때만 `Full log:` 파일에서 필요한 오류 라인을 `grep`으로 찾아 읽는다. 로그 전체를 읽거나 성공한 단계의 로그를 열지 않는다.

## 컴파일러 규칙

루트 `Cargo.toml`은 Rust와 Clippy lint를 workspace 단위로 설정한다. 모든 패키지는 해당 설정을 상속한다.

다음 항목은 오류로 처리한다.

- 안전하지 않은 코드
- 사용하지 않는 결과와 import
- 도달할 수 없는 코드
- 디버그 출력
- `unwrap`과 `expect`
- `panic!`, `todo!`, `unimplemented!`
- 잠금을 잡은 채 실행하는 `await`
- 정수의 의미 없는 캐스팅과 잘림 가능성이 있는 캐스팅
- 와일드카드 import

테스트도 같은 lint 정책을 따른다. 실패가 테스트 오류 자체인 경우에만 `expect`를 제한적으로 허용할 수 있다. 허용할 때는 가장 작은 표현식에 `#[allow]`를 붙이고 이유를 적는다.

## 타입과 오류 처리

외부 입력은 경계에서 검증한 후 도메인 타입으로 변환한다. URL, 포트, 요청 ID, 세션 ID를 검증되지 않은 문자열이나 정수로 내부에 전달하지 않는다.

공개 함수는 호출자가 처리할 수 있는 오류 타입을 반환한다. 라이브러리 코드는 정상적인 실패에 `panic!`, `unwrap`, `expect`를 사용하지 않는다.

열거형은 상태를 빠짐없이 표현한다. 진행 중, 완료, 실패, 취소, 불완전 상태를 불리언 조합으로 나타내지 않는다.

## Mutex poison 처리

`std::sync::Mutex`의 `lock()`과 `try_lock()` 결과에서 `PoisonError`를 `if let Ok`나 `.ok()`로 조용히 버리지 않는다. 잠금 실패를 무시하면 저장된 본문이 "본 적 없음"으로 보이거나 쓰기 오류가 사라져 사용자에게 잘못된 상태를 전달할 수 있다.

poison 처리는 잠금이 보호하는 불변식에 따라 다음 두 방식 중 하나를 선택한다.

- **복구한다**: 잠금 내부의 모든 연산이 panic 시에도 보호 대상의 불변식을 깨뜨리지 않는 경우(1회 기록 슬롯, 독립 원소 목록, 갱신 순서를 지킨 색인 등)에는 `PoisonError::into_inner`로 잠금을 복구해 계속 사용한다. 반복되는 복구 호출은 도우미 함수 `lock_recovering`으로 통일한다.
- **실패·생략 상태로 전환한다**: 잠금이 여러 청크의 전송 연속성이나 잠금 바깥 상태(예산·보존 상태 플래그 등)와 결합된 불변식을 보호해 쓰기 도중 panic으로 불변식이 깨질 수 있는 경우에는 내부 값을 그대로 쓰지 않는다. 해당 저장소나 미리보기를 사용자가 인지할 수 있는 실패 또는 생략 상태로 전환하고 호출자에게 오류를 돌려준다.

## 함수와 모듈

함수는 한 가지 책임을 가진다. 함수가 파싱, 저장, UI 갱신을 함께 처리하면 책임별로 나눈다.

다음 값은 검토 신호다.

- 인수가 5개를 넘는 함수
- 80줄을 넘는 함수
- 중첩 깊이가 4단계를 넘는 코드
- 하나의 파일에 서로 다른 소유권을 가진 상태가 함께 있는 구조
- 같은 상태를 쓰는 모듈이 둘 이상인 구조

검토 신호는 자동 면제 사유가 아니다. 먼저 타입이나 소유권을 다시 설계한다.

### 파일 길이 상한

`python3 scripts/check-boundaries.py`가 `git ls-files '*.rs'`로 추적되는 모든 `.rs` 파일의 줄 수를 검사한다. 줄 수는 파일 전체의 원시 줄 수(`wc -l`)이고, 파일 안의 짧은 인라인 테스트 모듈도 포함한다. `target/`과 `.worktrees/` 같은 미추적 디렉터리는 검사하지 않는다. 상한을 넘으면 `경로:1: N lines exceeds ...`를 출력하고 실패한다. 이 검사는 `verify-pr.py --quick`과 CI의 경계 검사 단계에 포함된다.

| 구분 | 상한 | 대상 |
| --- | --- | --- |
| 동작 코드 | 600줄 | 아래 테스트 파일이 아닌 모든 `.rs` 파일(`benches/`, `build.rs` 포함) |
| 테스트 파일 | 1000줄 | `tests/` 디렉터리 아래 파일, `tests.rs`, `*_tests.rs`, `#[cfg(test)] mod x;`로 불러오는 파일과 그 안에서 `mod y;`로 이어지는 모든 하위 파일 |

상한을 넘는 파일은 책임별로 나눈다. 생성 코드나 데이터 표처럼 나누는 것이 맞지 않을 때만 `scripts/check-boundaries.py`의 `FILE_LENGTH_EXCEPTIONS`에 `"저장소 기준 경로": "사유"`를 추가한다. 사유는 필수이고, PR 본문에 예외를 추가한 이유와 제거 조건을 적는다. 이 사전이 비어 있는 상태가 기본이다. 검사 로직은 `scripts/tests/test_check_boundaries.py`로 검증한다.

### UI 크레이트 경계

UI(`crates/http-inspector-ui`)는 화면만 맡고 백엔드는 `http-inspector-app` 서비스로만 접근한다. `python3 scripts/check-boundaries.py`가 다음을 검사하고, 위반하면 `경로:줄: 메시지`를 출력하며 실패한다.

- 의존: UI 크레이트의 workspace 의존은 `http-inspector-app` 하나뿐이다. `dev-dependencies`도 앱 크레이트(`test-support` 기능)만 더할 수 있다.
- 금지 API: UI 동작 코드에서 `std::fs`, `std::thread`의 `spawn`·`Builder`·`scope`, `std::net`의 `TcpListener`·`TcpStream`·`UdpSocket`(글롭 import 포함), `tokio`를 쓰지 않는다. `SocketAddr`, `IpAddr` 같은 값 타입과 `thread::sleep`은 허용한다. `use std::{fs, ...}` 묶음과 `as` 별칭도 따라간다.
- 테스트 코드(`#[cfg(test)]`, `tests/`, `tests.rs`, `*_tests.rs`, `#[cfg(test)] mod x;`로 불러온 파일과 하위 파일)에는 금지 API 검사를 적용하지 않는다.

파일 접근, 스레드, 소켓이 필요하면 앱 서비스에 기능을 추가하고 UI는 그 결과 값만 받는다. 검사 로직은 `scripts/tests/test_check_boundaries.py`로 검증한다.

## 주석과 문서

Markdown 문서와 CHANGELOG 본문에서는 숫자와 바이트 단위를 붙여 쓴다. 예를 들어 `512B`, `8KiB`, `64MiB`로 적는다. 화면 문구나 명령 출력의 원문을 인용할 때는 원래 공백을 유지한다.

코드가 이름과 타입만으로 설명할 수 없는 제약이 있을 때만 주석을 작성한다. 주석은 코드가 무엇을 하는지 반복하지 않는다.

다음 내용을 주석으로 남길 수 있다.

- 프로토콜 사양 때문에 필요한 비직관적 처리
- 안전성 불변식
- 운영체제 API의 제약
- 경쟁 상태를 막기 위한 순서

구현을 읽으면 알 수 있는 내용을 설명하는 주석은 작성하지 않는다. 오래된 주석은 잘못된 코드보다 발견하기 어렵다.

공개 API 문서는 호출 계약, 오류, 보안 영향을 설명한다. 함수 이름과 타입에 드러나는 설명은 생략한다. 예를 들어 `bytes() -> u64`에는 바이트 수를 반환한다는 문서를 덧붙이지 않는다. `snapshot() -> Option<BodySnapshot>`에는 쓰기 중일 때 `None`을 반환한다는 조건을 적는다.

주석만 읽어도 제약을 알 수 있게 적는다. 예를 들어 잠금 테스트에는 자식 프로세스가 `fork`와 `exec` 사이에 잠금을 계속 보유해 즉시 다시 잠그는 데 실패할 수 있다는 조건을 적는다.

바이너리의 UI 항목은 호출자가 필요한 범위만 공개한다. 예를 들어 상세 화면 내에서 쓰는 본문 표시 도우미에는 `pub(super)`를, 화면을 넘나드는 호출에 쓰는 항목에는 `pub(crate)`를 사용한다.

## 테스트 기준

테스트는 외부 사용자가 관찰하는 동작을 검증한다. 비공개 함수 호출 순서나 내부 자료구조는 검증하지 않는다.

프록시 테스트는 다음 동작을 실제 TCP 연결로 확인한다.

- HTTP 요청이 업스트림 서버에 도착한다.
- 업스트림 응답이 클라이언트에 도착한다.
- `CONNECT` 터널이 양방향 바이트를 전달한다.
- 잘못된 대상과 연결 실패가 정의된 오류로 끝난다.
- 종료 요청 후 리스너가 새 연결을 받지 않는다.

각 버그 수정은 재현 가능한 회귀 테스트를 포함한다. 시간이나 네트워크 상태에 의존하는 테스트에는 명시적인 제한 시간을 둔다.

테스트 모듈이 약 100줄을 넘으면 본문 파일에 인라인으로 두지 않고 `foo/tests.rs`(디렉터리 모듈이면 `tests.rs`)로 분리하며, 본문에는 `#[cfg(test)] mod tests;`만 남긴다. 그보다 짧은 모듈은 인라인으로 둘 수 있다. 테스트 파일에도 1000줄 상한이 있다. 자세한 기준과 예외 절차는 "함수와 모듈"의 "파일 길이 상한"을 따른다.

## 의존성 기준

새 의존성은 표준 라이브러리나 기존 의존성으로 해결할 수 없는 기능에만 추가한다. PR 설명은 새 크레이트의 역할을 적는다.

`cargo-deny`는 다음 항목을 검사한다.

- 알려진 보안 취약점
- 허용하지 않은 라이선스
- 알 수 없는 Git 의존성
- 같은 크레이트의 중복 버전. 현재 정책은 경고를 표시한다.

기본 기능은 필요한 경우에만 사용한다. 사용하지 않는 기능을 끄면 빌드 시간과 공격 가능한 코드가 줄어든다.

## CI와 병합 기준

이벤트별로 실행되는 러너와 검사는 [CI 실행 범위](development.md#ci)에서 확인한다.

CI는 경계 검사 단계에서 파일 길이 상한을 검사하고, 바로 다음 단계에서 `scripts/tests`의 스크립트 테스트(`python3 -m unittest discover -s scripts/tests`)를 실행한다. 로컬에서는 `verify-pr.py`의 `script-tests` 단계가 같은 일을 한다.

CI가 실패한 PR은 병합하지 않는다. 검사 비활성화, 광범위한 `allow`, 테스트 삭제로 CI를 통과시키지 않는다.

예외가 필요하면 가장 작은 범위에 적용한다. 코드에는 예외 이유를 적고 PR에는 제거 조건을 적는다.
