"""Tests for the affected-range planning of scripts/verify-pr.py."""

import importlib.util
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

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
