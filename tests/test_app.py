"""Loopback HTTP and application tests, all on temporary synthetic directories."""
from __future__ import annotations

import http.client
import json
from pathlib import Path
import tempfile
import threading
import unittest

from vault.app import App, BadRequest, Conflict, LocalServer, instance_lock, read_config


class DummyVault:
    def __init__(self):
        self.events = []
        self.after_exit_unchanged = False

    def preview(self, save):
        if not Path(save).is_dir():
            raise ValueError("directory unavailable")
        return [{"name": "safe.sav", "bytes": 20, "modifiedAt": "2026-01-01T10:00:00Z"}]

    def list_snapshots(self, vault):
        return []

    def backup(self, save, vault):
        self.events.append(("backup", save, vault))
        return {"id": "test-version", "createdAt": "2026-01-01T11:00:00Z"}

    def backup_after_exit(self, save, vault):
        self.events.append(("game-exit", save, vault))
        return {"id": "test-version", "createdAt": "2026-01-01T11:00:00Z",
                "unchanged": self.after_exit_unchanged}

    def restore(self, save, vault, ident):
        self.events.append(("restore", ident, save, vault))
        return {"id": ident, "previousId": "before-restore"}

    def import_archive(self, vault, archive):
        self.events.append(("import", vault, archive))
        return {"id": "imported"}


class EndpointTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.web = self.root / "web"
        self.web.mkdir()
        (self.web / "index.html").write_text("<p>Test app</p>", encoding="utf-8")
        self.save = self.root / "save"
        self.save.mkdir()
        self.vault_dir = self.root / "vault"
        self.dummy = DummyVault()
        self.detect_calls = []
        self.stats_calls = []
        def read_stats(path):
            self.stats_calls.append(path)
            return {"available": True, "playtime_seconds": 200}
        def detector():
            self.detect_calls.append(True)
            return str(self.save)
        self.app = App(self.root / "config.json", engine=self.dummy,
                       picker=lambda kind: "", stats=read_stats, detector=detector)
        self.server = LocalServer(self.app, self.web)
        self.thread = threading.Thread(target=self.server.serve_forever,
                                       kwargs={"poll_interval": .025}, daemon=True)
        self.thread.start()

    def tearDown(self):
        self.app.stop.set()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(1)
        self.temp.cleanup()

    def req(self, method, path, *, token=True, origin=None, host=None, obj=None, ctype=None,
            fetch_site=None):
        headers = {"Host": host or self.server.authority}
        if token:
            headers["Authorization"] = "Bearer " + self.server.token
        if origin is not None or method == "POST":
            headers["Origin"] = self.server.origin if origin is None else origin
        if fetch_site is not None:
            headers["Sec-Fetch-Site"] = fetch_site
        body = None
        if obj is not None:
            body = json.dumps(obj).encode("utf-8")
            headers["Content-Type"] = ctype or "application/json"
        conn = http.client.HTTPConnection("127.0.0.1", self.server.server_port, timeout=3)
        try:
            conn.request(method, path, body=body, headers=headers)
            response = conn.getresponse()
            raw = response.read()
            self.assertEqual(response.getheader("X-Frame-Options"), "DENY")
            self.assertEqual(response.getheader("Cache-Control"), "no-store")
            if response.getheader("Content-Type").startswith("application/json") and raw:
                raw = json.loads(raw)
            return response.status, raw
        finally:
            conn.close()

    def put_config(self):
        status, _ = self.req("POST", "/api/config", obj={
            "saveDir": str(self.save), "vaultDir": str(self.vault_dir),
            "watchEnabled": False, "processName": "",
        })
        self.assertEqual(status, 200)

    def test_static_only_on_intended_address(self):
        self.assertEqual(self.req("GET", "/", token=False), (200, b"<p>Test app</p>"))
        self.assertEqual(self.req("HEAD", "/", token=False), (200, b""))
        self.assertEqual(self.req("GET", "/", host="hostile.example")[0], 403)
        self.assertEqual(self.req("GET", "/../config.json")[0], 404)

    def test_support_qr_served_as_local_static_png(self):
        image = Path(__file__).resolve().parents[1] / "web" / "support-qr.png"
        original = image.read_bytes()
        (self.web / "support-qr.png").write_bytes(original)
        self.assertTrue(original.startswith(b"\x89PNG\r\n\x1a\n"))
        conn = http.client.HTTPConnection("127.0.0.1", self.server.server_port, timeout=3)
        try:
            conn.request("GET", "/support-qr.png")
            response = conn.getresponse()
            self.assertEqual(response.status, 200)
            self.assertEqual(response.getheader("Content-Type"), "image/png")
            self.assertEqual(response.getheader("Cross-Origin-Resource-Policy"), "same-origin")
            self.assertEqual(response.read(), original)
        finally:
            conn.close()
        self.assertEqual(self.req("GET", "/support-qr.png", host="hostile.example")[0], 403)

    def test_authorization_and_cross_site_protection(self):
        self.assertEqual(self.req("GET", "/api/state", token=False)[0], 401)
        self.assertEqual(self.req("GET", "/api/state", origin="https://attacker.example")[0], 403)
        self.assertEqual(self.req("GET", "/api/state", fetch_site="cross-site")[0], 403)
        self.assertEqual(self.req("POST", "/api/config", token=False, obj={})[0], 401)
        self.assertEqual(self.req("POST", "/api/config", obj={}, origin="null")[0], 403)
        self.assertEqual(self.req("POST", "/api/config", obj={}, ctype="text/plain")[0], 415)
        self.assertEqual(self.req("POST", "/api/config", obj={"buffer": "a" * 25000})[0], 413)
        self.assertEqual(self.req("GET", "/api/backup")[0], 404)
        self.assertFalse((self.root / "config.json").exists())
        self.assertEqual(self.dummy.events, [])

    def test_late_stats_and_local_detection(self):
        self.assertEqual(self.req("GET", "/api/state")[0], 200)
        self.put_config()
        self.assertEqual(self.detect_calls, [])
        self.assertEqual(self.stats_calls, [])
        self.assertEqual(self.req("GET", "/api/stats", token=False)[0], 401)
        self.assertEqual(self.stats_calls, [])
        self.assertEqual(self.req("GET", "/api/stats"), (200, {"available": True, "playtime_seconds": 200}))
        self.assertEqual(self.stats_calls, [str(self.save)])
        self.assertEqual(self.req("GET", "/api/detect"), (200, {"paths": [str(self.save)]}))
        self.assertEqual(self.detect_calls, [True])

    def test_backup_restore_import_and_confirmation(self):
        self.put_config()
        self.assertEqual(self.req("POST", "/api/backup", obj={})[0], 200)
        self.assertEqual(self.req("POST", "/api/restore", obj={"id": "test-version", "confirm": False})[0], 400)
        self.assertEqual(self.req("POST", "/api/restore", obj={"id": "../outside", "confirm": True})[0], 400)
        self.assertEqual(self.req("POST", "/api/restore", obj={"id": "test-version", "confirm": True}),
                         (200, {"id": "test-version", "previousId": "before-restore"}))
        self.assertEqual(self.req("POST", "/api/import", obj={"path": "relative.zip"})[0], 400)
        path = str(self.root / "copy.zip")
        self.assertEqual(self.req("POST", "/api/import", obj={"path": path}), (200, {"id": "imported"}))
        self.assertEqual(self.req("POST", "/api/pick-archive", obj={}), (200, {"path": ""}))
        self.assertEqual(self.req("POST", "/api/pick-folder", obj={}), (200, {"path": ""}))
        self.assertEqual([x[0] for x in self.dummy.events], ["backup", "restore", "import"])

    def test_quit(self):
        self.assertEqual(self.req("POST", "/api/quit", obj={}), (200, {"ok": True}))
        self.assertTrue(self.app.stop.wait(1))


class StateTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / "save").mkdir()
        self.dummy = DummyVault()
        self.process = False
        self.lookups = []
        def lookup(name):
            self.lookups.append(name)
            return self.process
        self.app = App(self.root / "config.json", engine=self.dummy, lookup=lookup, windows=True)
        self.cfg = dict(saveDir=str(self.root / "save"), vaultDir=str(self.root / "archive"),
                        watchEnabled=False, processName="Game.exe")

    def test_config_persisted_without_trusting_arbitrary_settings(self):
        self.app.update_config(self.cfg)
        second = App(self.root / "config.json", engine=self.dummy)
        self.assertEqual(second.config, self.cfg)
        for settings in [
            dict(self.cfg, vaultDir=self.cfg["saveDir"]),
            dict(self.cfg, vaultDir=str(self.root / "save" / "nested")),
            dict(self.cfg, processName="C:/Game.exe"),
            dict(self.cfg, watchEnabled="false"),
            dict(self.cfg, processName='game.exe" && something'),
            dict(self.cfg, vaultDir="//network/share"),
            dict(self.cfg, credential="test"),
        ]:
            with self.subTest(settings=settings), self.assertRaises(BadRequest):
                read_config(settings)

    def test_config_does_not_follow_selected_directory_symlinks(self):
        target = self.root / "save"
        alias = self.root / "directory-link"
        try:
            alias.symlink_to(target, target_is_directory=True)
        except (NotImplementedError, OSError):
            self.skipTest("Directory symlinks unavailable")
        with self.assertRaises(BadRequest):
            self.app.update_config(dict(self.cfg, saveDir=str(alias)))
        with self.assertRaises(BadRequest):
            self.app.update_config(dict(self.cfg, vaultDir=str(alias / "different")))
        self.assertFalse((self.root / "config.json").exists())

    def test_watcher_stays_off_and_only_tracks_observed_exit(self):
        self.app.update_config(self.cfg)
        self.app.watch_once()
        self.assertEqual(self.lookups, [])
        self.app.update_config(dict(self.cfg, watchEnabled=True))
        self.app.watch_once()  # Starting while closed does not take a backup.
        self.assertFalse(self.dummy.events)
        self.process = True
        self.app.watch_once()
        self.assertEqual(self.app.watcher["status"], "running")
        self.process = False
        self.app.watch_once()
        self.assertFalse(self.dummy.events)  # Brief transition is not enough.
        self.app.watch_once()
        self.app.watch_once()
        self.assertEqual([e[0] for e in self.dummy.events], ["game-exit"])
        self.assertEqual(self.app.watcher["status"], "waiting")
        self.assertTrue(self.app.watcher["lastBackup"].endswith("Z"))
        self.assertEqual(set(self.lookups), {"Game.exe"})

    def test_opt_in_watcher_keeps_session_alive_until_quit(self):
        self.app.last_touch = 0
        self.assertTrue(self.app.should_stop(0))
        self.app.update_config(dict(self.cfg, watchEnabled=True))
        self.app.watch_once()
        self.assertEqual(self.app.watcher["status"], "waiting")
        self.assertFalse(self.app.should_stop(0))

    def test_unchanged_after_exit_is_not_marked_as_new_backup(self):
        self.dummy.after_exit_unchanged = True
        self.app.update_config(dict(self.cfg, watchEnabled=True))
        self.process = True
        self.app.watch_once()
        self.process = False
        self.app.watch_once()
        self.app.watch_once()
        self.assertNotIn("lastBackup", self.app.watcher)

    def test_manual_backup_refused_while_exact_configured_process_running(self):
        self.app.update_config(self.cfg)
        self.process = True
        with self.assertRaises(Conflict):
            self.app.do("backup", {})
        self.assertEqual(self.dummy.events, [])
        self.process = False
        self.app.do("backup", {})
        self.assertEqual(self.dummy.events[0][0], "backup")
        self.app.update_config(dict(self.cfg, processName=""))
        self.lookups.clear()
        self.process = True
        self.app.do("backup", {})
        self.assertEqual(self.lookups, [])
        self.assertEqual([e[0] for e in self.dummy.events], ["backup", "backup"])

    def test_restore_refused_while_exact_configured_process_running(self):
        self.app.update_config(self.cfg)
        self.process = True
        with self.assertRaises(Conflict):
            self.app.do("restore", {"id": "test-version", "confirm": True})
        self.assertEqual(self.dummy.events, [])
        self.process = False
        self.app.do("restore", {"id": "test-version", "confirm": True})
        self.assertEqual(self.dummy.events[0][0], "restore")

    def test_single_process_lock(self):
        path = self.root / "session.lock"
        with instance_lock(path), self.assertRaises(Conflict), instance_lock(path):
            self.fail("Two instances acquired the same lock.")
        with instance_lock(path):
            pass


if __name__ == "__main__":
    unittest.main()
