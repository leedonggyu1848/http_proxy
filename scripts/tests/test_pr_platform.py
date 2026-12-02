from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "pr-platform.py"


class PullRequestPlatformTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Script tests")
        self.git("config", "user.email", "tests@example.com")
        self.start = self.commit()

    def git(self, *arguments):
        return subprocess.check_output(
            ["git", *arguments], cwd=self.root, text=True
        ).strip()

    def write(self, path, contents):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(contents, encoding="utf-8")

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-qm", "fixture", "--allow-empty")
        return self.git("rev-parse", "HEAD")

    def classify(self, base, head, *, check=True):
        return subprocess.run(
            [sys.executable, str(SCRIPT), base, head],
            cwd=self.root,
            check=check,
            capture_output=True,
            text=True,
        )

    def test_docs_and_nonplatform_rust_skip_macos(self):
        self.write("README.md", "#[cfg(target_os = \"macos\")]\n")
        self.write("crates/core/src/lib.rs", """
            // #[cfg(unix)]
            /* Example /* nested */ #[cfg(unix)] */
            #[cfg(feature = "windows")]
            #[cfg_attr(test, doc = r#"#[cfg(target_os = "macos")]"#)]
            fn compile() { let unix = true; }
        """)
        self.assertEqual(self.classify(self.start, self.commit()).stdout, "false\n")

    def test_editing_other_lines_in_platform_file_runs_macos(self):
        self.write("src/platform.rs", '#[cfg(target_os = "macos")]\nfn mac() {}\n')
        base = self.commit()
        self.write("src/platform.rs", '#[cfg(target_os = "macos")]\nfn other() {}\n')
        self.assertEqual(self.classify(base, self.commit()).stdout, "true\n")

    def test_adding_or_removing_cfg_runs_macos(self):
        path = "src/platform.rs"
        self.write(path, "fn platform() {}\n")
        plain = self.commit()
        self.write(path, "#[cfg(not(target_os = \"linux\"))]\nfn platform() {}\n")
        platform = self.commit()
        self.assertEqual(self.classify(plain, platform).stdout, "true\n")
        self.write(path, "fn platform() {}\n")
        self.assertEqual(self.classify(platform, self.commit()).stdout, "true\n")

    def test_nested_multiline_cfg_and_macro_run_macos(self):
        cases = [
            '#[cfg(any(all(test, debug_assertions),\n target_family = "unix"))]\n',
            "#[cfg_attr(unix, allow(dead_code))]\n",
            '#[cfg_attr(test, cfg(target_arch = "aarch64"))]\n',
            "fn platform() { cfg!(windows); }\n",
        ]
        for index, source in enumerate(cases):
            with self.subTest(source=source):
                base = self.git("rev-parse", "HEAD")
                self.write(f"src/case_{index}.rs", source)
                self.assertEqual(self.classify(base, self.commit()).stdout, "true\n")

    def test_deleting_cfg_file_with_unusual_name_runs_macos(self):
        path = "src/플랫폼\nfile name.rs"
        self.write(path, "#[cfg(unix)]\nfn platform() {}\n")
        base = self.commit()
        (self.root / path).unlink()
        self.assertEqual(self.classify(base, self.commit()).stdout, "true\n")

    def test_renaming_a_platform_path_runs_macos(self):
        self.write("packaging/config", "package config")
        base = self.commit()
        (self.root / "packaging/config").rename(self.root / "config")
        self.assertEqual(self.classify(base, self.commit()).stdout, "true\n")

    def test_platform_paths_run_macos_without_cfg(self):
        for path in (
            "tests/macos_integration.rs",
            ".github/workflows/other.yml",
            "crates/example/Cargo.toml",
            "Cargo.lock",
            "crates/example/build.rs",
            "packaging/linux/desktop",
            "scripts/package.py",
            "scripts/smoke-package.py",
            "scripts/release-notes.py",
            "rust-toolchain.toml",
            ".cargo/config",
            ".cargo/config.toml",
        ):
            with self.subTest(path=path):
                base = self.git("rev-parse", "HEAD")
                self.write(path, "contents")
                self.assertEqual(self.classify(base, self.commit()).stdout, "true\n")

    def test_merge_diff_ignores_changes_already_in_base(self):
        self.git("switch", "-qc", "pr")
        self.write("README.md", "PR documentation\n")
        self.commit()
        self.git("switch", "-q", "main")
        self.write("src/platform.rs", "#[cfg(unix)]\nfn platform() {}\n")
        self.commit()
        self.git("merge", "-q", "--no-ff", "pr")
        self.assertEqual(self.classify("HEAD^1", "HEAD").stdout, "false\n")

    def test_unavailable_base_fails_classification(self):
        result = self.classify("missing-base", "HEAD", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
