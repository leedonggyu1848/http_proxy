from contextlib import chdir
from datetime import date
import importlib.util
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).with_name("prepare-release.py")
PUBLISH = SCRIPT.with_name("publish-release.sh").resolve()
SPEC = importlib.util.spec_from_file_location("prepare_release", SCRIPT)
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)
REPO = "owner/repo"
DAY = date(2026, 12, 6)
CHANGELOG = b"# Changes\n\n## [Unreleased]\n\n### Fixed\n\n- Keep  two spaces.\n\n## [0.1.0] - 2026-12-05\n\n- First release.\n\n[ref]: https://example.com\n"
MANIFEST = b'''[package]
name = "example"
version.workspace = true

[workspace]
members = ["fixed"]

[workspace.package]
version = "0.1.0" # shared

[dependencies]
fixed = { path = "fixed" }
'''


def pull(sha, *labels, bot=False):
    return {
        "number": 2 if bot else 1,
        "merge_commit_sha": sha,
        "merged_at": "2026-12-06T00:00:00Z",
        "user": {"login": release.BOT if bot else "contributor"},
        "base": {"ref": "main"},
        "head": {"ref": release.BRANCH if bot else "feature", "repo": {"full_name": REPO}},
        "labels": [{"name": label} for label in labels],
    }


class ReleaseTests(unittest.TestCase):
    def test_highest_change_since_release_controls_bump(self):
        with self.assertRaisesRegex(ValueError, "requires a stable 0.x"):
            release.next_version("1.2.3", 1)
        none = pull("none", "release:none", "documentation")
        patch_pr = pull("patch", "release:patch")
        minor = pull("minor", "release:minor")
        self.assertIsNone(release.next_version("0.1.4", release.release_bump([none], REPO)))
        self.assertEqual(release.next_version("0.1.4", release.release_bump([patch_pr, none], REPO)), "0.1.5")
        self.assertEqual(release.next_version("0.1.4", release.release_bump([minor, patch_pr], REPO)), "0.2.0")
        for labels in [[], ["release:major"], ["release:none", "release:patch"],
                       ["release:patch", "Release:minor"]]:
            with self.subTest(labels=labels), self.assertRaisesRegex(ValueError, "exactly one valid"):
                release.release_bump([pull("bad", *labels)], REPO)
        with self.assertRaisesRegex(ValueError, "must use release:none"):
            release.release_bump([pull("bot", "release:patch", bot=True)], REPO)

    def test_only_exact_merges_to_main_count(self):
        merged = pull("main-sha", "release:patch")
        wrong_base = {**merged, "base": {"ref": "other"}}
        open_pr = {**merged, "merged_at": None}
        unmerged_commit = {**merged, "merge_commit_sha": "other-sha"}
        with patch.object(release, "records", return_value=[merged, wrong_base, open_pr, unmerged_commit]):
            self.assertEqual(release.merged_prs(REPO, ["main-sha"]), [merged])

    def test_changelog_moves_prose_without_rewriting_it(self):
        expected = CHANGELOG.replace(b"## [Unreleased]\n", b"## [Unreleased]\n\n## [0.1.1] - 2026-12-06\n")
        self.assertEqual(release.finalize_changelog(CHANGELOG, "0.1.1", DAY), expected)
        self.assertEqual(release.release_date(expected, "0.1.1"), DAY)
        with self.assertRaisesRegex(ValueError, "already has a heading"):
            release.finalize_changelog(expected, "0.1.1", DAY)
        for tail in [b"", b"## [0.1.0] - 2026-12-05\n- Old note\n", b"[ref]: https://example.com\n"]:
            with self.subTest(tail=tail), self.assertRaisesRegex(ValueError, "no release notes"):
                release.finalize_changelog(b"## [Unreleased]\n\n" + tail, "0.1.1", DAY)

    def test_none_does_not_open_a_pr(self):
        with patch.object(release, "open_preparation", return_value=None), \
             patch.object(release, "prepare_files") as prepare_files, \
             patch.object(release, "api") as api:
            release.prepare(REPO, None, {})
        prepare_files.assert_not_called()
        api.assert_not_called()

    def test_dispatch_skips_active_and_successful_runs_and_retries_failed_runs(self):
        tag, sha = "v0.1.1", "merge-sha"
        exact = {"head_branch": tag, "head_sha": sha, "event": "workflow_dispatch", "html_url": "ci/run/2"}
        other = {**exact, "head_sha": "other-sha", "status": "queued", "conclusion": None}
        for status, conclusion, should_dispatch in [("queued", None, False),
                                                    ("completed", "success", False),
                                                    ("completed", "failure", True)]:
            with self.subTest(status=status, conclusion=conclusion), \
                 patch.object(release, "api", return_value=[{"workflow_runs": [
                     other, {**exact, "status": status, "conclusion": conclusion},
                 ]}]), patch.object(release.subprocess, "run") as run:
                release.dispatch_ci(REPO, tag, sha)
                if should_dispatch:
                    run.assert_called_once_with(["gh", "workflow", "run", "ci.yml", "--repo", REPO,
                                                 "--ref", tag], check=True)
                else:
                    run.assert_not_called()


class ScratchRepositoryTests(unittest.TestCase):
    def setUp(self):
        scratch = self.enterContext(TemporaryDirectory())
        self.enterContext(chdir(scratch))
        self.git = release.git
        self.git("init", "--quiet", "-b", "main")
        self.git("config", "user.name", "Release fixture")
        self.git("config", "user.email", "release@example.com")
        self.git("config", "commit.gpgsign", "false")
        Path("Cargo.toml").write_bytes(MANIFEST)
        Path("src").mkdir()
        Path("src/main.rs").write_text("fn main() {}\n")
        Path("fixed/src").mkdir(parents=True)
        Path("fixed/src/lib.rs").touch()
        Path("fixed/Cargo.toml").write_text('[package]\nname = "fixed"\nversion = "2.3.4"\n')
        Path("scripts").mkdir()
        Path("scripts/package.sh").write_text('test "$1:$REF_TYPE:$REF_NAME" = "--validate:tag:v0.1.1"\n')
        Path("CHANGELOG.md").write_bytes(CHANGELOG)
        subprocess.run(["cargo", "generate-lockfile", "--offline"], check=True, capture_output=True)
        self.original = self.commit("feat: Record a bug fix")

    def commit(self, message):
        self.git("add", "--all")
        self.git("commit", "--quiet", "-m", message)
        return self.git("rev-parse", "HEAD")

    def test_workspace_update_preserves_fixed_versions_and_promotes_exact_merge(self):
        release.prepare_files("0.1.1", DAY)
        self.assertEqual(Path("Cargo.toml").read_bytes(), MANIFEST.replace(b'"0.1.0"', b'"0.1.1"'))
        lock = tomllib.loads(Path("Cargo.lock").read_text())
        self.assertEqual({pkg["name"]: pkg["version"] for pkg in lock["package"]},
                         {"example": "0.1.1", "fixed": "2.3.4"})
        merged = self.commit("chore: Prepare the next release")
        Path("README.md").write_text("Merged after the preparation PR\n")
        head = self.commit("docs: Clarify setup")
        history = [head, merged, self.original]
        prs = [pull(merged, "release:none", bot=True), pull(self.original, "release:patch")]
        with patch.object(release, "ensure_tag") as tag, patch.object(release, "dispatch_ci") as ci:
            release.promote(REPO, history, prs, "0.1.0", "0.1.1")
            tag.assert_called_once_with("v0.1.1", merged)
            ci.assert_called_once_with(REPO, "v0.1.1", merged)
            self.git("restore", "--worktree", "--", *release.FILES)
            with self.assertRaisesRegex(ValueError, "expected 0.2.0 from its first parent"):
                release.promote(REPO, history, [prs[0], pull(self.original, "release:minor")], "0.1.0", "0.1.1")
            release.prepare_files("0.1.1", DAY)
            changelog = Path("CHANGELOG.md")
            changelog.write_bytes(changelog.read_bytes().replace(b"Keep  two spaces.", b"Stale note."))
            stale = self.commit("chore: Prepare stale release notes")
            with self.assertRaisesRegex(ValueError, "CHANGELOG.md differs"):
                release.promote(REPO, [stale, self.original], [pull(stale, "release:none", bot=True), prs[1]],
                                "0.1.0", "0.1.1")
            tag.assert_called_once()

    def test_preparation_push_can_resume_without_replacing_the_commit(self):
        with TemporaryDirectory() as remote:
            self.git("init", "--quiet", "--bare", remote)
            self.git("remote", "add", "origin", remote)
            bot_pull = {**pull("not-merged", bot=True), "html_url": "prs/2"}
            with patch.object(release, "open_preparation", return_value=None), \
                 patch.object(release, "api", side_effect=subprocess.CalledProcessError(1, "gh")):
                with self.assertRaises(subprocess.CalledProcessError):
                    release.prepare(REPO, "0.1.1", {})
            ref = f"refs/remotes/origin/{release.BRANCH}"
            orphan = self.git("rev-parse", ref)
            self.git("checkout", "--detach", self.original)
            with patch.object(release, "open_preparation", return_value=None), \
                 patch.object(release, "api", return_value=bot_pull) as api:
                release.prepare(REPO, "0.1.1", {})
                self.assertEqual(api.call_args_list[0].args, (REPO, "pulls"))
                self.assertEqual(api.call_args_list[1].kwargs["data"], {"labels": ["release:none"]})
            self.assertEqual(self.git("rev-parse", ref), orphan)

    def test_publish_recovery_keeps_unverified_assets_in_the_draft(self):
        with TemporaryDirectory() as remote:
            self.git("init", "--quiet", "--bare", remote)
            self.git("remote", "add", "origin", remote)
            release.ensure_tag("v0.1.1", self.original)
            expected = ["app.tar.gz", "app.tar.gz.sha256"]
            Path("dist").mkdir()
            for name in expected:
                (Path("dist") / name).touch()
            Path("bin").mkdir()
            gh = Path("bin/gh")
            gh.write_text('''#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys

args = sys.argv[1:]
log = Path("requests")
requests = log.read_text().splitlines()
if args == ["api", "--paginate", "--slurp", "repos/owner/repo/releases?per_page=100"]:
    print(json.dumps([[{"id": 42, "draft": True, "tag_name": "v0.1.1"}]]))
    action = "get_release"
elif args == ["api", "--paginate", "--slurp", "repos/owner/repo/releases/42/assets?per_page=100"]:
    key = "AFTER_UPLOAD" if "upload" in requests else "BEFORE_UPLOAD"
    assets = [{"name": name, "state": "uploaded"} for name in json.loads(os.environ[key])]
    print(json.dumps([[asset] for asset in assets]))
    action = "get_assets"
elif args == ["release", "upload", "v0.1.1", "dist/app.tar.gz", "dist/app.tar.gz.sha256", "--clobber"]:
    action = "upload"
elif args == ["api", "--method", "PATCH", "repos/owner/repo/releases/42", "-F", "draft=false", "--silent"]:
    action = "publish"
else:
    raise SystemExit(f"Unexpected CLI arguments: {args}")
log.write_text("\\n".join([*requests, action]) + "\\n")
''')
            gh.chmod(0o755)
            draft = [expected[0]]
            extra = "unsigned-extra.txt"
            for before, after, operations, error in [
                (draft, expected, ["upload", "get_assets", "publish"], None),
                (draft + [extra], expected + [extra], [], "has unexpected assets"),
                (draft, expected + [extra], ["upload", "get_assets"], "does not contain exactly"),
                (draft, draft, ["upload", "get_assets"], "does not contain exactly"),
            ]:
                with self.subTest(before=before, after=after):
                    log = Path("requests")
                    log.write_text("")
                    result = subprocess.run(["bash", str(PUBLISH), "dist"], capture_output=True, text=True, env={
                        **os.environ,
                        "GH_REPO": REPO,
                        "RELEASE_TAG": "v0.1.1",
                        "PATH": f"{gh.parent.resolve()}{os.pathsep}{os.environ['PATH']}",
                        "BEFORE_UPLOAD": json.dumps(before),
                        "AFTER_UPLOAD": json.dumps(after),
                    })
                    self.assertEqual(result.returncode, 0 if error is None else 1, result.stderr)
                    self.assertEqual(log.read_text().splitlines(), ["get_release", "get_assets", *operations])
                    if error:
                        self.assertIn(error, result.stderr)

    def test_tag_creation_can_resume_and_never_moves_a_tag(self):
        with TemporaryDirectory() as remote:
            self.git("init", "--quiet", "--bare", remote)
            self.git("remote", "add", "origin", remote)
            release.ensure_tag("v0.1.1", self.original)
            release.ensure_tag("v0.1.1", self.original)
            self.git("tag", "-a", "v0.1.2", "-m", "Annotated fixture")
            self.git("push", "origin", "refs/tags/v0.1.2")
            release.ensure_tag("v0.1.2", self.original)
            Path("README.md").write_text("Another commit\n")
            later = self.commit("docs: Add a readme")
            with self.assertRaisesRegex(ValueError, "points to .* expected"):
                release.ensure_tag("v0.1.1", later)
            self.assertEqual(self.git("ls-remote", "origin", "refs/tags/v0.1.1").split()[0], self.original)


if __name__ == "__main__":
    unittest.main()
