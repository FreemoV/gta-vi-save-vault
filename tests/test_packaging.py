"""Verify what is (and is not) shipped in a portable source archive."""
import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

from scripts import build_source_zip as packager


class SourceArchiveTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        base = Path(self.temp.name)
        self.root = base / "src"
        self.output = base / "dist"
        for name in packager.REQUIRED:
            self._write(name, "placeholder source")

    def _write(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
        return path

    def test_only_runtime_sources_and_public_docs_ship(self):
        self._write("vault/launcher_stats.py", "integration source")
        self._write("web/coast.svg", "<svg xmlns='http://www.w3.org/2000/svg'/>")
        self._write("vault/config.json", "SYNTHETIC_PRIVATE")
        self._write("vault/session.save", "SYNTHETIC_PRIVATE")
        self._write("vault/.hidden.py", "SYNTHETIC_PRIVATE")
        self._write("vault/__pycache__/hidden.py", "SYNTHETIC_PRIVATE")
        self._write("web/user-backup.zip", "SYNTHETIC_PRIVATE")
        self._write(".env", "SYNTHETIC_PRIVATE")
        with patch.object(packager, "ROOT", self.root):
            target = packager.build(self.output)
            first = target.read_bytes()
            self.assertEqual(first, packager.build(self.output).read_bytes())
        with ZipFile(target) as bundle:
            expected = set(packager.REQUIRED) | {"vault/launcher_stats.py", "web/coast.svg"}
            self.assertEqual(set(bundle.namelist()), {f"{packager.PACKAGE}/{f}" for f in expected})
            self.assertIsNone(bundle.testzip())
            self.assertTrue(all(b"SYNTHETIC_PRIVATE" not in bundle.read(n) for n in bundle.namelist()))
        digest = hashlib.sha256(first).hexdigest()
        self.assertEqual(target.with_suffix(".zip.sha256").read_text().split(), [digest, target.name])

    def test_one_missing_runtime_file_aborts(self):
        (self.root / "vault" / "core.py").unlink()
        with patch.object(packager, "ROOT", self.root):
            with self.assertRaises(FileNotFoundError):
                packager.build(self.output)
        self.assertFalse(self.output.exists())

    def test_symlink_source_rejected(self):
        outside = self._write("not-for-release", "SYNTHETIC_PRIVATE")
        link = self.root / "web" / "bad.svg"
        try:
            link.symlink_to(outside)
        except (OSError, NotImplementedError):
            self.skipTest("Symlink creation unavailable")
        with patch.object(packager, "ROOT", self.root):
            with self.assertRaisesRegex(ValueError, "symlink or reparse"):
                packager.build(self.output)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
