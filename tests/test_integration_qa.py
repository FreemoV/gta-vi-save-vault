"""Public sample data only: cross-PC restore and archive integrity checks."""
import shutil
import tempfile
import unittest
from pathlib import Path

from vault import core


class PortableRoundTrip(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source = self.root / "source" / "saves"
        self.other = self.root / "other" / "saves"
        self.local = self.root / "archives-a"
        self.cloud_copy = self.root / "archives-b"
        for p in (self.source, self.other, self.local, self.cloud_copy):
            p.mkdir(parents=True)
        self.rel = (Path("1234567890abcdef") /
                    "11111111-2222-4333-8444-555555555555" /
                    "SARC0001~abcdef1234567890" / "v1")
        self.before = {name: ("synthetic-A:" + name).encode() for name in ("0", "1", "blobs", "manifest")}
        self.newer = {name: ("synthetic-B:" + name).encode() for name in self.before}

    def write_set(self, base, data):
        directory = base / self.rel
        directory.mkdir(parents=True, exist_ok=True)
        for name, blob in data.items():
            (directory / name).write_bytes(blob)

    def verify_set(self, base, data):
        self.assertEqual({name: (base / self.rel / name).read_bytes() for name in data}, data)

    def test_round_trip_between_two_independent_vaults(self):
        self.write_set(self.source, self.before)
        self.write_set(self.other, self.newer)
        (self.other / "desktop.ini").write_text("leave intact", encoding="utf-8")
        extra = self.other / self.rel.parents[1] / "SARC0010~abcdef1234567890" / "v1"
        extra.mkdir(parents=True)
        for leaf in self.before:
            (extra / leaf).write_bytes(b"other slot")
        item = core.backup(str(self.source), str(self.local))
        archive = self.local / (item["id"] + ".zip")
        self.assertTrue(archive.is_file())
        self.assertEqual(item["files"], len(self.before))
        received = self.root / "downloaded-copy.zip"
        shutil.copyfile(archive, received)
        imported = core.import_archive(str(self.cloud_copy), str(received))
        self.assertEqual(imported["id"], item["id"])
        # Importing the same archive again must not create another history entry.
        core.import_archive(str(self.cloud_copy), str(received))
        self.assertEqual(len(core.list_snapshots(str(self.cloud_copy))), 1)
        result = core.restore(str(self.other), str(self.cloud_copy), item["id"])
        self.verify_set(self.other, self.before)
        self.assertEqual((self.other / "desktop.ini").read_text(encoding="utf-8"), "leave intact")
        self.assertEqual((extra / "0").read_bytes(), b"other slot")
        previous = result["previousId"]
        self.assertNotEqual(previous, item["id"])
        self.assertEqual({s["id"]: s["kind"] for s in core.list_snapshots(str(self.cloud_copy))}[previous], "pre-restore")
        core.restore(str(self.other), str(self.cloud_copy), previous)
        self.verify_set(self.other, self.newer)
        self.verify_set(self.source, self.before)

    def test_interrupted_download_does_not_change_archive_collection(self):
        self.write_set(self.source, self.before)
        item = core.backup(str(self.source), str(self.local))
        archive = self.local / (item["id"] + ".zip")
        downloaded = self.root / "partial-download.zip"
        data = archive.read_bytes()
        downloaded.write_bytes(data[:len(data)//2])
        with self.assertRaises((ValueError, OSError)):
            core.import_archive(str(self.cloud_copy), str(downloaded))
        self.assertEqual(core.list_snapshots(str(self.cloud_copy)), [])
        self.verify_set(self.source, self.before)


if __name__ == "__main__":
    unittest.main()
