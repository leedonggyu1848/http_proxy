#!/usr/bin/env bash
# Run the project checks and print one line per step.
# A failing step prints the last 40 lines of its log; full logs stay in target/verify-logs/.
#
# Usage:
#   scripts/verify.sh --docs                     whitespace check of the branch diff
#   scripts/verify.sh -p <crate> [-p <crate>...] [--check-ui] [--deny]
#                                                format, Clippy and tests for the given crates
#   scripts/verify.sh --full [--release]         the full pre-PR verification
set -uo pipefail

usage() {
    sed -n '5,9p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
}

root=$(git rev-parse --show-toplevel) || exit 2
cd "$root" || exit 2
log_dir="$root/target/verify-logs"
mkdir -p "$log_dir"
rm -f "$log_dir"/*.log

mode=""
crates=()
check_ui=false
deny=false
release=false
while [ $# -gt 0 ]; do
    case "$1" in
        --docs | --full) [ -z "$mode" ] || usage; mode=${1#--} ;;
        -p)
            [ $# -ge 2 ] || usage
            [ -z "$mode" ] || [ "$mode" = crates ] || usage
            mode=crates; crates+=("-p" "$2"); shift ;;
        --check-ui) check_ui=true ;;
        --deny) deny=true ;;
        --release) release=true ;;
        -h | --help) usage ;;
        *) usage ;;
    esac
    shift
done
[ -n "$mode" ] || usage

step_number=0
# step <name> <command...>: runs the command with output in a log file.
step() {
    local name=$1
    shift
    step_number=$((step_number + 1))
    local log
    log="$log_dir/$(printf '%02d' "$step_number")-$name.log"
    local start=$SECONDS
    "$@" > "$log" 2>&1
    local status=$?
    local elapsed=$((SECONDS - start))
    if [ "$status" -ne 0 ]; then
        echo "FAIL $name (exit $status, ${elapsed}s) log: ${log#"$root"/}"
        tail -n 40 "$log"
        exit "$status"
    fi
    echo "ok   $name (${elapsed}s)$(test_summary "$log")"
}

# Prints " - N passed" for cargo test logs, nothing for other steps.
test_summary() {
    awk '/^test result:/ { passed += $4; ignored += $8 } END {
        if (NR && (passed || ignored)) printf " - %d passed, %d ignored", passed, ignored }' "$1"
}

diff_check() {
    git diff --check "$(git merge-base origin/main HEAD)" && git diff --check && git diff --cached --check
}

require_cargo_deny() {
    command -v cargo-deny > /dev/null || {
        echo "FAIL deny: cargo-deny is not installed (cargo install --locked cargo-deny)"
        exit 1
    }
}

case "$mode" in
    docs)
        step diff-check diff_check
        ;;
    crates)
        step fmt cargo fmt --all --check
        step clippy cargo clippy "${crates[@]}" --all-targets --all-features -- -D warnings
        step test cargo test "${crates[@]}" --all-features
        if $check_ui; then
            step check-ui cargo check -p http-inspector-ui --all-targets --all-features
        fi
        if $deny; then
            require_cargo_deny
            step deny cargo deny check
        fi
        ;;
    full)
        require_cargo_deny
        step diff-check diff_check
        step fmt cargo fmt --all --check
        step clippy cargo clippy --workspace --all-targets --all-features -- -D warnings
        step test cargo test --workspace --all-features
        step test-no-default cargo test --workspace --exclude http-inspector-ui --no-default-features
        step doc env RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps
        step deny cargo deny check
        if $release; then
            step release cargo build --release
        fi
        ;;
esac
