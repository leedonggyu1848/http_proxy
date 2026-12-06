#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH='' cd -- "${SCRIPT_DIR}/.." && pwd)
INSTALL_SH="${REPO_ROOT}/install.sh"
SHELL_BIN="${INSTALL_TEST_SHELL:-sh}"

TMP_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/http-inspector-test.XXXXXX")
cleanup() {
    rm -rf "$TMP_ROOT"
}
trap cleanup EXIT INT TERM

fail() {
    printf 'FAIL: %s\n' "$1" >&2
    exit 1
}

assert_contains() {
    haystack="$1"
    needle="$2"
    label="$3"
    case "$haystack" in
        *"$needle"*) ;;
        *)
            printf 'Expected output to contain: %s\nActual output:\n%s\n' "$needle" "$haystack" >&2
            fail "$label"
            ;;
    esac
}

assert_not_contains() {
    haystack="$1"
    needle="$2"
    label="$3"
    case "$haystack" in
        *"$needle"*)
            printf 'Expected output NOT to contain: %s\nActual output:\n%s\n' "$needle" "$haystack" >&2
            fail "$label"
            ;;
        *) ;;
    esac
}

sha256_file() {
    dir="$1"
    file="$2"
    if command -v sha256sum >/dev/null 2>&1; then
        (cd "$dir" && sha256sum "$file" >"${file}.sha256")
    else
        (cd "$dir" && shasum -a 256 "$file" >"${file}.sha256")
    fi
}

make_archive() {
    release_dir="$1"
    archive_stem="$2"
    version="$3"
    commit="$4"
    target="$5"
    edition_label="$6"

    stage="${TMP_ROOT}/stage/${archive_stem}"
    rm -rf "$stage"
    mkdir -p "$stage" "$release_dir"

    cat >"${stage}/http-proxy" <<EOF
#!/bin/sh
if [ "\${1:-}" = "--version" ] || [ "\${1:-}" = "-V" ]; then
    printf 'http-proxy %s\n' '${version}'
    exit 0
fi
printf 'mock-%s-%s-%s\n' '${edition_label}' '${version}' '${commit}'
EOF
    chmod 755 "${stage}/http-proxy"
    printf 'version=%s\ncommit=%s\ntarget=%s\n' "$version" "$commit" "$target" >"${stage}/BUILD.txt"
    printf 'README\n' >"${stage}/README.md"
    printf 'LICENSE\n' >"${stage}/LICENSE"
    printf 'FONT-LICENSE\n' >"${stage}/FONT-LICENSE.txt"

    tar -czf "${release_dir}/${archive_stem}.tar.gz" -C "${TMP_ROOT}/stage" "$archive_stem"
    sha256_file "$release_dir" "${archive_stem}.tar.gz"
}

detect_host_target() {
    os_name=$(uname -s)
    arch_name=$(uname -m)
    case "${os_name}:${arch_name}" in
        Linux:x86_64) printf 'x86_64-unknown-linux-gnu\n' ;;
        Darwin:arm64 | Darwin:aarch64) printf 'aarch64-apple-darwin\n' ;;
        Darwin:x86_64) printf 'x86_64-apple-darwin\n' ;;
        *) fail "Unsupported test host: ${os_name} ${arch_name}" ;;
    esac
}

TARGET=$(detect_host_target)
MOCK_REPO="${TMP_ROOT}/mock-releases"
mkdir -p "${MOCK_REPO}/releases"
printf 'v0.1.0\n' >"${MOCK_REPO}/latest"

COMMIT_1="1111111111111111111111111111111111111111"
COMMIT_2="2222222222222222222222222222222222222222"
COMMIT_3="3333333333333333333333333333333333333333"

make_archive "${MOCK_REPO}/releases/v0.1.0" "http-proxy-v0.1.0-${TARGET}" "0.1.0" "$COMMIT_1" "$TARGET" "gui"
make_archive "${MOCK_REPO}/releases/v0.1.0" "http-proxy-v0.1.0-cli-${TARGET}" "0.1.0" "$COMMIT_1" "$TARGET" "cli"
make_archive "${MOCK_REPO}/releases/v0.2.0" "http-proxy-v0.2.0-${TARGET}" "0.2.0" "$COMMIT_2" "$TARGET" "gui"
make_archive "${MOCK_REPO}/releases/v0.2.0" "http-proxy-v0.2.0-cli-${TARGET}" "0.2.0" "$COMMIT_2" "$TARGET" "cli"
make_archive "${MOCK_REPO}/releases/nightly" "http-proxy-v0.2.0-${COMMIT_2}-${TARGET}" "0.2.0" "$COMMIT_2" "$TARGET" "gui"
make_archive "${MOCK_REPO}/releases/nightly" "http-proxy-v0.2.0-${COMMIT_2}-cli-${TARGET}" "0.2.0" "$COMMIT_2" "$TARGET" "cli"

PREFIX="${TMP_ROOT}/install/bin"
META_FILE="${TMP_ROOT}/install/share/http-inspector/BUILD.txt"
BASE_URL="file://${MOCK_REPO}"

# 1. Install latest stable (GUI)
out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="$BASE_URL" "$SHELL_BIN" "$INSTALL_SH" --prefix "$PREFIX" 2>&1)
assert_contains "$out" "Installed http-proxy v0.1.0 (gui)" "install latest gui"
[ "$("${PREFIX}/http-proxy" --version)" = "http-proxy 0.1.0" ] || fail "gui version mismatch"
[ "$("${PREFIX}/http-proxy")" = "mock-gui-0.1.0-${COMMIT_1}" ] || fail "gui binary mismatch"
[ -f "$META_FILE" ] || fail "BUILD.txt metadata missing"

# 2. Re-run latest stable (GUI) -> already up to date
out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="$BASE_URL" "$SHELL_BIN" "$INSTALL_SH" --prefix "$PREFIX" 2>&1)
assert_contains "$out" "already up to date" "gui already up to date"

# 3. Switch edition to CLI on same version
out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="$BASE_URL" "$SHELL_BIN" "$INSTALL_SH" --cli --prefix "$PREFIX" 2>&1)
assert_contains "$out" "Switching installed edition from gui to cli" "switch gui to cli"
assert_contains "$out" "Installed http-proxy v0.1.0 (cli)" "install cli"
assert_not_contains "$out" "libgl1" "cli must not print linux gui runtime deps"
[ "$("${PREFIX}/http-proxy")" = "mock-cli-0.1.0-${COMMIT_1}" ] || fail "cli binary mismatch"

# 4. Re-run CLI -> already up to date
out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="$BASE_URL" "$SHELL_BIN" "$INSTALL_SH" --cli --prefix "$PREFIX" 2>&1)
assert_contains "$out" "already up to date" "cli already up to date"

# 5. Pin specific version (--version v0.2.0)
out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="$BASE_URL" "$SHELL_BIN" "$INSTALL_SH" --version v0.2.0 --prefix "$PREFIX" 2>&1)
assert_contains "$out" "Installed http-proxy v0.2.0 (gui)" "install pinned v0.2.0"
[ "$("${PREFIX}/http-proxy" --version)" = "http-proxy 0.2.0" ] || fail "v0.2.0 version mismatch"

# 6. Nightly install, re-run (same commit -> already up to date), new commit -> update
out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="$BASE_URL" "$SHELL_BIN" "$INSTALL_SH" --nightly --prefix "$PREFIX" 2>&1)
assert_contains "$out" "unverified development prereleases" "nightly warning"
assert_contains "$out" "Installed http-proxy v0.2.0 (nightly ${COMMIT_2}) (gui)" "nightly install"

out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="$BASE_URL" "$SHELL_BIN" "$INSTALL_SH" --nightly --prefix "$PREFIX" 2>&1)
assert_contains "$out" "already up to date" "nightly same commit already up to date"

rm -f "${MOCK_REPO}/releases/nightly/"*
make_archive "${MOCK_REPO}/releases/nightly" "http-proxy-v0.2.0-${COMMIT_3}-${TARGET}" "0.2.0" "$COMMIT_3" "$TARGET" "gui"
make_archive "${MOCK_REPO}/releases/nightly" "http-proxy-v0.2.0-${COMMIT_3}-cli-${TARGET}" "0.2.0" "$COMMIT_3" "$TARGET" "cli"

out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="$BASE_URL" "$SHELL_BIN" "$INSTALL_SH" --nightly --prefix "$PREFIX" 2>&1)
assert_contains "$out" "Installed http-proxy v0.2.0 (nightly ${COMMIT_3}) (gui)" "nightly updated commit"
[ "$("${PREFIX}/http-proxy")" = "mock-gui-0.2.0-${COMMIT_3}" ] || fail "nightly updated binary mismatch"

# 7. Checksum mismatch must fail and leave existing binary intact
BAD_REPO="${TMP_ROOT}/bad-checksum"
mkdir -p "${BAD_REPO}/releases/v0.9.0"
make_archive "${BAD_REPO}/releases/v0.9.0" "http-proxy-v0.9.0-${TARGET}" "0.9.0" "$COMMIT_1" "$TARGET" "gui"
printf '0000000000000000000000000000000000000000000000000000000000000000  http-proxy-v0.9.0-%s.tar.gz\n' "$TARGET" \
    >"${BAD_REPO}/releases/v0.9.0/http-proxy-v0.9.0-${TARGET}.tar.gz.sha256"

if out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="file://${BAD_REPO}" "$SHELL_BIN" "$INSTALL_SH" --version v0.9.0 --prefix "$PREFIX" 2>&1); then
    fail "checksum mismatch unexpectedly succeeded"
fi
assert_contains "$out" "Checksum verification failed" "checksum mismatch error message"
[ "$("${PREFIX}/http-proxy")" = "mock-gui-0.2.0-${COMMIT_3}" ] || fail "existing binary modified after checksum failure"

# 8. Missing asset (0 matches) must fail and leave existing binary intact
EMPTY_REPO="${TMP_ROOT}/empty-assets"
mkdir -p "${EMPTY_REPO}/releases/v0.9.1"
if out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="file://${EMPTY_REPO}" "$SHELL_BIN" "$INSTALL_SH" --version v0.9.1 --prefix "$PREFIX" 2>&1); then
    fail "missing asset unexpectedly succeeded"
fi
assert_contains "$out" "No matching gui archive" "missing asset error message"
[ "$("${PREFIX}/http-proxy")" = "mock-gui-0.2.0-${COMMIT_3}" ] || fail "existing binary modified after missing asset"

# 9. Multiple matching assets (>1 matches) must fail and leave existing binary intact
DUP_REPO="${TMP_ROOT}/dup-assets"
mkdir -p "${DUP_REPO}/releases/nightly"
make_archive "${DUP_REPO}/releases/nightly" "http-proxy-v0.2.0-${COMMIT_1}-${TARGET}" "0.2.0" "$COMMIT_1" "$TARGET" "gui"
make_archive "${DUP_REPO}/releases/nightly" "http-proxy-v0.2.0-${COMMIT_2}-${TARGET}" "0.2.0" "$COMMIT_2" "$TARGET" "gui"
if out=$(HTTP_INSPECTOR_INSTALL_BASE_URL="file://${DUP_REPO}" "$SHELL_BIN" "$INSTALL_SH" --nightly --prefix "$PREFIX" 2>&1); then
    fail "multiple assets unexpectedly succeeded"
fi
assert_contains "$out" "Multiple matching gui archives" "multiple assets error message"
[ "$("${PREFIX}/http-proxy")" = "mock-gui-0.2.0-${COMMIT_3}" ] || fail "existing binary modified after duplicate assets"

# 10. Unsupported platform must fail and leave existing binary intact
FAKE_BIN="${TMP_ROOT}/fake-bin"
mkdir -p "$FAKE_BIN"
cat >"${FAKE_BIN}/uname" <<'EOF'
#!/bin/sh
case "${1:-}" in
    -s) printf 'FreeBSD\n' ;;
    -m) printf 'riscv64\n' ;;
    *) printf 'FreeBSD\n' ;;
esac
EOF
chmod 755 "${FAKE_BIN}/uname"
if out=$(PATH="${FAKE_BIN}:${PATH}" HTTP_INSPECTOR_INSTALL_BASE_URL="$BASE_URL" "$SHELL_BIN" "$INSTALL_SH" --prefix "$PREFIX" 2>&1); then
    fail "unsupported platform unexpectedly succeeded"
fi
assert_contains "$out" "Unsupported platform" "unsupported platform error message"
[ "$("${PREFIX}/http-proxy")" = "mock-gui-0.2.0-${COMMIT_3}" ] || fail "existing binary modified after unsupported platform"

# 11. Uninstall removes binary and metadata, keeps user data reminder
out=$("$SHELL_BIN" "$INSTALL_SH" --uninstall --prefix "$PREFIX" 2>&1)
assert_contains "$out" "Removed ${PREFIX}/http-proxy" "uninstall removed binary"
assert_contains "$out" "Remove CA" "uninstall CA reminder"
[ ! -e "${PREFIX}/http-proxy" ] || fail "binary still exists after uninstall"
[ ! -e "$META_FILE" ] || fail "metadata still exists after uninstall"

printf 'All install.sh tests passed (%s, %s).\n' "$SHELL_BIN" "$TARGET"
