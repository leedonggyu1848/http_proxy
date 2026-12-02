"""Tests for step selection in scripts/verify-pr.py."""

import importlib.util
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parent.parent / "verify-pr.py"
spec = importlib.util.spec_from_file_location("verify_pr", SCRIPT)
verify_pr = importlib.util.module_from_spec(spec)
sys.modules["verify_pr"] = verify_pr
spec.loader.exec_module(verify_pr)

P = verify_pr.Package
UI, APP = "http-inspector-ui", "http-inspector-app"
PACKAGES = {
    "http-proxy": P(".", frozenset({UI, APP, "http-inspector-store", "http-inspector-new"})),
    UI: P("crates/http-inspector-ui", frozenset({APP})),
    APP: P("crates/http-inspector-app", frozenset({"http-inspector-store", "http-inspector-exchange"})),
    "http-inspector-store": P("crates/http-inspector-store", frozenset({"http-inspector-exchange"})),
    "http-inspector-exchange": P("crates/http-inspector-exchange", frozenset()),
    "http-inspector-new": P("crates/http-inspector-new", frozenset({"http-inspector-store"})),
}
REEXPORTS = {"http-inspector-exchange"}


def plan(*files):
    return verify_pr.affected_packages(list(files), PACKAGES, REEXPORTS)


def quick(*files):
    return {s.name: s for s in verify_pr.quick_steps("HEAD", list(files), PACKAGES, REEXPORTS)}


class ReleaseStepTest(unittest.TestCase):
    def run_checks(self, *args, diff_check_exit=0):
        def run_step(step, _log_path):
            return diff_check_exit if step.name == "diff-check" else 0

        with (
            tempfile.TemporaryDirectory() as log_dir,
            patch.object(verify_pr.tempfile, "mkdtemp", return_value=log_dir),
            patch.object(verify_pr, "diff_base", return_value="base"),
            patch.object(verify_pr, "load_packages", return_value=PACKAGES),
            patch.object(verify_pr, "changed_files", return_value=["scripts/verify-pr.py"]),
            patch.object(verify_pr, "report_failure"),
            patch.object(verify_pr, "run_step", side_effect=run_step) as run,
            redirect_stdout(StringIO()),
        ):
            code = verify_pr.main(list(args))
        return code, [call.args[0] for call in run.call_args_list]

    def test_release_is_opt_in_in_each_mode(self):
        for mode in ((), ("--quick",), ("--full-quick",)):
            with self.subTest(mode=mode):
                code, selected = self.run_checks(*mode)
                self.assertEqual(code, 0)
                self.assertNotIn("build-release", [step.name for step in selected])

                code, with_release = self.run_checks(*mode, "--release")
                self.assertEqual(code, 0)
                self.assertEqual(with_release[:-1], selected)
                self.assertEqual(with_release[-1].name, "build-release")
                self.assertEqual(with_release[-1].command, ["cargo", "build", "--release"])

    def test_release_respects_keep_going(self):
        code, selected = self.run_checks("--release", diff_check_exit=3)
        self.assertEqual(code, 3)
        self.assertEqual([step.name for step in selected], ["diff-check"])

        code, selected = self.run_checks("--release", "--keep-going", diff_check_exit=3)
        self.assertEqual(code, 3)
        self.assertEqual(selected[-1].name, "build-release")


class AffectedRangeTest(unittest.TestCase):
    def test_backend_change_skips_ui_tests_but_checks_ui(self):
        steps = quick("crates/http-inspector-store/src/x.rs")
        self.assertEqual(steps["test-ui"].skip_reason, "app API unchanged")
        self.assertEqual(steps["clippy-ui"].skip_reason, "app API unchanged")
        self.assertEqual(steps["check-ui"].command[:4], ["cargo", "check", "-p", UI])
        self.assertIn(UI, steps["check-ui"].command)
        self.assertNotIn(UI, steps["test"].command)
        self.assertIn("http-inspector-new", steps["test"].command)
        self.assertIn("--all-features", steps["test"].command)

    def test_app_source_change_runs_ui_tests(self):
        steps = quick("crates/http-inspector-app/src/lib.rs")
        self.assertIsNone(steps["test-ui"].skip_reason)
        self.assertEqual(steps["test-ui"].command[:4], ["cargo", "test", "-p", UI])
        self.assertTrue(steps["check-ui"].skip_reason)

    def test_exchange_change_runs_ui_tests(self):
        # Every package is affected, so the workspace-wide test step covers the UI crate.
        affected, _ = plan("crates/http-inspector-exchange/src/a.rs")
        self.assertIn(UI, affected)
        self.assertIn("--workspace", quick("crates/http-inspector-exchange/src/a.rs")["test"].command)

    def test_ui_change_runs_ui(self):
        affected, reason = plan("crates/http-inspector-ui/src/a.rs")
        self.assertIn(UI, affected)
        self.assertNotIn(APP, affected)
        self.assertIsNone(reason)

    def test_app_test_only_change_keeps_api(self):
        steps = quick("crates/http-inspector-app/tests/t.rs")
        self.assertEqual(steps["test-ui"].skip_reason, "app API unchanged")

    def test_root_tests_only_root(self):
        affected, _ = plan("tests/foo.rs")
        self.assertEqual(affected, {"http-proxy"})

    def test_lock_and_workspace_manifest_run_everything(self):
        for path in ("Cargo.lock", "Cargo.toml", "unknown/file.txt"):
            affected, _ = plan(path)
            self.assertEqual(affected, set(PACKAGES), path)
            self.assertIn("--workspace", quick(path)["clippy"].command)

    def test_docs_only_skips_rust_steps(self):
        steps = quick("docs/a.md", "scripts/b.py", "AGENTS.md")
        self.assertEqual(steps["clippy"].skip_reason, "no Rust-affecting changes")
        self.assertEqual(steps["test"].skip_reason, "no Rust-affecting changes")

    def test_new_crate_needs_no_script_change(self):
        affected, _ = plan("crates/http-inspector-new/src/a.rs")
        self.assertEqual(affected, {"http-inspector-new", "http-proxy"})

    def test_reexports_derived_from_lib(self):
        source = "pub use http_inspector_exchange::*;\npub use http_inspector_store::Foo;\nuse x;\n"
        self.assertEqual(verify_pr.reexported_packages(source), {"http-inspector-exchange", "http-inspector-store"})

    def test_grouped_and_absolute_reexports(self):
        source = "pub use {http_inspector_a as a,\n    http_inspector_b};\npub use ::http_inspector_c;\n"
        self.assertEqual(
            verify_pr.reexported_packages(source),
            {"http-inspector-a", "http-inspector-b", "http-inspector-c"},
        )

    def test_unparseable_reexports_raise_for_full_fallback(self):
        with self.assertRaises(ValueError):
            verify_pr.reexported_packages("pub use something_else::*;\n")

    def test_cross_crate_move_reports_both_crates(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                subprocess.run(["git", "-C", tmp, "-c", "user.name=t", "-c", "user.email=t@t", *args],
                               check=True, capture_output=True)
            git("init", "-q")
            for crate in ("a", "b"):
                (Path(tmp) / f"crates/{crate}/src").mkdir(parents=True)
            (Path(tmp) / "crates/a/src/lib.rs").write_text("fn f() {}\n" * 20)
            git("add", "-A")
            git("commit", "-qm", "base")
            git("mv", "crates/a/src/lib.rs", "crates/b/src/moved.rs")
            original, verify_pr.REPO_ROOT = verify_pr.REPO_ROOT, Path(tmp)
            try:
                files = verify_pr.changed_files("HEAD")
            finally:
                verify_pr.REPO_ROOT = original
        self.assertEqual(files, ["crates/a/src/lib.rs", "crates/b/src/moved.rs"])

    def test_parse_metadata_keeps_workspace_and_dev_dependencies(self):
        root = verify_pr.REPO_ROOT
        metadata = {
            "workspace_members": ["a", "b"],
            "packages": [
                {"id": "a", "name": "a", "manifest_path": str(root / "crates/a/Cargo.toml"),
                 "dependencies": [{"path": str(root / "crates/b"), "kind": "dev"}, {"path": None, "kind": None}]},
                {"id": "b", "name": "b", "manifest_path": str(root / "crates/b/Cargo.toml"), "dependencies": []},
            ],
        }
        packages = verify_pr.parse_metadata(metadata)
        self.assertEqual(packages["a"].dependencies, frozenset({"b"}))
        self.assertEqual(packages["b"].directory, "crates/b")


if __name__ == "__main__":
    unittest.main()
