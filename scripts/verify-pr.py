"""Run the local PR verification steps in order and print a compact summary.

Each step's combined stdout and stderr is written to its own log file in a
fresh temporary directory. A passing step prints a single
`PASS: <step> (<elapsed>s)` line. The first failing step prints its key error
lines, the last lines of its log and the log path, then the script exits with
that step's exit code (or 1) without running later steps. With
`--keep-going` every selected step runs, each failure is reported, and the
script exits with the first failing step's code, so all fmt, clippy, doc and
test errors can be fixed in one pass.

`--quick` limits clippy and test to the packages affected by the diff (changed
packages plus their reverse dependencies) and prints `SKIP: <step> (<reason>)`
for steps it leaves out, such as UI clippy/tests when the app API is unchanged.

Usage:
    python3 scripts/verify-pr.py            # full PR verification
    python3 scripts/verify-pr.py --release  # full verification plus a Release build
    python3 scripts/verify-pr.py --quick    # diff-check, boundaries, script tests, fmt, clippy, test
    python3 scripts/verify-pr.py --quick --keep-going  # report every failing step
    python3 scripts/verify-pr.py --full-quick  # quick steps over the whole workspace
    python3 scripts/verify-pr.py --base origin/main
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
TAIL_LINES = 40
MAX_KEY_LINES = 20
KEY_LINE = re.compile(
    r"^(error|warning)(\[[A-Za-z0-9_]+\])?:"
    r"|^\s+--> "
    r"|panicked at"
    r"|^test .+ FAILED$"
    r"|^test result: FAILED"
    r"|^Diff in "
    r"|^[^:\s]+:\d+: "
    r"|^Traceback "
    r"|^\S*Error: "
)


@dataclass(frozen=True)
class Step:
    name: str
    command: list[str]
    quick: bool
    env: dict[str, str] = field(default_factory=dict)
    skip_reason: str | None = None


@dataclass(frozen=True)
class Package:
    directory: str
    dependencies: frozenset[str]


def parse_metadata(metadata: dict) -> dict[str, Package]:
    """Keep workspace path dependencies, including development dependencies."""
    members = set(metadata["workspace_members"])
    workspace = {package["id"]: package for package in metadata["packages"] if package["id"] in members}
    paths = {str(Path(package["manifest_path"]).parent.resolve()): package["name"] for package in workspace.values()}
    packages = {}
    for package in workspace.values():
        directory = Path(package["manifest_path"]).parent.resolve().relative_to(REPO_ROOT)
        dependencies = frozenset(
            paths[str(Path(dependency["path"]).resolve())]
            for dependency in package["dependencies"]
            if dependency.get("path") and str(Path(dependency["path"]).resolve()) in paths
        )
        packages[package["name"]] = Package(directory.as_posix(), dependencies)
    return packages


def load_packages() -> dict[str, Package]:
    result = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=REPO_ROOT, capture_output=True, text=True, check=True,
    )
    return parse_metadata(json.loads(result.stdout))


def changed_files(base: str) -> list[str]:
    changed = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", "-z", base],
        cwd=REPO_ROOT, capture_output=True, check=True,
    ).stdout.decode().split("\0")
    untracked = subprocess.run(
        ["git", "ls-files", "--others", "--exclude-standard", "-z"],
        cwd=REPO_ROOT, capture_output=True, check=True,
    ).stdout.decode().split("\0")
    return sorted(set(changed + untracked) - {""})


def reexported_packages(source: str) -> set[str]:
    """Packages named in `pub use` statements; raises when none can be found.

    Grouped (`pub use {a as x, b};`) and leading-`::` forms are covered by
    scanning every name inside each statement. An empty result means the
    syntax is not understood, so the caller must not trust the affected range.
    """
    names = {
        crate.replace("_", "-")
        for statement in re.findall(r"^\s*pub use\b[^;]*;", source, re.MULTILINE)
        for crate in re.findall(r"\bhttp_inspector_\w+", statement)
    }
    if not names:
        raise ValueError("no re-exported packages found in the app lib.rs")
    return names


def test_only_app_file(path: str) -> bool:
    return path.startswith("crates/http-inspector-app/tests/") or path.endswith(("/tests.rs", "_tests.rs"))


def reverse_closure(changed: set[str], packages: dict[str, Package]) -> set[str]:
    affected = set(changed)
    while True:
        users = {name for name, package in packages.items() if package.dependencies & affected}
        if users <= affected:
            return affected
        affected |= users


def affected_packages(files: list[str], packages: dict[str, Package], reexports: set[str]) -> tuple[set[str], str | None]:
    changed = set()
    for path in files:
        owners = [(len(package.directory), name) for name, package in packages.items()
                  if package.directory != "." and path.startswith(package.directory + "/")]
        if owners:
            changed.add(max(owners)[1])
        elif path.startswith(("src/", "tests/", "benches/")) or path == "build.rs":
            changed.update(name for name, package in packages.items() if package.directory == ".")
        elif path in {"Cargo.lock", "Cargo.toml", "rust-toolchain.toml", "deny.toml", "rustfmt.toml", "clippy.toml"} or path.startswith(".cargo/"):
            return set(packages), "workspace configuration changed"
        elif path.startswith(("docs/", "scripts/", ".github/", ".agents/", "graphify-out/")) or path.endswith(".md") or path.startswith("LICENSE"):
            continue
        else:
            return set(packages), "unknown path changed"
    affected = reverse_closure(changed, packages)
    app_api_changed = bool(changed & reexports) or any(
        path.startswith("crates/http-inspector-app/") and not test_only_app_file(path)
        for path in files
    )
    if "http-inspector-ui" in affected and "http-inspector-ui" not in changed and not app_api_changed:
        affected.remove("http-inspector-ui")
        return affected, "app API unchanged"
    return affected, None


def quick_steps(base: str, files: list[str], packages: dict[str, Package], reexports: set[str]) -> list[Step]:
    selected = [step for step in steps(base) if step.quick]
    affected, ui_reason = affected_packages(files, packages, reexports)
    ui = "http-inspector-ui"
    if not affected:
        return [*selected[:4],
                Step("clippy", [], True, skip_reason="no Rust-affecting changes"),
                Step("test", [], True, skip_reason="no Rust-affecting changes"),
                Step("check-ui", [], True, skip_reason="no UI dependency affected")]
    if affected == set(packages):
        return selected
    names = sorted(affected - {ui})
    def packages_args() -> list[str]:
        return [arg for name in names for arg in ("-p", name)]
    result = selected[:4]
    if names:
        result.extend([
            Step("clippy", ["cargo", "clippy", *packages_args(), "--all-targets", "--all-features", "--", "-D", "warnings"], True),
            Step("test", ["cargo", "test", *packages_args(), "--all-features"], True),
        ])
    else:
        result.extend([Step("clippy", [], True, skip_reason="no non-UI package affected"),
                       Step("test", [], True, skip_reason="no non-UI package affected")])
    if ui in affected:
        result.extend([
            Step("clippy-ui", ["cargo", "clippy", "-p", ui, "--all-targets", "--all-features", "--", "-D", "warnings"], True),
            Step("test-ui", ["cargo", "test", "-p", ui, "--all-features"], True),
            Step("check-ui", [], True, skip_reason="UI clippy and tests selected"),
        ])
    else:
        reason = ui_reason or "no UI dependency affected"
        result.extend([Step("clippy-ui", [], True, skip_reason=reason), Step("test-ui", [], True, skip_reason=reason)])
        result.append(Step("check-ui", ["cargo", "check", "-p", ui, "--all-targets"], True)
                      if ui_reason else Step("check-ui", [], True, skip_reason=reason))
    return result


def diff_base(requested: str | None) -> str:
    """Return the commit `git diff --check` compares the working tree against.

    Comparing against the merge base with the main branch covers both
    committed and uncommitted changes of the branch; without a reachable base
    the check falls back to uncommitted changes only.
    """
    candidates = [requested] if requested else ["origin/main", "main"]
    for candidate in candidates:
        result = subprocess.run(
            ["git", "merge-base", candidate, "HEAD"],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        if result.returncode == 0:
            return result.stdout.strip()
    if requested:
        raise SystemExit(f"verify-pr: no merge base between {requested} and HEAD")
    return "HEAD"


def steps(base: str) -> list[Step]:
    return [
        Step("diff-check", ["git", "diff", "--check", base], quick=True),
        Step("check-boundaries", [sys.executable, "scripts/check-boundaries.py"], quick=True),
        Step(
            "script-tests",
            [sys.executable, "-m", "unittest", "discover", "-s", "scripts/tests"],
            quick=True,
        ),
        Step("fmt", ["cargo", "fmt", "--all", "--check"], quick=True),
        Step(
            "clippy",
            [
                "cargo", "clippy", "--workspace", "--all-targets", "--all-features",
                "--", "-D", "warnings",
            ],
            quick=True,
        ),
        Step("test", ["cargo", "test", "--workspace", "--all-features"], quick=True),
        Step(
            "cli-only",
            [
                "cargo", "test", "--workspace", "--exclude", "http-inspector-ui",
                "--no-default-features",
            ],
            quick=False,
        ),
        Step(
            "doc",
            ["cargo", "doc", "--workspace", "--all-features", "--no-deps"],
            quick=False,
            env={"RUSTDOCFLAGS": "-D warnings"},
        ),
        Step("deny", ["cargo", "deny", "check"], quick=False),
    ]


def run_step(step: Step, log_path: Path) -> int:
    env = {**os.environ, "CARGO_TERM_COLOR": "never", **step.env}
    with log_path.open("w", encoding="utf-8") as log:
        log.write(f"$ {' '.join(step.command)}\n")
        log.flush()
        try:
            completed = subprocess.run(
                step.command,
                cwd=REPO_ROOT,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=subprocess.STDOUT,
                check=False,
            )
        except FileNotFoundError as error:
            log.write(f"verify-pr: command not found: {error.filename}\n")
            return 127
    return completed.returncode


def report_failure(step: Step, log_path: Path, code: int, elapsed: float) -> None:
    lines = log_path.read_text(encoding="utf-8", errors="replace").splitlines()
    key_lines = [line for line in lines if KEY_LINE.search(line)]
    print(f"FAIL: {step.name} ({elapsed:.1f}s, exit {code})")
    if key_lines:
        print(f"--- key error lines (first {MAX_KEY_LINES}) ---")
        for line in key_lines[:MAX_KEY_LINES]:
            print(line)
    print(f"--- last {TAIL_LINES} log lines ---")
    for line in lines[-TAIL_LINES:]:
        print(line)
    print(f"Full log: {log_path}")


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Run local PR verification steps in order.")
    parser.add_argument(
        "--quick",
        action="store_true",
        help="run diff-check, check-boundaries, script-tests, fmt, clippy and test",
    )
    parser.add_argument("--full-quick", action="store_true", help="run the previous workspace-wide quick checks")
    parser.add_argument("--release", action="store_true", help="add cargo build --release after the selected checks")
    parser.add_argument(
        "--keep-going",
        action="store_true",
        help="run every selected step and report all failures instead of stopping at the first",
    )
    parser.add_argument(
        "--base",
        help="revision whose merge base with HEAD git diff --check compares against "
        "(default: origin/main, then main)",
    )
    return parser.parse_args(argv)


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    args.quick = args.quick or args.full_quick
    base = diff_base(args.base)
    selected = [step for step in steps(base) if step.quick or not args.quick]
    if args.quick and not args.full_quick:
        try:
            if base == "HEAD":
                raise ValueError("merge base unavailable")
            packages = load_packages()
            reexports = reexported_packages((REPO_ROOT / "crates/http-inspector-app/src/lib.rs").read_text())
            selected = quick_steps(base, changed_files(base), packages, reexports)
        except (OSError, subprocess.CalledProcessError, ValueError, KeyError, json.JSONDecodeError) as error:
            print(f"NOTE: affected-range disabled ({error})", flush=True)
    if args.release:
        selected.append(Step("build-release", ["cargo", "build", "--release"], quick=False))
    log_dir = Path(tempfile.mkdtemp(prefix="verify-pr-"))
    started = time.monotonic()
    failures: list[tuple[str, int]] = []
    skipped = 0
    for index, step in enumerate(selected, start=1):
        if step.skip_reason:
            print(f"SKIP: {step.name} ({step.skip_reason})", flush=True)
            skipped += 1
            continue
        log_path = log_dir / f"{index:02d}-{step.name}.log"
        step_started = time.monotonic()
        code = run_step(step, log_path)
        elapsed = time.monotonic() - step_started
        if code != 0:
            report_failure(step, log_path, code, elapsed)
            failures.append((step.name, code if 0 < code < 256 else 1))
            if not args.keep_going:
                return failures[0][1]
            continue
        print(f"PASS: {step.name} ({elapsed:.1f}s)", flush=True)
    mode = "quick" if args.quick or args.full_quick else "full"
    total = time.monotonic() - started
    if failures:
        names = ", ".join(name for name, _ in failures)
        print(f"FAILED: {len(failures)} of {len(selected)} {mode} steps ({names}). Logs: {log_dir}")
        return failures[0][1]
    print(f"OK: {len(selected) - skipped} {mode} steps passed, {skipped} skipped ({total:.1f}s). Logs: {log_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
