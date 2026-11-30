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
            self.write("src/ui/tests.rs", 900),
            self.write("src/ui/layout_tests.rs", 900),
        ]
        self.assertEqual(self.lengths(*files), [])

    def test_allowlist_suppresses_violation(self):
        big = self.write("src/table.rs", 700)
        self.assertEqual(self.lengths(big, exceptions={"src/table.rs": "data table"}), [])
        self.assertEqual(len(self.lengths(big, exceptions={})), 1)

    def test_repository_allowlist_is_empty(self):
        self.assertEqual(cb.FILE_LENGTH_EXCEPTIONS, {})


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


if __name__ == "__main__":
    unittest.main()
