"""Smoke-test the isolated package: embedded UI, wizard transaction, local save/recovery, legacy restart and Quit."""
from __future__ import annotations

import argparse
import contextlib
import json
from pathlib import Path
from queue import Queue
import re
import socket
import subprocess
import sys
import tempfile
import threading
from urllib.error import HTTPError
from urllib.parse import quote
from urllib.request import ProxyHandler, Request, build_opener


def smoke(entry, web, licenses=None, development=False):
    command = [sys.executable, str(entry)] if entry.suffix == ".py" else [str(entry)]
    help_result = subprocess.run(command + ["--help"], stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, check=True, timeout=30)
    if b"--licenses" not in help_result.stdout or b"--no-browser" not in help_result.stdout:
        raise RuntimeError("The GUI-subsystem executable did not preserve redirected CLI help.")
    if licenses is not None:
        # The frozen exe must expose bytes matching the generated notices and exit
        # without starting a browser/server; subprocess waits for a clean exit.
        result = subprocess.run(command + ["--licenses"], stdout=subprocess.PIPE,
                                check=True, timeout=30)
        if result.stdout != licenses.read_bytes():
            raise RuntimeError("Bundled license text is missing or differs from build notices.")
    # Ignore machine proxy configuration: this test must never expose the app
    # capability to a remote proxy, even if a runner is configured unexpectedly.
    opener = build_opener(ProxyHandler({}))
    with tempfile.TemporaryDirectory(prefix="vault-dist-smoke-") as raw:
        temp = Path(raw)
        saves = temp / "saves"
        saves.mkdir()
        save = saves / "disposable.save"
        save.write_bytes(b"synthetic-checkpoint-1")
        vault = temp / "backups"  # Default application-owned local folder; Finish alone may create it.
        config_path = temp / "settings.json"
        # The explicit synthetic mode and config path isolate package startup from actual launcher
        # discovery. Never request /api/detect here; its normal Windows route is
        # read-only but can inspect the user's real installation. Synthetic
        # unique/ambiguous detection is tested in the Rust unit tests separately.
        with subprocess.Popen(command + ["--no-browser", "--synthetic-smoke", "--config-path", str(config_path),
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

                # The original club and activity illustrations are required.
                # Below, compare the exact served bytes of every shipped web asset.
                for name in ("club-scene.webp", "club-duo.webp", "club-activities.webp"):
                    if not (web / name).is_file():
                        raise RuntimeError(f"Required {name} source asset is missing.")
                assets = [(quote("/" + asset.relative_to(web).as_posix()), asset)
                          for asset in web.rglob("*")
                          if asset.is_file()
                          and asset.suffix.lower() in {".html", ".js", ".css", ".svg", ".woff2", ".webp", ".png"}
                          and not any(part.startswith(".") for part in asset.relative_to(web).parts)]
                assets.append(("/", web / "index.html"))
                for url_path, asset in assets:
                    with request(url_path, auth=False) as response:
                        if response.read() != asset.read_bytes():
                            raise RuntimeError(f"Packaged asset differs from source: {asset.name}")
                try:
                    with request("/api/state-lite", auth=False):
                        raise RuntimeError("Packaged API allowed an unauthenticated request.")
                except HTTPError as exc:
                    if exc.code != 401:
                        raise
                def rejected(path, payload, expected=400):
                    try:
                        with request(path, payload):
                            raise RuntimeError("The package unexpectedly accepted a blocked setup action.")
                    except HTTPError as exc:
                        if exc.code != expected:
                            raise RuntimeError("Unexpected setup rejection status.") from None

                # First-launch presentation is a fast partial state: no sync,
                # persisted choices or default backup folder before Finish.
                # No actual account authorization or launcher detection is requested.
                initial = api("/api/state-lite")
                if (initial.get("partial") is not True
                        or initial["config"].get("setupComplete") is not False
                        or initial["onboarding"].get("required") is not True
                        or initial["onboarding"].get("canCancel") is not False
                        or initial["onboarding"].get("paths") != []
                        or initial["onboarding"].get("candidates") != []
                        or initial["onboarding"].get("status") != "unavailable"
                        or initial.get("files") != [] or initial.get("snapshots") != []
                        or initial.get("warnings") != [] or initial["sync"].get("state") != "unconfigured"
                        or initial["sync"].get("canPush") or initial["sync"].get("canPull")
                        or Path(initial["onboarding"].get("defaultVaultDir", "")) != vault
                        or config_path.exists() or vault.exists()):
                    raise RuntimeError("Fresh setup did not remain isolated and uncommitted.")
                rejected("/api/setup-cancel", {})
                rejected("/api/backup", {})
                rejected("/api/push", {"confirm": False, "expectedLocalHash": None, "expectedCloudHash": None})
                # Both providers remain disconnected without browser login or network requests.
                # Development artifacts deliberately omit Google's build-time app parameter.
                if (initial["config"].get("provider") != "google" or initial["auth"].get("connected")
                        or initial["auth"].get("pending")
                        or bool(initial["auth"].get("configured")) != (not development)
                        or initial["auth"].get("registration") != (None if development else "builtin")):
                    raise RuntimeError("The packaged app has an unexpected initial Google authorization.")
                # Yandex provider selection must likewise remain disconnected;
                # the packaged app must not launch browser auth implicitly.
                remote_stage = {"saveDir": str(saves), "vaultDir": "",
                                "provider": "yandex", "watchEnabled": False,
                                "processName": "", "historyEnabled": False, "setupComplete": False}
                yandex = api("/api/config", remote_stage)
                if (yandex["config"].get("provider") != "yandex"
                        or yandex["auth"].get("provider") != "yandex"
                        or not yandex["auth"].get("configured") or yandex["auth"].get("connected")
                        or yandex["auth"].get("pending") or yandex["auth"].get("registration") != "builtin"):
                    raise RuntimeError("The packaged Yandex provider did not remain disconnected.")
                if (yandex.get("partial") is not True or yandex["config"].get("setupComplete") is not False
                        or yandex["onboarding"].get("required") is not True
                        or config_path.exists() or vault.exists()
                        or any((temp / name).exists() for name in ("google-oauth.dat", "yandex-oauth.dat"))):
                    raise RuntimeError("Cloud selection wrote settings or authorization before Finish.")
                rejected("/api/config", dict(remote_stage, setupComplete=True))
                if config_path.exists() or vault.exists():
                    raise RuntimeError("Unlinked provider Finish persisted unexpected settings.")
                # Select a disposable save directory manually. Staging the default
                # local folder may populate a suggestion, but cannot create it.
                local_stage = dict(remote_stage, provider="local", vaultDir="")
                local = api("/api/config", local_stage)
                if (local.get("partial") is not True or local["config"].get("setupComplete") is not False
                        or Path(local["config"]["saveDir"]) != saves
                        or Path(local["config"]["vaultDir"]) != vault
                        or local["onboarding"].get("required") is not True
                        or config_path.exists() or vault.exists()):
                    raise RuntimeError("Local setup stage did not stay uncommitted.")
                rejected("/api/backup", {})
                # Finish the wizard explicitly. Only now may the default folder
                # and settings appear; the response is partial/checking until the
                # UI deliberately requests a full local state snapshot.
                cfg = dict(local_stage, setupComplete=True, vaultDir=str(vault))
                finished = api("/api/config", dict(local_stage, setupComplete=True))
                if (finished.get("partial") is not True or finished["config"].get("setupComplete") is not True
                        or finished["onboarding"].get("required") is not False
                        or finished["sync"].get("state") != "checking"
                        or not config_path.is_file() or not vault.is_dir()
                        or json.loads(config_path.read_bytes()).get("setupComplete") is not True):
                    raise RuntimeError("Finish did not create an explicit committed local configuration.")
                saved = config_path.read_bytes()
                # Re-enter the setup wizard from a committed local session,
                # stage a remote provider without any real sign-in, and Cancel.
                reopened = api("/api/config", dict(remote_stage, provider="google"))
                if (reopened["onboarding"].get("canCancel") is not True
                        or reopened["config"].get("setupComplete") is not False
                        or config_path.read_bytes() != saved):
                    raise RuntimeError("Re-entering setup changed committed settings.")
                cancelled = api("/api/setup-cancel", {})
                if (cancelled["config"].get("provider") != "local"
                        or cancelled["config"].get("setupComplete") is not True
                        or Path(cancelled["config"]["saveDir"]) != saves
                        or config_path.read_bytes() != saved):
                    raise RuntimeError("Cancel did not preserve the previous committed settings.")
                full = api("/api/state")
                if (full["sync"].get("state") != "local_only" or full["config"].get("setupComplete") is not True
                        or full.get("partial") is True or len(full.get("files", [])) != 1):
                    raise RuntimeError("Full local verification did not follow Finish.")

                def transfer(operation, confirm):
                    state = api("/api/state")["sync"]
                    hashes = {"expectedLocalHash": (state.get("local") or {}).get("hash"),
                              "expectedCloudHash": (state.get("cloud") or {}).get("hash"),
                              "confirm": confirm}
                    return api("/api/" + operation, hashes)

                # Primary workflow: one current copy, with history off.
                pushed = transfer("push", False)
                current = vault / "vice-city-current.zip"
                if pushed.get("action") != "pushed" or not current.is_file():
                    raise RuntimeError("The packaged current-progress push failed.")
                if {p.name for p in vault.glob("*.zip")} != {current.name}:
                    raise RuntimeError("Current push unexpectedly created dated history.")
                save.write_bytes(b"synthetic-different-local-save")
                pulled = transfer("pull", True)
                if pulled.get("action") != "pulled" or save.read_bytes() != b"synthetic-checkpoint-1":
                    raise RuntimeError("The packaged explicit current-progress pull failed.")
                if not list((temp / "recovery").glob("*.zip")):
                    raise RuntimeError("Packaged pull failed to create independent local safety history.")
                if {p.name for p in vault.glob("*.zip")} != {current.name}:
                    raise RuntimeError("Mandatory recovery archive leaked into the cloud folder.")

                # The optional old dated history remains functional.
                api("/api/config", dict(cfg, historyEnabled=True))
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
                # Waited for the actual launcher process above; check the same
                # loopback listener was also closed (no orphan local server).
                try:
                    sock = socket.create_connection(("127.0.0.1", int(origin.rsplit(":", 1)[1])), timeout=1)
                except OSError:
                    pass
                else:
                    sock.close()
                    raise RuntimeError("The packaged local server was still reachable after Quit.")

            finally:
                if proc.poll() is None:
                    with contextlib.suppress(OSError):
                        proc.kill()
        # Restart from the committed synthetic local fixture. No onboarding
        # should recur and the presentation-only state must not rewrite settings.
        # Also simulate a previous valid config (released before the marker
        # existed): its valid source/provider/target should remain configured.
        for legacy in (False, True):
            if legacy:
                previous = json.loads(config_path.read_bytes())
                previous.pop("setupComplete")
                config_path.write_text(json.dumps(previous), encoding="utf-8")
            prior = config_path.read_bytes()
            with subprocess.Popen(command + ["--no-browser", "--synthetic-smoke", "--config-path", str(config_path),
                                            "--idle-timeout", "45"],
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True) as restarted:
                try:
                    startup = Queue()
                    threading.Thread(target=lambda: startup.put(restarted.stdout.readline()), daemon=True).start()
                    match = re.fullmatch(r"(http://127\.0\.0\.1:[0-9]{1,5})/#token=([A-Za-z0-9_-]{43})",
                                         startup.get(timeout=30).strip())
                    if not match:
                        raise RuntimeError("The restarted package did not expose a private local session.")
                    origin, token = match.groups()
                    restored = api("/api/state-lite")
                    if (restored.get("partial") is not True or restored["config"].get("setupComplete") is not True
                            or restored["config"].get("provider") != "local"
                            or restored["onboarding"].get("required") is not False
                            or Path(restored["config"]["saveDir"]) != saves
                            or Path(restored["config"]["vaultDir"]) != vault
                            or config_path.read_bytes() != prior):
                        raise RuntimeError("Existing or migrated valid configuration re-entered setup or was rewritten.")
                    api("/api/quit", {})
                    if restarted.wait(timeout=10) != 0:
                        raise RuntimeError("Restarted package did not exit cleanly.")
                finally:
                    if restarted.poll() is None:
                        with contextlib.suppress(OSError):
                            restarted.kill()
    print("Packaged assets, isolated first-launch stage/Finish/Cancel and valid/legacy restart, authenticated API, verified local transfer/recovery/history and Quit passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("entry", type=Path)
    parser.add_argument("--web", type=Path, default=Path(__file__).resolve().parent.parent / "web")
    parser.add_argument("--licenses", type=Path)
    parser.add_argument("--development", action="store_true", help="Expect Google built-in authorization unavailable; never report this as a configured release")
    args = parser.parse_args()
    smoke(args.entry.resolve(), args.web.resolve(), args.licenses, args.development)
