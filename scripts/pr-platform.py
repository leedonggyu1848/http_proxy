#!/usr/bin/env python3
"""Decide whether a pull request needs the native macOS quality job."""

import argparse
from collections.abc import Iterator
import re
import subprocess


PLATFORM_PATHS = {
    b"tests/macos_integration.rs",
    b"scripts/package.py",
    b"scripts/smoke-package.py",
    b"scripts/release-notes.py",
    b"rust-toolchain.toml",
    b".cargo/config",
    b".cargo/config.toml",
}
PLATFORM_FILENAMES = {b"Cargo.toml", b"Cargo.lock", b"build.rs"}
PLATFORM_PREFIXES = (b".github/workflows/", b"packaging/")

RUST_TOKEN = re.compile(
    rb"""(?P<ignored>//[^\n]*|(?:br|cr|r)(?P<hashes>\#*)".*?"(?P=hashes)"""
    rb"""|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\\r\n])')"""
    rb"""|(?P<block_comment>/\*)|[a-zA-Z_][a-zA-Z_0-9]*|[^\s]""",
    re.DOTALL,
)
COMMENT_DELIMITER = re.compile(rb"/\*|\*/")


def rust_tokens(source: bytes) -> Iterator[bytes]:
    offset = 0
    while token := RUST_TOKEN.search(source, offset):
        offset = token.end()
        if token.group("block_comment"):
            depth = 1
            for delimiter in COMMENT_DELIMITER.finditer(source, offset):
                depth += 1 if delimiter[0] == b"/*" else -1
                if depth == 0:
                    offset = delimiter.end()
                    break
            else:
                return
        elif not token.group("ignored"):
            yield token[0]


def has_platform_cfg(source: bytes) -> bool:
    tokens = list(rust_tokens(source))
    for index, token in enumerate(tokens):
        if token not in (b"cfg", b"cfg_attr"):
            continue
        opening = index + 1
        if tokens[opening:opening + 1] == [b"!"]:
            opening += 1
        if tokens[opening:opening + 1] != [b"("]:
            continue

        depth = 1
        for condition in tokens[opening + 1:]:
            if condition == b"(":
                depth += 1
            elif condition == b")":
                depth -= 1
            if depth == 0 or (depth == 1 and condition == b","):
                break
            if condition in (b"unix", b"windows") or condition.startswith(b"target_"):
                return True
    return False


def git(*arguments: str) -> bytes:
    return subprocess.check_output(["git", *arguments])


def requires_macos(base: str, head: str) -> bool:
    changes = git("diff", "--raw", "--no-abbrev", "--no-renames", "-z", base, head, "--")
    fields = iter(changes.split(b"\0")[:-1])
    for metadata, path in zip(fields, fields, strict=True):
        if (
            path in PLATFORM_PATHS
            or path.rsplit(b"/", 1)[-1] in PLATFORM_FILENAMES
            or path.startswith(PLATFORM_PREFIXES)
        ):
            return True
        if not path.endswith(b".rs"):
            continue

        # Raw diff records include both object IDs, including for deleted and renamed files.
        old_mode, new_mode, old_blob, new_blob, _ = metadata[1:].split()
        for mode, blob in ((old_mode, old_blob), (new_mode, new_blob)):
            if not mode.startswith(b"100"):
                continue
            if has_platform_cfg(git("cat-file", "blob", blob.decode("ascii"))):
                return True
    return False


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("head")
    args = parser.parse_args()
    print("true" if requires_macos(args.base, args.head) else "false")
