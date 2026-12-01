"""Tests for the file length check and test-file discovery in check-boundaries.py."""

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "check-boundaries.py"


def load_script():
    spec = importlib.util.spec_from_file_location("check_boundaries", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    # dataclasses look the module up in sys.modules while it executes.
    sys.modules["check_boundaries"] = module
    spec.loader.exec_module(module)
    return module


cb = load_script()


class TempRepo(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name).resolve()

    def write(self, rel: str, lines: int = 1, text: str | None = None) -> Path:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text if text is not None else "// x\n" * lines)
        return path

    def lengths(self, *paths: Path, exceptions=None):
        return cb.check_file_lengths(self.root, list(paths), exceptions)


class FileLengthTests(TempRepo):
    def test_production_file_over_limit_fails(self):
        big = self.write("src/big.rs", 601)
        [violation] = self.lengths(big)
        self.assertEqual(violation.path, big)
        self.assertIn("601 lines", violation.message)
        self.assertIn("600", violation.message)

    def test_production_file_at_limit_passes(self):
        self.assertEqual(self.lengths(self.write("src/ok.rs", 600)), [])

    def test_test_file_limit_is_1000(self):
        over = self.write("tests/over.rs", 1001)
        under = self.write("tests/under.rs", 900)
        self.assertEqual([v.path for v in self.lengths(over, under)], [over])

    def test_test_named_files_use_test_limit(self):
        files = [
            self.write("crates/http-inspector-ui/src/tests.rs", 900),
            self.write("crates/http-inspector-ui/src/layout_tests.rs", 900),
        ]
        self.assertEqual(self.lengths(*files), [])

    def test_allowlist_suppresses_violation(self):
        big = self.write("src/table.rs", 700)
        self.assertEqual(self.lengths(big, exceptions={"src/table.rs": "data table"}), [])
        self.assertEqual(len(self.lengths(big, exceptions={})), 1)

    def test_repository_allowlist_is_empty(self):
        self.assertEqual(cb.FILE_LENGTH_EXCEPTIONS, {})


class UiI18nBoundaryTests(TempRepo):
    def test_inline_pick_in_ui_crate_outside_i18n_fails(self):
        self.write("crates/http-inspector-ui/src/lib.rs", text="mod screen;\nmod i18n;\n")
        screen = self.write(
            "crates/http-inspector-ui/src/screen.rs",
            text="fn f(l: L) { l.pick(\"a\", \"b\"); }\n",
        )
        self.write(
            "crates/http-inspector-ui/src/i18n/mod.rs",
            text="fn g(l: L) { l.pick(\"a\", \"b\"); }\n",
        )
        [violation] = cb.check_ui_i18n_boundary(self.root)
        self.assertEqual(violation.path, screen)
        self.assertIn("crates/http-inspector-ui/src/i18n/", violation.message)

    def test_language_variant_branch_outside_i18n_fails(self):
        self.write("crates/http-inspector-ui/src/lib.rs", text="mod screen;\n")
        self.write(
            "crates/http-inspector-ui/src/screen.rs",
            text="fn f(l: Language) { let _ = Language::Korean; }\n",
        )
        [violation] = cb.check_ui_i18n_boundary(self.root)
        self.assertIn("Language::Korean", violation.message)

    def test_missing_ui_crate_skips_the_rule(self):
        self.assertEqual(cb.check_ui_i18n_boundary(self.root), [])


class CfgTestDiscoveryTests(TempRepo):
    def test_plain_mod_in_cfg_test_file_is_test_file(self):
        self.write("src/lib.rs", text="#[cfg(test)]\nmod tests_root;\n")
        self.write("src/tests_root.rs", text="mod child;\n")
        child = self.write("src/tests_root/child.rs", text="mod grandchild;\n")
        grandchild = self.write("src/tests_root/child/grandchild.rs")
        found = cb.discover_cfg_test_files(self.root / "src")
        self.assertIn(child.resolve(), found)
        self.assertIn(grandchild.resolve(), found)

    def test_plain_mod_in_production_file_is_not_test_file(self):
        self.write("src/lib.rs", text="mod prod;\n")
        prod = self.write("src/prod.rs")
        self.assertNotIn(prod.resolve(), cb.discover_cfg_test_files(self.root / "src"))

    def test_descendant_of_cfg_test_file_gets_test_limit(self):
        self.write("src/lib.rs", text="#[cfg(test)]\nmod suite;\n")
        self.write("src/suite.rs", text="mod part;\n")
        part = self.write("src/suite/part.rs", 900)
        self.assertEqual(self.lengths(part), [])



class AppCrateManifestTests(TempRepo):
    def manifest(self, name: str, deps: str = "", dev_deps: str = "") -> None:
        self.write(
            f"crates/{name}/Cargo.toml",
            text=(
                f'[package]\nname = "{name}"\n\n[dependencies]\n{deps}\n'
                f"[dev-dependencies]\n{dev_deps}\n"
            ),
        )

    def violations(self) -> list[str]:
        self.write("Cargo.toml", text='[workspace]\n\n[package]\nname = "http-proxy"\n')
        return [v.message for v in cb.check_manifest_deps(self.root)]

    def test_root_may_use_optional_ui_dependency(self):
        self.manifest("http-inspector-ui")
        self.write(
            "Cargo.toml",
            text=(
                '[workspace]\n[workspace.dependencies]\nhttp-inspector-ui = { path = "crates/http-inspector-ui" }\n'
                '[package]\nname = "http-proxy"\n[features]\ndefault = ["gui"]\n'
                'gui = ["dep:http-inspector-ui"]\n[dependencies]\n'
                'http-inspector-ui = { workspace = true, optional = true }\n'
            ),
        )
        self.assertEqual(cb.check_manifest_deps(self.root), [])

    def test_app_may_use_backend_crates_and_runtime_dev_deps(self):
        self.manifest(
            "http-inspector-app",
            deps='http-inspector-core = { path = "x" }\nhttp-inspector-exchange = { path = "y" }\n',
            dev_deps="tokio = '1'\n",
        )
        self.manifest("http-inspector-core")
        self.manifest("http-inspector-exchange")
        self.assertEqual(self.violations(), [])

    def test_app_rejects_ui_crates_in_normal_and_dev_deps(self):
        self.manifest(
            "http-inspector-app", deps="eframe = '0.37'\n", dev_deps="egui = '0.37'\n"
        )
        messages = self.violations()
        self.assertTrue(any("eframe" in m and "dependencies" in m for m in messages))
        self.assertTrue(any("egui" in m and "dev-dependencies" in m for m in messages))

    def test_app_rejects_the_root_ui_package(self):
        self.manifest("http-inspector-app", deps='http-proxy = { path = "." }\n')
        [message] = self.violations()
        self.assertIn("http-proxy", message)

    def test_app_source_may_not_use_write_handles(self):
        self.assertIn("crates/http-inspector-app/src", cb.NO_WRITER_CRATE_SRCS)


class SettingsCrateManifestTests(TempRepo):
    manifest = AppCrateManifestTests.manifest
    violations = AppCrateManifestTests.violations

    def test_settings_may_use_file_crate(self):
        self.manifest("http-inspector-settings", deps='http-inspector-file = { path = "f" }\n')
        self.manifest("http-inspector-file")
        self.assertEqual(self.violations(), [])

    def test_settings_rejects_backend_and_ui_workspace_crates(self):
        self.manifest(
            "http-inspector-settings",
            deps='http-inspector-core = { path = "c" }\n',
            dev_deps='http-inspector-app = { path = "a" }\n',
        )
        self.manifest("http-inspector-core")
        self.manifest("http-inspector-app")
        messages = self.violations()
        self.assertTrue(any("http-inspector-core" in m and "`dependencies`" in m for m in messages))
        self.assertTrue(any("http-inspector-app" in m and "dev-dependencies" in m for m in messages))

    def test_settings_rejects_runtime_and_ui_normal_and_dev_deps(self):
        self.manifest(
            "http-inspector-settings",
            deps="tokio = '1'\neframe = '0.37'\n",
            dev_deps="hyper = '1'\negui = '0.37'\n",
        )
        messages = self.violations()
        for name in ("tokio", "eframe", "hyper", "egui"):
            self.assertTrue(any(name in m for m in messages), name)
class StoreCrateManifestTests(TempRepo):
    manifest = AppCrateManifestTests.manifest
    violations = AppCrateManifestTests.violations

    def test_store_may_depend_on_storage_primitives(self):
        self.manifest(
            "http-inspector-store",
            deps='http-inspector-exchange = { path = "x" }\n',
        )
        self.manifest("http-inspector-exchange")
        self.assertEqual(self.violations(), [])

    def test_store_rejects_core_and_ui_dependencies(self):
        self.manifest(
            "http-inspector-store",
            deps='http-inspector-core = { path = "x" }\negui = "0.37"\n',
            dev_deps='hyper = "1"\n',
        )
        self.manifest("http-inspector-core")
        messages = self.violations()
        self.assertTrue(any("http-inspector-core" in m for m in messages))
        self.assertTrue(any("egui" in m for m in messages))
        self.assertTrue(any("hyper" in m for m in messages))

    def test_store_source_may_not_use_write_handles(self):
        self.assertIn("crates/http-inspector-store/src", cb.NO_WRITER_CRATE_SRCS)


class HlsCrateManifestTests(TempRepo):
    manifest = AppCrateManifestTests.manifest
    violations = AppCrateManifestTests.violations

    def test_hls_may_depend_on_store_and_trust(self):
        self.manifest(
            "http-inspector-hls",
            deps='http-inspector-store = { path = "s" }\nhttp-inspector-trust = { path = "t" }\n',
        )
        self.manifest("http-inspector-store")
        self.manifest("http-inspector-trust")
        self.assertEqual(self.violations(), [])

    def test_hls_rejects_core_and_ui_dependencies(self):
        self.manifest(
            "http-inspector-hls",
            deps='http-inspector-core = { path = "c" }\negui = "0.37"\n',
            dev_deps='http-inspector-core = { path = "c" }\neframe = "0.37"\n',
        )
        self.manifest("http-inspector-core")
        messages = self.violations()
        for name in ("http-inspector-core", "egui", "eframe"):
            self.assertTrue(any(name in m for m in messages), name)

    def test_hls_source_may_not_use_write_handles(self):
        self.assertIn("crates/http-inspector-hls/src", cb.NO_WRITER_CRATE_SRCS)


class TrustCrateManifestTests(TempRepo):
    manifest = AppCrateManifestTests.manifest
    violations = AppCrateManifestTests.violations

    def test_trust_may_use_settings_but_not_core(self):
        self.manifest("http-inspector-trust", deps='http-inspector-settings = { path = "s" }\n')
        self.manifest("http-inspector-settings")
        self.assertEqual(self.violations(), [])
        self.manifest("http-inspector-trust", deps='http-inspector-core = { path = "c" }\n')
        self.manifest("http-inspector-core")
        self.assertTrue(any("http-inspector-core" in m for m in self.violations()))

    def test_only_declared_consumers_may_depend_on_trust(self):
        self.manifest("http-inspector-trust")
        for consumer in ("http-inspector-core", "http-inspector-app", "http-inspector-cli"):
            self.manifest(consumer, deps='http-inspector-trust = { path = "t" }\n')
        self.assertEqual(self.violations(), [])
        self.manifest("http-inspector-analysis", deps='http-inspector-trust = { path = "t" }\n')
        self.manifest("http-inspector-interop", dev_deps='http-inspector-trust = { path = "t" }\n')
        messages = self.violations()
        self.assertEqual(sum("may not consume http-inspector-trust" in m for m in messages), 2)


class HostCrateManifestTests(TempRepo):
    manifest = AppCrateManifestTests.manifest
    violations = AppCrateManifestTests.violations

    def test_host_may_use_core_settings_and_trust_but_not_ui(self):
        self.manifest(
            "http-inspector-host",
            deps=(
                'http-inspector-core = { path = "c" }\n'
                'http-inspector-settings = { path = "s" }\n'
                'http-inspector-trust = { path = "t" }\n'
            ),
        )
        for name in ("http-inspector-core", "http-inspector-settings", "http-inspector-trust"):
            self.manifest(name)
        self.assertEqual(self.violations(), [])
        self.manifest("http-inspector-host", deps='egui = "0.37"\n')
        self.assertTrue(any("egui" in m for m in self.violations()))

    def test_host_source_may_not_use_write_handles(self):
        self.assertIn("crates/http-inspector-host/src", cb.NO_WRITER_CRATE_SRCS)

    def test_host_dev_deps_may_not_use_ui(self):
        self.manifest("http-inspector-host", dev_deps='egui = "0.37"\n')
        self.assertTrue(any("egui" in m for m in self.violations()))

class UiCrateManifestTests(TempRepo):
    manifest = AppCrateManifestTests.manifest
    violations = AppCrateManifestTests.violations

    def test_ui_may_only_use_app_service_crate(self):
        self.manifest(
            "http-inspector-ui",
            deps='http-inspector-app = { path = "a" }\n',
            dev_deps='http-inspector-app = { path = "a" }\n',
        )
        self.manifest("http-inspector-app")
        self.assertEqual(self.violations(), [])

    def test_ui_rejects_backend_crates_in_normal_and_dev_deps(self):
        self.manifest(
            "http-inspector-ui",
            deps='http-inspector-core = { path = "c" }\n',
            dev_deps='http-inspector-exchange = { path = "e" }\n',
        )
        self.manifest("http-inspector-core")
        self.manifest("http-inspector-exchange")
        messages = self.violations()
        self.assertTrue(any("http-inspector-core" in m and "`dependencies`" in m for m in messages))
        self.assertTrue(any("http-inspector-exchange" in m and "dev-dependencies" in m for m in messages))


class UiForbiddenApiTests(TempRepo):
    def ui(self, body: str):
        self.write("crates/http-inspector-ui/src/lib.rs", text="mod screen;\n")
        self.write("crates/http-inspector-ui/src/screen.rs", text=body)
        return cb.check_ui_forbidden_apis(self.root)

    def test_direct_and_grouped_uses_fail(self):
        vs = self.ui(
            "use std::{fs, net::{SocketAddr, TcpListener}};\n"
            "use std::thread::spawn;\n"
            "fn f() { tokio::spawn(async {}); }\n"
        )
        self.assertEqual([v.line for v in vs], [1, 1, 2, 3])
        self.assertTrue(all("http-inspector-app" in v.message for v in vs))

    def test_inline_and_aliased_paths_fail(self):
        vs = self.ui(
            "use std::net as n;\nuse std::thread;\nuse std::fs as files;\n"
            "fn f() { n::UdpSocket::bind(a); thread::spawn(|| {}); files::read(p); "
            "std::net::TcpStream::connect(a); }\n"
        )
        self.assertEqual([v.line for v in vs], [3, 4, 4, 4, 4])

    def test_value_types_and_thread_sleep_are_allowed(self):
        self.assertEqual(
            self.ui(
                "use std::net::{IpAddr, SocketAddr};\nuse std::thread;\n"
                "fn f() { thread::sleep(d); let _: SocketAddr = a; }\n"
            ),
            [],
        )

    def test_test_code_and_test_files_are_ignored(self):
        self.write("crates/http-inspector-ui/src/lib.rs", text="mod screen;\n#[cfg(test)]\nmod screen_checks;\n")
        self.write(
            "crates/http-inspector-ui/src/screen.rs",
            text="#[cfg(test)]\nmod tests { use std::fs; }\n",
        )
        self.write("crates/http-inspector-ui/src/screen_checks.rs", text="use tokio::net::TcpListener;\n")
        self.write("crates/http-inspector-ui/src/tests.rs", text="use std::fs;\n")
        self.write("crates/http-inspector-ui/src/x_tests.rs", text="use std::fs;\n")
        self.assertEqual(cb.check_ui_forbidden_apis(self.root), [])

    def test_missing_ui_crate_skips_the_rule(self):
        self.assertEqual(cb.check_ui_forbidden_apis(self.root), [])


if __name__ == "__main__":
    unittest.main()
