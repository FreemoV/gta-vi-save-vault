import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from vault import core


class VaultEngine(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.s = self.root / "save-area"
        self.v = self.root / "cloud-area"
        self.s.mkdir()

    def put(self, rel, data=b"game progress"):
        p = self.s / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
        return p

    def snapshot(self):
        return core.backup(self.s, self.v)

    def test_windows_path_and_handle_ctime_mismatch_is_not_content_change(self):
        from types import SimpleNamespace
        expected = dict(st_dev=1, st_ino=5, st_size=15, st_mtime_ns=100, st_ctime_ns=20)
        initial = SimpleNamespace(**expected)
        opened = SimpleNamespace(**{**expected, "st_ctime_ns": 10})
        self.assertTrue(core._same_open_identity(initial, opened, windows=True))
        self.assertFalse(core._same_open_identity(initial, opened, windows=False))
        self.assertNotEqual(core._stable(initial), core._stable(opened))
        for field in ("st_dev", "st_ino", "st_size", "st_mtime_ns"):
            with self.subTest(field=field):
                suspect = SimpleNamespace(**{**vars(opened), field: 999})
                self.assertFalse(core._same_open_identity(initial, suspect, windows=True))

    def test_generic_selection_and_size(self):
        a = self.put("slot1.sav", b"A" * 17)
        self.put("SGTA60001.bak", b"B" * 5)
        self.put("settings.json", b"do not copy")
        self.put("launcher.exe", b"not game data")
        self.put("other/cache.sav", b"no recursion")
        r = self.snapshot()
        self.assertEqual((r["files"], r["bytes"]), (2, 22))
        self.assertFalse(r["unchanged"])
        self.assertEqual({x["name"] for x in core.preview(self.s)}, {"slot1.sav", "SGTA60001.bak"})
        # mtime-only changes must not create another archive.
        os.utime(a, ns=(a.stat().st_atime_ns, a.stat().st_mtime_ns + 2_000_000_000))
        same = core.backup_after_exit(self.s, self.v)
        self.assertTrue(same["unchanged"])
        self.assertEqual(same["id"], r["id"])
        self.put("slot1.sav", b"more progress")
        self.assertEqual(core.backup_after_exit(self.s, self.v)["kind"], "after-exit")
        self.assertEqual(len(core.list_snapshots(self.v)), 2)

    def test_empty_clean_destination_and_noop(self):
        self.put("Slot1.save")
        m = self.snapshot()
        fresh = self.root / "fresh"; fresh.mkdir()
        result = core.restore(fresh, self.v, m["id"])
        self.assertEqual(result["changedFiles"], 1)
        self.assertNotIn("previousId", result)
        self.assertEqual((fresh / "Slot1.save").read_bytes(), b"game progress")
        self.assertTrue(core.restore(fresh, self.v, m["id"])["unchanged"])
        self.assertEqual(len(core.list_snapshots(self.v)), 1)

    def test_reject_empty_and_broad_overlapping_roots(self):
        with self.assertRaises(core.VaultError):
            self.snapshot()
        self.put("save.sav")
        with self.assertRaises(core.VaultError):
            core.backup(self.s, self.s / "archives")
        self.assertFalse((self.s / "archives").exists())
        with self.assertRaises(core.VaultError):
            core.backup(self.s, self.root)
        with self.assertRaises(core.VaultError):
            core.backup(Path.home(), self.v)

    def test_fail_closed_on_concurrent_saved_content(self):
        p = self.put("slot1.sav")
        original = core._archive
        def mutate_after_staging(*a, **k):
            m = original(*a, **k); p.write_bytes(b"newest user progress"); return m
        with mock.patch.object(core, "_archive", side_effect=mutate_after_staging):
            with self.assertRaises(core.VaultError):
                self.snapshot()
        self.assertEqual(p.read_bytes(), b"newest user progress")
        self.assertEqual(list(self.v.glob("*.zip")), [])

    def test_ordinary_write_error_rolls_back_first_file_and_keeps_safety_copy(self):
        self.put("a.sav", b"old-A"); self.put("b.sav", b"old-B")
        m = self.snapshot()
        self.put("a.sav", b"new-A"); self.put("b.sav", b"new-B")
        self.put("c.sav", b"other")
        original = core._no_replace
        interrupted = False
        def fail_second(source, dest):
            nonlocal interrupted
            if not interrupted and dest == self.s / "b.sav":
                interrupted = True
                raise OSError("Simulated storage error")
            original(source, dest)
        with mock.patch.object(core, "_no_replace", side_effect=fail_second):
            with self.assertRaises(OSError):
                core.restore(self.s, self.v, m["id"])
        self.assertEqual((self.s / "a.sav").read_bytes(), b"new-A")
        self.assertEqual((self.s / "b.sav").read_bytes(), b"new-B")
        self.assertEqual((self.s / "c.sav").read_bytes(), b"other")
        self.assertEqual(core.list_snapshots(self.v)[0]["kind"], "pre-restore")

    def test_symbolic_link_and_hard_link_not_backed_up(self):
        outside = self.root / "not-save.txt"; outside.write_text("untouched")
        try:
            (self.s / "slot1.sav").symlink_to(outside)
        except (OSError, NotImplementedError):
            self.skipTest("Creating symbolic links is not permitted by this OS.")
        with self.assertRaises(core.VaultError):
            self.snapshot()
        (self.s / "slot1.sav").unlink()
        os.link(outside, self.s / "slot1.sav")
        with self.assertRaises(core.VaultError):
            self.snapshot()

    def test_member_filter_rejects_non_save_paths(self):
        for name in ("../outside.sav", "/absolute.sav", "sub/slot.sav", "slot.sav:stream", "NUL.sav",
                     "CON.sav.bak", "settings.json", "launcher.exe", "data\\slot.sav", ".sav", ""):
            with self.subTest(name=name):
                self.assertIsNone(core._shape(name))
        self.assertEqual(core._shape("Слот 1.sav"), "generic")

    def test_immutable_import_id_conflict(self):
        self.put("slot1.sav", b"A")
        item = self.snapshot()
        other = self.root / "other-vault"
        path = self.v / (item["id"] + ".zip")
        first = core.import_archive(other, path)
        self.assertFalse(first["unchanged"])
        self.assertTrue(core.import_archive(other, path)["unchanged"])
        # A partial existing cloud transfer with the same name must not be overwritten.
        received = other / path.name
        received.write_bytes(b"pending transfer")
        with self.assertRaises(core.VaultError):
            core.import_archive(other, path)
        self.assertEqual(received.read_bytes(), b"pending transfer")

    def test_declared_hash_corruption_cannot_reach_target(self):
        import json, zipfile
        self.put("slot1.sav", b"source-A")
        m = self.snapshot(); p = self.v / (m["id"] + ".zip")
        with zipfile.ZipFile(p) as z:
            desc = z.read("manifest.json")
        # A structurally valid but damaged/mismatched export; same length, different data.
        with zipfile.ZipFile(p, "w") as z:
            z.writestr("data/slot1.sav", b"source-B")
            z.writestr("manifest.json", desc)
        self.put("slot1.sav", b"current-unrelated")
        with self.assertRaises(core.VaultError):
            core.restore(self.s, self.v, m["id"])
        self.assertEqual((self.s/"slot1.sav").read_bytes(), b"current-unrelated")

    def test_unavailable_cloud_entry_is_not_silently_counted_as_a_good_backup(self):
        self.put("slot.sav", b"A")
        m = self.snapshot()
        broken = core._new_id(core._utc())
        (self.v / (broken + ".zip")).write_bytes(b"partial")
        status = core.list_snapshot_status(self.v)
        self.assertEqual(status["unavailable"], 1)
        self.assertEqual([x["id"] for x in status["snapshots"]], [m["id"]])

    def test_incomplete_or_unknown_native_container_is_never_partial_backup(self):
        pre = "1234567890abcdef/11111111-2222-4333-8444-555555555555/SARC0001~abcdef1234567890"
        self.put(pre+"/v1/0")
        with self.assertRaises(core.VaultError):
            self.snapshot()
        for leaf in ("1","blobs","manifest"):
            self.put(pre+"/v1/"+leaf)
        m = self.snapshot()
        self.assertEqual(m["files"],4)
        self.put(pre+"/v1/new-format-metadata")
        with self.assertRaises(core.VaultError):
            self.snapshot()

    def test_newer_native_versions_do_not_fake_successful_restore(self):
        pre = "1234567890abcdef/11111111-2222-4333-8444-555555555555/Player~abcdef1234567890"
        for leaf in core._LEAVES:
            self.put(pre+"/v1/"+leaf, b"A")
        m = self.snapshot()
        for leaf in core._LEAVES:
            self.put(pre+"/v2/"+leaf, b"B")
        with self.assertRaises(core.VaultError):
            core.restore(self.s,self.v,m["id"])
        self.assertEqual((self.s/pre/"v2"/"0").read_bytes(), b"B")
        self.assertEqual(len(core.list_snapshots(self.v)),1)

    def test_small_bounds_are_enforced_without_large_allocations(self):
        self.put("a.sav", b"size-limit")
        with mock.patch.object(core, "MAX_FILE", 4):
            with self.assertRaises(core.VaultError):
                self.snapshot()
        with mock.patch.object(core, "MAX_TOTAL", 4):
            with self.assertRaises(core.VaultError):
                self.snapshot()

    def test_profile_mismatch_never_rewrites_profile_ids(self):
        import shutil
        pre = "11111111-2222-4333-8444-555555555555/Player~abcdef1234567890/v1"
        for leaf in core._LEAVES:
            self.put("1234567890abcdef/"+pre+"/"+leaf, b"A")
        m=self.snapshot()
        dest=self.root/"other"
        shutil.copytree(self.s,dest)
        (dest/"1234567890abcdef").rename(dest/"7777777777777777")
        with self.assertRaises(core.VaultError):
            core.restore(dest,self.v,m["id"])
        self.assertFalse((dest/"1234567890abcdef").exists())


if __name__ == "__main__":
    unittest.main()
