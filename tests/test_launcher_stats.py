"""Public synthetic metadata only. The reader never needs any game or ZIP bytes."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from vault import launcher_stats as ls


class LocalStatsTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        mock = patch.object(ls, "_local_data", return_value=self.base)
        mock.start()
        self.addCleanup(mock.stop)
        self.save = self.base / "vodka" / "data" / "0123ABCD" / "saves"
        self.save.mkdir(parents=True)
        self.meta = self.base / "AmericasLauncher"
        self.index = self.meta / "save-backups" / "index.json"
        self.index.parent.mkdir(parents=True)
        self.row = {"File": "backup-20260104-120000.zip", "Source": "Vodka",
                    "SourcePath": str(self.save), "Title": "Sample checkpoint",
                    "SavedAtUtc": "2026-01-04T11:58:00Z",
                    "CreatedUtc": "2026-01-04T12:00:00.1234567Z",
                    "SlotsInSave": 3, "Progress": 0.25, "Bytes": 8000, "Manual": True,
                    "Note": "synthetic note for privacy test"}
        self.index.write_text(json.dumps([self.row]), encoding="utf-8-sig")
        self.config = self.meta / "config.json"
        self.config.write_text(json.dumps({
            "PlayTime": {"vodka": {"Seconds": 2705, "LastPlayed": "2026-01-04T14:00:00+02:00"}},
            "UnrelatedPreference": "synthetic preference for privacy test"}), encoding="utf-8")

    def get(self):
        return ls.read_stats(self.save)

    def test_end_to_end_metrics_and_privacy(self):
        self.assertEqual(ls.discover_save_dir(), str(self.save))
        self.assertEqual(ls.detect_save_dirs(), [str(self.save)])
        report = self.get()
        self.assertEqual(report["available"], True)
        self.assertEqual(report["last_played"], "2026-01-04T12:00:00.000000Z")
        self.assertEqual(report["playtime_seconds"], 2705)
        self.assertIsNone(report["progress_percent"])
        self.assertEqual(report["launcher_backup_count"], 1)
        self.assertEqual(report["slot_count"], 3)
        self.assertEqual(report["latest_title"], "Sample checkpoint")
        self.assertEqual(report["history"][0]["created_utc"], "2026-01-04T12:00:00.123456Z")
        self.assertEqual(report["history"][0]["bytes"], 8000)
        exported = json.dumps(report)
        for disallowed in [str(self.save), "SourcePath", "Progress", "0.25",
                           "privacy test", "PlayTime", "0123ABCD", "backup-20260104"]:
            self.assertNotIn(disallowed, exported)

    def test_different_profile_suppresses_runner_time_and_mixes_nothing(self):
        second = self.save.parent.parent / "1234BCDE" / "saves"
        second.mkdir(parents=True)
        alien = dict(self.row, SourcePath=str(second), Title="Separate title")
        self.index.write_text(json.dumps([self.row, alien]), encoding="utf-8")
        self.assertIsNone(ls.discover_save_dir())
        self.assertEqual(set(ls.detect_save_dirs()), {str(self.save), str(second)})
        report = self.get()
        self.assertEqual(report["launcher_backup_count"], 1)
        self.assertEqual(report["latest_title"], "Sample checkpoint")
        self.assertIsNone(report["playtime_seconds"])
        self.assertIsNone(report["last_played"])

    def test_newest_saved_and_newest_archive_are_distinct(self):
        older = dict(self.row, File="backup-20260105-130000.zip", Title="Older slot",
                     CreatedUtc="2026-01-05T13:00:00Z", SavedAtUtc="2026-01-03T11:00:00Z")
        self.index.write_text(json.dumps([older, self.row, self.row]), encoding="utf-8")
        report = self.get()
        self.assertEqual(report["launcher_backup_count"], 2)
        self.assertEqual(report["latest_title"], "Sample checkpoint")
        self.assertTrue(report["history"][0]["created_utc"].startswith("2026-01-05"))

    def test_rejects_malformed_and_unrelated_paths_without_touching_them(self):
        # The candidate is never used as an instruction to scan a different folder.
        for value in [str(self.base), str(self.save.parent / "not-saves"),
                      str(self.base / "vodka" / "data" / "not-a-title" / "saves"),
                      str(self.save / ".." / "saves"), None, "../saves",
                      "//network-share/unsupported/saves"]:
            self.index.write_text(json.dumps([dict(self.row, SourcePath=value)]), encoding="utf-8")
            self.assertIsNone(ls.discover_save_dir())
            self.assertFalse(self.get()["available"])

    def test_incomplete_fields_are_unknown_not_zero(self):
        row = dict(self.row, Manual=1, Bytes=-4, SlotsInSave="3", Title="<invalid>",
                   SavedAtUtc="missing timezone")
        self.index.write_text(json.dumps([row]), encoding="utf-8")
        self.config.write_text("not JSON", encoding="utf-8")
        report = self.get()
        for key in ["slot_count", "last_saved_utc", "latest_title", "playtime_seconds"]:
            self.assertIsNone(report[key])
        self.assertIsNone(report["history"][0]["manual"])
        self.assertIsNone(report["history"][0]["bytes"])
        self.assertIsNone(ls._utc("0001-01-01T00:00:00+04:00"))

    def test_bounded_input_for_both_json_files(self):
        with patch.object(ls, "_INDEX_LIMIT", 15):
            self.assertFalse(self.get()["available"])
            self.assertIsNone(ls.discover_save_dir())
        with patch.object(ls, "_CONFIG_LIMIT", 5):
            self.assertTrue(self.get()["available"])
            self.assertIsNone(self.get()["playtime_seconds"])

    def test_rejects_symlinked_source_and_symlinked_metadata(self):
        linked = self.save.parent.parent / "9876CDEF"
        try:
            linked.symlink_to(self.save.parent, target_is_directory=True)
        except OSError:
            self.skipTest("directory symlink unavailable")
        self.index.write_text(json.dumps([dict(self.row, SourcePath=str(linked / "saves"))]))
        self.assertIsNone(ls.discover_save_dir())
        self.assertFalse(ls.read_stats(linked / "saves")["available"])
        moved = self.index.with_name("copy")
        self.index.rename(moved)
        self.index.symlink_to(moved)
        self.assertFalse(self.get()["available"])

    def test_registered_folder_or_scoped_profile_fallback(self):
        # The host may virtualize LocalAppData, not the user profile.
        actual = self.base / "AppData" / "Local"
        index = actual / "AmericasLauncher" / "save-backups" / "index.json"
        index.parent.mkdir(parents=True)
        index.write_text("[]")
        self.assertEqual(ls._installed_root(self.base / "virtual", self.base), actual)
        self.assertEqual(ls._installed_root(self.base, self.base), self.base)
        self.assertIsNone(ls._installed_root(self.base / "virtual", self.base / "other"))

    def test_missing_local_appdata_stays_off(self):
        with patch.object(ls, "_local_data", return_value=None):
            self.assertEqual(ls.detect_save_dirs(), [])
            self.assertIsNone(ls.discover_save_dir())
            self.assertFalse(self.get()["available"])

if __name__ == "__main__":
    unittest.main()
