"""Small, read-only adapter for Americas Launcher's local backup index.

No network, no save/ZIP content, no executable discovery and no writes. The
index is a hint, not an instruction to scan a path. Fields not named below are
ignored and are never emitted. A backup utility, not an in-game stat decoder.
"""
from __future__ import annotations

import ctypes
import json
import os
import re
import stat
import unicodedata
from datetime import datetime, timezone
from pathlib import Path

_INDEX_LIMIT = 2 * 1024 * 1024
_CONFIG_LIMIT = 256 * 1024
_MAX_ENTRIES = 3000
_HISTORY_LIMIT = 32
_REPARSE = getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)
_TITLE_ID = re.compile(r"[0-9a-fA-F]{8}\Z", re.ASCII)
_UTC_TIMESTAMP = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,7})?(?:Z|[+-]\d{2}:\d{2})\Z", re.ASCII)
# Backups by this launcher build, not arbitrary archive/JSON names.
_BACKUP_NAME = re.compile(r"backup-\d{8}-\d{6}(?:[-_][0-9A-Za-z_-]{1,32})?\.zip\Z", re.ASCII | re.IGNORECASE)


def _local_data() -> Path | None:
    if os.name != "nt":
        return None
    # LOCALAPPDATA can be virtualized by a host (desktop sandbox, stores).
    # Get the user's registered Local AppData instead of reading arbitrary env vars.
    from ctypes import wintypes

    try:
        fn = ctypes.windll.shell32.SHGetFolderPathW
        fn.argtypes = [wintypes.HWND, ctypes.c_int, wintypes.HANDLE,
                       wintypes.DWORD, wintypes.LPWSTR]
        fn.restype = ctypes.c_long

        def folder(number):
            buf = ctypes.create_unicode_buffer(32768)
            if fn(None, number, None, 0, buf) == 0 and buf.value:
                return Path(buf.value)
            return None

        return _installed_root(folder(0x001C), folder(0x0028))
    except (AttributeError, OSError):
        return None


def _installed_root(registered, profile) -> Path | None:
    # Desktop sandboxes can virtualize even CSIDL_LOCAL_APPDATA, whereas
    # CSIDL_PROFILE can still name the correct real user home. Honor either
    # exact native location only when the ordinary launcher metadata is present.
    roots = [registered]
    if profile is not None and _local_abs(profile):
        roots.append(profile / "AppData" / "Local")
    for p in roots:
        if p is not None and _ordinary(p / "AmericasLauncher" / "save-backups" / "index.json",
                                        directory=False):
            return p
    return None


def _local_abs(path: Path) -> bool:
    # Do not let a path from the index trigger a network-share probe.
    return (path.is_absolute() and ".." not in path.parts
            and not str(path).startswith(("\\\\", "//"))
            and (os.name != "nt" or re.fullmatch(r"[a-zA-Z]:", path.drive) is not None))


def _ordinary(path: Path, *, directory: bool) -> bool:
    if not _local_abs(path):
        return False
    try:
        chain = [*reversed(path.parents), path]
        for i, part in enumerate(chain):
            s = part.lstat()
            if stat.S_ISLNK(s.st_mode) or getattr(s, "st_file_attributes", 0) & _REPARSE:
                return False
            if i < len(chain) - 1 or directory:
                if not stat.S_ISDIR(s.st_mode):
                    return False
            elif not stat.S_ISREG(s.st_mode):
                return False
        return True
    except (OSError, ValueError):
        return False


def _json_file(path: Path, limit: int):
    if not _ordinary(path, directory=False):
        return None
    try:
        before = path.lstat()
        if before.st_size > limit:
            return None
        flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0)
        fd = os.open(path, flags)
        with os.fdopen(fd, "rb") as f:
            s = os.fstat(fd)
            if (not stat.S_ISREG(s.st_mode) or s.st_size > limit
                    or not os.path.samestat(before, s)):
                return None
            raw = f.read(limit + 1)
            end = os.fstat(fd)
            if (len(raw) > limit or end.st_size != len(raw)
                    or end.st_mtime_ns != s.st_mtime_ns):
                return None
        return json.loads(raw.decode("utf-8-sig"))
    except (OSError, ValueError, UnicodeError, RecursionError):
        return None


def _candidate(raw, base: Path) -> Path | None:
    if not isinstance(raw, (str, Path)) or not 1 <= len(str(raw)) <= 4096:
        return None
    p = Path(raw)
    if not _local_abs(p):
        return None
    try:
        rel = p.relative_to(base)
    except ValueError:
        return None
    parts = rel.parts
    if len(parts) != 4 or [v.lower() for v in parts[:2]] != ["vodka", "data"]:
        return None
    if not _TITLE_ID.fullmatch(parts[2]) or parts[3].lower() != "saves":
        return None
    return p


def _records(base: Path):
    doc = _json_file(base / "AmericasLauncher" / "save-backups" / "index.json", _INDEX_LIMIT)
    if not isinstance(doc, list) or len(doc) > _MAX_ENTRIES:
        return []
    out = []
    for row in doc:
        if not isinstance(row, dict) or row.get("Source") != "Vodka":
            continue
        target = _candidate(row.get("SourcePath"), base)
        if target is not None:
            out.append((target, row))
    return out


def _utc(value) -> str | None:
    if not isinstance(value, str) or not _UTC_TIMESTAMP.fullmatch(value):
        return None
    try:
        # .NET emits seven fractional digits; 3.10 accepts only three/six.
        value = re.sub(r"\.(\d{1,7})", lambda m: "." + m[1][:6].ljust(6, "0"), value)
        t = datetime.fromisoformat(value.replace("Z", "+00:00"))
        return t.astimezone(timezone.utc).isoformat(timespec="microseconds").replace("+00:00", "Z")
    except (ValueError, OverflowError):
        return None


def _number(value, maximum):
    return value if type(value) is int and 0 <= value <= maximum else None


def _title(value) -> str | None:
    if not isinstance(value, str) or not 1 <= len(value) <= 144:
        return None
    # Titles are displayed locally only; drop control/bidi chars, paths and markup.
    if any(unicodedata.category(c).startswith("C") or c in "<>/\\" for c in value):
        return None
    return value.strip() or None


def detect_save_dirs() -> list[str]:
    """Options for an explicit folder picker, never bind a profile automatically."""
    base = _local_data()
    if base is None:
        return []
    paths = {p for p, _ in _records(base)}
    if len(paths) > 16:
        return []
    return sorted(str(p) for p in paths if _ordinary(p, directory=True))


def discover_save_dir() -> str | None:
    """Suggest one narrowly validated existing save root, never choose between profiles/titles."""
    base = _local_data()
    if base is None:
        return None
    paths = {p for p, row in _records(base)}
    if len(paths) != 1:
        return None
    path = paths.pop()
    return str(path) if _ordinary(path, directory=True) else None


def _empty() -> dict:
    return {"available": False, "source": "Americas Launcher",
            "playtime_seconds": None, "last_played": None, "last_saved_utc": None,
            "slot_count": None, "latest_title": None, "launcher_backup_count": None,
            "progress_percent": None, "history": []}


def read_stats(save_dir) -> dict:
    """Return bounded local metrics for this exact source, never raw config or index rows.

    The retained index is a backup history, not a series of game sessions.
    PlayTime.vodka.Seconds is runner-level time and is suppressed if the index
    mentions another compatible title. No documented scale for Progress has
    been validated, so progress_percent remains None in this adapter.
    """
    result = _empty()
    base = _local_data()
    if base is None:
        return result
    selected = _candidate(save_dir, base)
    if selected is None or not _ordinary(selected, directory=True):
        return result
    records = _records(base)
    by_file = {}
    for path, row in records:
        if path != selected:
            continue
        when = _utc(row.get("CreatedUtc"))
        file = row.get("File")
        if not when or not isinstance(file, str) or not _BACKUP_NAME.fullmatch(file):
            continue
        key = file.lower()
        info = {
            "created_utc": when, "saved_utc": _utc(row.get("SavedAtUtc")),
            "slots": _number(row.get("SlotsInSave"), 100000),
            "bytes": _number(row.get("Bytes"), 2**53 - 1),
            "manual": row.get("Manual") if type(row.get("Manual")) is bool else None,
        }
        if key not in by_file or by_file[key][0]["created_utc"] < when:
            by_file[key] = (info, _title(row.get("Title")))
    if not by_file:
        return result
    ordered = sorted(by_file.values(), key=lambda item: item[0]["created_utc"], reverse=True)
    most_recent = max(ordered, key=lambda x: (x[0]["saved_utc"] or "", x[0]["created_utc"]))
    result.update(available=True, last_saved_utc=most_recent[0]["saved_utc"],
                  slot_count=most_recent[0]["slots"], latest_title=most_recent[1],
                  launcher_backup_count=len(ordered),
                  history=[entry for entry, _ in ordered[:_HISTORY_LIMIT]])
    if len({path for path, _ in records}) == 1:
        doc = _json_file(base / "AmericasLauncher" / "config.json", _CONFIG_LIMIT)
        plays = doc.get("PlayTime") if isinstance(doc, dict) else None
        runner = plays.get("vodka") if isinstance(plays, dict) else None
        if isinstance(runner, dict):
            result.update(playtime_seconds=_number(runner.get("Seconds"), 2**53 - 1),
                          last_played=_utc(runner.get("LastPlayed")))
    return result
