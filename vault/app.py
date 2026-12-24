"""Private, ephemeral loopback interface. No remote service or cloud credentials."""
from __future__ import annotations

import argparse
import contextlib
import csv
import json
import os
from pathlib import Path
import re
import secrets
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import webbrowser
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MAX_CONFIG = 16_384
MAX_REQUEST = 24_576
GAME_POLL_SECONDS = 3
DEFAULT_IDLE_SECONDS = 30 * 60
MAX_SETTING_PATH = 4000
PROCESS = re.compile(r"[A-Za-z0-9][A-Za-z0-9 _().-]{0,112}\.exe\Z", re.IGNORECASE | re.ASCII)
STATIC = {
    "/": ("index.html", "text/html; charset=utf-8"),
    "/index.html": ("index.html", "text/html; charset=utf-8"),
    "/app.js": ("app.js", "text/javascript; charset=utf-8"),
    "/style.css": ("style.css", "text/css; charset=utf-8"),
    "/coast.svg": ("coast.svg", "image/svg+xml"),
    "/support-qr.png": ("support-qr.png", "image/png"),
}
EMPTY_CONFIG = dict(saveDir="", vaultDir="", watchEnabled=False, processName="")


class BadRequest(ValueError):
    """Client input could not be applied."""


class Conflict(RuntimeError):
    """An operation would be unsafe in the current state."""


def config_location() -> Path:
    if os.name == "nt":
        base = os.environ.get("LOCALAPPDATA") or str(Path.home() / "AppData" / "Local")
        return Path(base) / "Vice City Save Vault" / "config.json"
    base = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    return Path(base) / "vice-city-save-vault" / "config.json"


def clean_path(value, label, *, required=False, root_ok=False):
    if not isinstance(value, str) or len(value) > MAX_SETTING_PATH or any(ord(c) < 32 for c in value):
        raise BadRequest(f"Invalid {label}.")
    value = value.strip()
    if not value and not required:
        return ""
    if not value or value.startswith(("\\\\", "//", "\\\\?\\", "\\\\.\\")):
        raise BadRequest(f"Choose an absolute local path for {label}.")
    if os.name == "nt":
        if not re.match(r"^[A-Za-z]:[\\/]", value) or ":" in value[2:]:
            raise BadRequest(f"Choose an absolute local path for {label}.")
        import ctypes
        if ctypes.windll.kernel32.GetDriveTypeW(value[:2] + "\\") == 4:
            raise BadRequest("Network-mapped paths are not supported. Use an officially synced local folder.")
    path = Path(os.path.normpath(value))
    if not path.is_absolute() or (not root_ok and path == Path(path.anchor)):
        raise BadRequest(f"Choose a specific local path for {label}, not a drive root.")
    return str(path)


def check_local_directory(value, *, required):
    """Validate path components without following a junction or symlink."""
    if not value:
        return
    path = Path(value)
    for part in (*reversed(path.parents), path):
        try:
            info = part.lstat()
        except FileNotFoundError:
            if required:
                raise BadRequest("The selected save folder does not exist.") from None
            return
        if not stat.S_ISDIR(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
            raise BadRequest("Choose a real local folder, not a link, reparse point or file.")



def read_config(data):
    if not isinstance(data, dict) or set(data) - set(EMPTY_CONFIG):
        raise BadRequest("Invalid settings.")
    cfg = dict(EMPTY_CONFIG, **data)
    cfg["saveDir"] = clean_path(cfg["saveDir"], "the save folder")
    cfg["vaultDir"] = clean_path(cfg["vaultDir"], "the vault folder")
    if type(cfg["watchEnabled"]) is not bool:
        raise BadRequest("Invalid watcher setting.")
    name = cfg["processName"]
    if not isinstance(name, str) or len(name) > 120 or (name and not PROCESS.fullmatch(name)):
        raise BadRequest("Enter the exact executable filename, for example Game.exe, without a path.")
    if cfg["watchEnabled"] and (not name or not cfg["saveDir"] or not cfg["vaultDir"]):
        raise BadRequest("Select both folders and enter the executable filename first.")
    if cfg["saveDir"] and cfg["vaultDir"]:
        save, vault = map(Path, (cfg["saveDir"], cfg["vaultDir"]))
        if save == vault or save in vault.parents or vault in save.parents:
            raise BadRequest("The save folder and vault must be separate, non-nested folders.")
    return cfg


def load_config(path):
    if not path.exists():
        return dict(EMPTY_CONFIG), ""
    try:
        if path.is_symlink() or not path.is_file():
            raise BadRequest("Settings file is not a regular file.")
        with path.open("rb") as f:
            raw = f.read(MAX_CONFIG + 1)
        if len(raw) > MAX_CONFIG:
            raise BadRequest("Settings file is too large.")
        return read_config(json.loads(raw)), ""
    except (ValueError, OSError):
        return dict(EMPTY_CONFIG), "Could not read settings. Select your folders again."


def save_config(path: Path, config):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=".settings-", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            json.dump(config, f, ensure_ascii=False, indent=2)
            f.write("\n")
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp_name, path)
    finally:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(tmp_name)


@contextlib.contextmanager
def instance_lock(path: Path):
    """One running app for this configuration; OS releases the lock on crash."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a+b") as f:
        try:
            if os.name == "nt":
                import msvcrt
                f.seek(0)
                if not f.read(1):
                    f.write(b"\0")
                    f.flush()
                f.seek(0)
                msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(f.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as exc:
            raise Conflict("Save Vault is already running. Use the existing browser tab or close it first.") from exc
        yield


def _windows_tool(name):
    """Only call Windows tools by their fixed system paths."""
    if os.name != "nt":
        raise BadRequest("Native selection and game exit detection are available on Windows only.")
    root = os.environ.get("SystemRoot", r"C:\Windows")
    return str(Path(root) / "System32" / name)


def process_running(name: str) -> bool:
    if not PROCESS.fullmatch(name):
        raise BadRequest("Invalid executable filename.")
    cmd = [_windows_tool("tasklist.exe"), "/FI", f"IMAGENAME eq {name}", "/FO", "CSV", "/NH"]
    result = subprocess.run(cmd, capture_output=True, timeout=7, check=False,
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if result.returncode:
        raise OSError("Windows could not query the game process.")
    # Executable filename is ASCII by validation; unrelated localized messages are ignored.
    rows = csv.reader(result.stdout.decode("ascii", "replace").splitlines())
    return any(len(row) >= 2 and row[0].casefold() == name.casefold() and row[1].isdigit() for row in rows)


_PICK_SCRIPT = r"""
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$owner = [System.Windows.Forms.Form]::new()
$owner.ShowInTaskbar = $false
$owner.StartPosition = 'CenterScreen'
$owner.Width = 1
$owner.Height = 1
$owner.Opacity = 0
$owner.TopMost = $true
$owner.Show()
try {
    if ($env:SAVE_VAULT_PICK_KIND -eq 'archive') {
        $dialog = [System.Windows.Forms.OpenFileDialog]::new()
        $dialog.Title = 'Select a Save Vault ZIP archive'
        $dialog.Filter = 'ZIP archives (*.zip)|*.zip'
        $dialog.CheckFileExists = $true
        $dialog.Multiselect = $false
    } else {
        $dialog = [System.Windows.Forms.FolderBrowserDialog]::new()
        $dialog.Description = 'Select a folder for Vice City Save Vault'
        $dialog.ShowNewFolderButton = $true
    }
    try {
        if ($dialog.ShowDialog($owner) -eq [System.Windows.Forms.DialogResult]::OK) {
            if ($env:SAVE_VAULT_PICK_KIND -eq 'archive') { [Console]::WriteLine($dialog.FileName) }
            else { [Console]::WriteLine($dialog.SelectedPath) }
        }
    } finally { $dialog.Dispose() }
} finally { $owner.Dispose() }
"""


def pick_path(kind: str) -> str:
    if kind not in ("folder", "archive"):
        raise BadRequest("Unsupported selection.")
    cmd = [_windows_tool(r"WindowsPowerShell\v1.0\powershell.exe"), "-NoLogo", "-NoProfile",
           "-NonInteractive", "-STA", "-Command", _PICK_SCRIPT]
    env = dict(os.environ, SAVE_VAULT_PICK_KIND=kind)
    try:
        result = subprocess.run(cmd, env=env, capture_output=True, timeout=180, check=False,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise BadRequest("Could not open the Windows chooser. Paste the path instead.") from exc
    if result.returncode:
        raise BadRequest("Could not open the Windows chooser. Paste the path instead.")
    result_path = result.stdout.decode("utf-8-sig").strip()
    if not result_path:
        return ""
    return clean_path(result_path, "the selected path", required=True, root_ok=kind == "folder")


class App:
    def __init__(self, path, *, engine=None, lookup=process_running, picker=pick_path,
                 stats=None, detector=None, windows=None):
        if engine is None:
            from . import core as engine
        self.engine = engine
        self.lookup = lookup
        self.picker = picker
        self.stats = stats
        self.detector = detector
        self.windows = os.name == "nt" if windows is None else windows
        self.path = Path(path)
        self.config, self.config_warning = load_config(self.path)
        self.lock = threading.RLock()
        self.timer_lock = threading.Lock()
        self.last_touch = time.monotonic()
        self.active = 0
        self.stop = threading.Event()
        self.watcher = {"status": "off"}
        self.awaiting_exit = False
        self.exit_samples = 0
        self.pick_lock = threading.Lock()
        self._reset_watcher()

    def _reset_watcher(self):
        self.awaiting_exit = False
        self.exit_samples = 0
        self.watcher = {"status": "waiting" if self.config["watchEnabled"] else "off"}

    @contextlib.contextmanager
    def request_activity(self):
        with self.timer_lock:
            self.active += 1
            self.last_touch = time.monotonic()
        try:
            yield
        finally:
            with self.timer_lock:
                self.active -= 1
                self.last_touch = time.monotonic()

    def idle(self, seconds):
        with self.timer_lock:
            return not self.active and time.monotonic() - self.last_touch >= seconds

    def state(self):
        with self.lock:
            cfg = dict(self.config)
            warning = self.config_warning
            watcher = dict(self.watcher)
            files, snapshots, warnings = [], [], [warning] if warning else []
            if cfg["saveDir"]:
                try:
                    files = self.engine.preview(cfg["saveDir"])
                except (ValueError, RuntimeError, OSError) as exc:
                    warnings.append(f"Save folder: {exc}")
            if cfg["vaultDir"]:
                try:
                    if hasattr(self.engine, "list_snapshot_status"):
                        status = self.engine.list_snapshot_status(cfg["vaultDir"])
                        snapshots = status["snapshots"]
                        if status["unavailable"]:
                            warnings.append(
                                f'{status["unavailable"]} vault archives are unavailable or invalid. '
                                "If using cloud storage, make the files available offline and refresh."
                            )
                    else:
                        snapshots = self.engine.list_snapshots(cfg["vaultDir"])
                except (ValueError, RuntimeError, OSError) as exc:
                    warnings.append(f"Vault: {exc}")
            return dict(config=cfg, files=files, snapshots=snapshots, warnings=warnings, watcher=watcher)

    def update_config(self, value):
        cfg = read_config(value)
        if cfg["watchEnabled"] and not self.windows:
            raise BadRequest("The game-exit watcher requires Windows.")
        check_local_directory(cfg["saveDir"], required=True)
        check_local_directory(cfg["vaultDir"], required=False)
        with self.lock:
            if self.stop.is_set():
                raise Conflict("Save Vault is closing.")
            save_config(self.path, cfg)
            if cfg != self.config:
                self.config = cfg
                self._reset_watcher()
            self.config_warning = ""
            return self.state()

    @staticmethod
    def _require_keys(body, keys):
        if set(body) != set(keys):
            raise BadRequest("Unexpected request fields.")

    def do(self, name, body):
        if name in ("pick-folder", "pick-archive"):
            self._require_keys(body, ())
            if not self.pick_lock.acquire(blocking=False):
                raise Conflict("A chooser is already open.")
            try:
                return {"path": self.picker("folder" if name == "pick-folder" else "archive")}
            finally:
                self.pick_lock.release()
        if name == "config":
            return self.update_config(body)
        if name == "quit":
            self._require_keys(body, ())
            # Queue shutdown behind any in-flight save transaction.
            with self.lock:
                return {"ok": True}
        with self.lock:
            if self.stop.is_set():
                raise Conflict("Save Vault is closing.")
            match name:
                case "backup":
                    self._require_keys(body, ())
                    self._require_folders()
                    if self.config["processName"] and self.windows:
                        self.assert_game_closed()
                    return self.engine.backup(self.config["saveDir"], self.config["vaultDir"])
                case "restore":
                    self._require_keys(body, ("id", "confirm"))
                    if body.get("confirm") is not True:
                        raise BadRequest("Confirm recovery after closing the game.")
                    ident = body.get("id")
                    if not isinstance(ident, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,150}", ident):
                        raise BadRequest("Invalid archive ID.")
                    self._require_folders()
                    if self.config["processName"] and self.windows:
                        self.assert_game_closed()
                    return self.engine.restore(self.config["saveDir"], self.config["vaultDir"], ident)
                case "import":
                    self._require_keys(body, ("path",))
                    if not self.config["vaultDir"]:
                        raise BadRequest("Select a vault folder first.")
                    archive = clean_path(body.get("path"), "the ZIP archive", required=True)
                    if Path(archive).suffix.lower() != ".zip":
                        raise BadRequest("Choose a Save Vault ZIP archive.")
                    return self.engine.import_archive(self.config["vaultDir"], archive)
                case _:
                    raise BadRequest("Unknown operation.")

    def _require_folders(self):
        if not self.config["saveDir"] or not self.config["vaultDir"]:
            raise BadRequest("Select the save folder and the vault first.")

    def stats_for_view(self):
        # Do not open launcher metadata merely for the main screen or while watching exits.
        with self.lock:
            cfg = dict(self.config)
            return self.stats(cfg["saveDir"]) if self.stats and cfg["saveDir"] else {}

    def detect_for_view(self):
        path = self.detector() if self.detector else None
        return {"paths": [path] if path else []}

    def assert_game_closed(self):
        try:
            running = self.lookup(self.config["processName"])
        except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as exc:
            raise Conflict("Could not verify the configured game process is closed. Review its name.") from exc
        if running:
            raise Conflict("Close the game before backing up or restoring saves.")

    def watch_once(self):
        with self.lock:
            cfg = self.config
            if self.stop.is_set() or not cfg["watchEnabled"]:
                return
            try:
                if not self.windows:
                    raise BadRequest("The game-exit watcher requires Windows.")
                if self.lookup(cfg["processName"]):
                    self.awaiting_exit = True
                    self.exit_samples = 0
                    self.watcher["status"] = "running"
                    self.watcher.pop("lastError", None)
                elif self.awaiting_exit:
                    self.exit_samples += 1
                    if self.exit_samples >= 2:
                        self.awaiting_exit = False
                        self.exit_samples = 0
                        self.watcher["status"] = "backup"
                        with self.request_activity():
                            snapshot = self.engine.backup_after_exit(cfg["saveDir"], cfg["vaultDir"])
                        if snapshot:
                            if not snapshot.get("unchanged", False):
                                self.watcher["lastBackup"] = snapshot.get("createdAt", "")
                        self.watcher.pop("lastError", None)
                        self.watcher["status"] = "waiting"
                else:
                    self.watcher["status"] = "waiting"
            except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as exc:
                self.exit_samples = 0
                self.watcher.update(status="error", lastError=str(exc))

    def watch(self):
        while not self.stop.is_set():
            self.watch_once()
            self.stop.wait(GAME_POLL_SECONDS)

    def should_stop(self, seconds):
        with self.lock:
            return not (self.windows and self.config["watchEnabled"]) and self.idle(seconds)


class LocalServer(ThreadingHTTPServer):
    daemon_threads = True
    block_on_close = False
    allow_reuse_address = False
    request_queue_size = 12

    def __init__(self, app, web_root):
        self.app = app
        self.web_root = Path(web_root)
        self.token = secrets.token_urlsafe(32)
        super().__init__(("127.0.0.1", 0), Handler)
        self.authority = f"127.0.0.1:{self.server_port}"
        self.origin = f"http://{self.authority}"
        self.url = f"{self.origin}/#token={self.token}"


class Handler(BaseHTTPRequestHandler):
    server_version = "SaveVault"
    sys_version = ""

    def setup(self):
        self.request.settimeout(8)
        super().setup()

    def log_message(self, *_):
        # No console/access logs containing paths, session tokens or user data.
        pass

    def do_HEAD(self):
        self.get(head=True)

    def do_GET(self):
        self.get(head=False)

    def get(self, *, head):
        if not self.valid_host():
            return self.error(HTTPStatus.FORBIDDEN, "This app is available on its private local address only.")
        if self.path in STATIC:
            filename, mime = STATIC[self.path]
            try:
                data = (self.server.web_root / filename).read_bytes()
            except OSError:
                return self.error(HTTPStatus.NOT_FOUND, "Resource not found.")
            return self.reply(HTTPStatus.OK, data, mime, head=head)
        if self.path in ("/api/state", "/api/stats", "/api/detect") and not head:
            if not self.authorized(require_origin=False):
                return
            with self.server.app.request_activity():
                try:
                    if self.path == "/api/state":
                        value = self.server.app.state()
                    elif self.path == "/api/stats":
                        value = self.server.app.stats_for_view()
                    else:
                        value = self.server.app.detect_for_view()
                    return self.json(HTTPStatus.OK, value)
                except (BadRequest, Conflict, ValueError, RuntimeError, OSError) as exc:
                    return self.error(HTTPStatus.BAD_REQUEST, str(exc))
                except Exception:
                    return self.error(HTTPStatus.INTERNAL_SERVER_ERROR, "The request could not be completed.")
        return self.error(HTTPStatus.NOT_FOUND, "Resource not found.")

    def do_POST(self):
        if not self.valid_host():
            return self.error(HTTPStatus.FORBIDDEN, "Use the app's local address.")
        names = {"config", "backup", "restore", "import", "quit", "pick-folder", "pick-archive"}
        if not self.path.startswith("/api/") or self.path[5:] not in names:
            return self.error(HTTPStatus.NOT_FOUND, "Operation not found.")
        if not self.authorized(require_origin=True):
            return
        types = self.headers.get_all("Content-Type") or []
        if len(types) != 1 or types[0].split(";", 1)[0].strip().lower() != "application/json":
            return self.error(HTTPStatus.UNSUPPORTED_MEDIA_TYPE, "Send JSON for this operation.")
        lengths = self.headers.get_all("Content-Length") or []
        if len(lengths) != 1 or self.headers.get_all("Transfer-Encoding") or not re.fullmatch(r"[0-9]{1,6}", lengths[0]):
            return self.error(HTTPStatus.BAD_REQUEST, "Invalid request length.")
        length = int(lengths[0])
        if not 0 < length <= MAX_REQUEST:
            return self.error(HTTPStatus.REQUEST_ENTITY_TOO_LARGE, "Request too large.")
        with self.server.app.request_activity():
            try:
                payload = self.rfile.read(length)
                if len(payload) != length:
                    raise BadRequest("Incomplete request.")
                body = json.loads(payload.decode("utf-8"))
                if not isinstance(body, dict):
                    raise BadRequest("Send a JSON object.")
                name = self.path[5:]
                value = self.server.app.do(name, body)
                self.json(HTTPStatus.OK, value)
                if name == "quit":
                    self.server.app.stop.set()
            except Conflict as exc:
                self.error(HTTPStatus.CONFLICT, str(exc))
            except (BadRequest, ValueError, RuntimeError, OSError, subprocess.SubprocessError) as exc:
                self.error(HTTPStatus.BAD_REQUEST, str(exc))
            except Exception:
                self.error(HTTPStatus.INTERNAL_SERVER_ERROR, "The operation could not be completed.")

    def valid_host(self):
        return (self.headers.get_all("Host") or []) == [self.server.authority]

    def authorized(self, *, require_origin):
        origins = self.headers.get_all("Origin") or []
        if (origins or require_origin) and origins != [self.server.origin]:
            self.error(HTTPStatus.FORBIDDEN, "This operation must come from the app tab.")
            return False
        if self.headers.get("Sec-Fetch-Site") not in (None, "same-origin", "none"):
            self.error(HTTPStatus.FORBIDDEN, "Cross-site requests are not allowed.")
            return False
        headers = self.headers.get_all("Authorization") or []
        if len(headers) != 1 or not secrets.compare_digest(
            headers[0].encode("latin-1"), f"Bearer {self.server.token}".encode("ascii")
        ):
            self.error(HTTPStatus.UNAUTHORIZED, "Open the session link from Save Vault.")
            return False
        return True

    def json(self, status, value):
        return self.reply(status, json.dumps(value, ensure_ascii=False, allow_nan=False).encode("utf-8"),
                          "application/json; charset=utf-8")

    def error(self, status, message):
        return self.json(status, {"error": message})

    def reply(self, status, data, mime, *, head=False):
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("X-Frame-Options", "DENY")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Cross-Origin-Opener-Policy", "same-origin")
        self.send_header("Content-Security-Policy",
                         "default-src 'none'; script-src 'self'; style-src 'self'; "
                         "img-src 'self' data:; connect-src 'self'; base-uri 'none'; "
                         "form-action 'none'; frame-ancestors 'none'; object-src 'none'")
        self.send_header("Connection", "close")
        self.end_headers()
        if not head and self.command != "HEAD":
            with contextlib.suppress(BrokenPipeError, ConnectionResetError, socket.timeout):
                self.wfile.write(data)


def open_session(url):
    if os.name == "nt":
        os.startfile(url)
        return True
    return webbrowser.open(url, new=1)


def main(web_root, argv=None):
    parser = argparse.ArgumentParser(description="Personal save backups and a local dashboard.")
    parser.add_argument("--no-browser", action="store_true", help="Print the local session URL for testing.")
    parser.add_argument("--config-path", type=Path, default=config_location(), help=argparse.SUPPRESS)
    parser.add_argument("--idle-timeout", type=int, default=DEFAULT_IDLE_SECONDS, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    if args.idle_timeout < 1:
        parser.error("Idle timeout must be at least one second.")
    try:
        with instance_lock(args.config_path.with_name(args.config_path.name + ".lock")):
            try:
                from .launcher_stats import discover_save_dir, read_stats
            except ImportError:
                discover_save_dir, read_stats = None, None
            app = App(args.config_path, detector=discover_save_dir, stats=read_stats)
            with LocalServer(app, web_root) as server:
                thread = threading.Thread(target=server.serve_forever, name="local-dashboard", daemon=True)
                watch_thread = threading.Thread(target=app.watch, name="game-exit-watcher", daemon=True)
                thread.start()
                watch_thread.start()
                try:
                    try:
                        opened = not args.no_browser and open_session(server.url)
                    except (OSError, webbrowser.Error):
                        opened = False
                    if not opened or os.name == "nt":
                        # The capability is printed only to the owner's launch console,
                        # never persisted or included in access logs. Reopen this same URL
                        # if the browser tab closes, especially during an opt-in watch.
                        print(server.url, flush=True)
                        if not args.no_browser and os.name == "nt":
                            print("Private local link: do not share. Reopen it if the tab closes. "
                                  "Keep this window open; press Ctrl+C to stop safely.", flush=True)
                    while not app.stop.wait(0.5):
                        if app.should_stop(args.idle_timeout):
                            app.stop.set()
                except KeyboardInterrupt:
                    app.stop.set()
                finally:
                    server.shutdown()
                    # Let a running backup/import/restore finish before releasing the process lock.
                    with app.lock:
                        pass
                    watch_thread.join(timeout=8)
    except (Conflict, OSError) as exc:
        print(str(exc), file=sys.stderr)
        return 1
    return 0
