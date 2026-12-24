"""Smoke-test a packaged source entry point or frozen Windows executable."""
from __future__ import annotations

import argparse
import contextlib
import json
from pathlib import Path
from queue import Queue
import re
import subprocess
import sys
import tempfile
import threading
from urllib.error import HTTPError
from urllib.request import ProxyHandler, Request, build_opener


def smoke(entry, web):
    command = [sys.executable, str(entry)] if entry.suffix == ".py" else [str(entry)]
    subprocess.run(command + ["--help"], stdout=subprocess.DEVNULL, check=True, timeout=30)
    # Ignore machine proxy configuration: this test must never expose the app
    # capability to a remote proxy, even if a runner is configured unexpectedly.
    opener = build_opener(ProxyHandler({}))
    with tempfile.TemporaryDirectory(prefix="vault-dist-smoke-") as raw:
        temp = Path(raw)
        saves = temp / "saves"
        saves.mkdir()
        save = saves / "disposable.save"
        save.write_bytes(b"synthetic-checkpoint-1")
        vault = temp / "vault"
        with subprocess.Popen(command + ["--no-browser", "--config-path", str(temp / "settings.json"),
                                        "--idle-timeout", "45"],
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True) as proc:
            try:
                lines = Queue()
                threading.Thread(target=lambda: lines.put(proc.stdout.readline()), daemon=True).start()
                line = lines.get(timeout=30).strip()
                match = re.fullmatch(r"(http://127\.0\.0\.1:[0-9]{1,5})/#token=([A-Za-z0-9_-]{43})", line)
                if not match:
                    raise RuntimeError("The package did not expose a valid local test session.")
                origin, token = match.groups()

                def request(path, data=None, *, auth=True):
                    headers = {"Authorization": f"Bearer {token}"} if auth else {}
                    if data is not None:
                        headers.update(Origin=origin, **{"Content-Type": "application/json"})
                    payload = None if data is None else json.dumps(data).encode("utf-8")
                    return opener.open(Request(origin + path, data=payload, headers=headers), timeout=5)

                def api(path, data=None):
                    with request(path, data) as response:
                        if response.status != 200:
                            raise RuntimeError("Packaged API returned an unexpected status.")
                        return json.load(response)

                for path, name in (("/", "index.html"), ("/style.css", "style.css"),
                                   ("/app.js", "app.js"), ("/coast.svg", "coast.svg"),
                                   ("/support-qr.png", "support-qr.png")):
                    with request(path, auth=False) as response:
                        if response.read() != (web / name).read_bytes():
                            raise RuntimeError(f"Packaged asset differs from source: {name}")
                try:
                    with request("/api/state", auth=False):
                        raise RuntimeError("Packaged API allowed an unauthenticated request.")
                except HTTPError as exc:
                    if exc.code != 401:
                        raise
                api("/api/config", {"saveDir": str(saves), "vaultDir": str(vault),
                                    "watchEnabled": False, "processName": ""})
                snapshot = api("/api/backup", {})
                if snapshot.get("files") != 1:
                    raise RuntimeError("Failed to create a snapshot in the packaged app.")
                save.write_bytes(b"synthetic-checkpoint-2")
                result = api("/api/restore", {"id": snapshot["id"], "confirm": True})
                if save.read_bytes() != b"synthetic-checkpoint-1" or not result.get("previousId"):
                    raise RuntimeError("Packaged restore or pre-restore safety snapshot failed.")
                if len(api("/api/state")["snapshots"]) != 2:
                    raise RuntimeError("The packaged app did not list both snapshots.")
                api("/api/stats")
                api("/api/quit", {})
                if proc.wait(timeout=10) != 0:
                    raise RuntimeError("The packaged app did not exit cleanly.")
            finally:
                if proc.poll() is None:
                    with contextlib.suppress(OSError):
                        proc.kill()
    print("Packaged web assets, authenticated local API, backup, restore, safety snapshot and Quit passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("entry", type=Path)
    parser.add_argument("--web", type=Path, default=Path(__file__).resolve().parent.parent / "web")
    args = parser.parse_args()
    smoke(args.entry.resolve(), args.web.resolve())
