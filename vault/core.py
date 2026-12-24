"""Portable, bounded backup/restore for a deliberately selected save root.

No registry, network, launcher database, account configuration, or arbitrary
recursive file discovery. ZIPs contain relative names only. Hashes detect
accidental corruption; they do not encrypt or authenticate a cloud account.
"""
from __future__ import annotations

import contextlib
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import stat
import struct
import tempfile
import threading
import unicodedata
import zipfile
import zlib

MAX_FILES = 2048
MAX_FILE = 64 << 20
MAX_TOTAL = 256 << 20
MAX_MANIFEST = 1 << 20
MAX_ARCHIVE = MAX_TOTAL + (8 << 20)
MAX_DIR_ENTRIES = 12000
CHUNK = 256 << 10
_ID = re.compile(r"[0-9]{8}T[0-9]{12}Z-[0-9a-f]{16}\Z")
_PROFILE = re.compile(r"[0-9a-fA-F]{16}\Z")
_GUID = re.compile(r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\Z")
_GROUP = re.compile(r"(?:Player|SARC[0-9]{4}|SettingsProfileSettings)~[0-9a-f]{16}\Z", re.I | re.ASCII)
_VERSION = re.compile(r"v[1-9][0-9]{0,8}\Z", re.I | re.ASCII)
_LEAVES = frozenset(("0", "1", "blobs", "manifest"))
_SHA = re.compile(r"[0-9a-f]{64}\Z")
_KINDS = {"manual", "after-exit", "pre-restore"}
_STAMP = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{1,6})?Z\Z")
_LOCK = threading.RLock()
_FOCUS = "Choose a dedicated save folder (not the game, launcher or user home folder)."
_BUSY = "Save files changed while being read. Close the game/emulator and try again."


class VaultError(ValueError):
    """Safe, human-readable validation error."""


def _utc(t: float | None = None) -> str:
    value = dt.datetime.now(dt.timezone.utc) if t is None else dt.datetime.fromtimestamp(t, dt.timezone.utc)
    return value.isoformat(timespec="microseconds").replace("+00:00", "Z")


def _ts(text: str) -> dt.datetime:
    if not isinstance(text, str) or not _STAMP.fullmatch(text):
        raise VaultError("Invalid snapshot timestamp.")
    try:
        return dt.datetime.fromisoformat(text[:-1] + "+00:00")
    except (ValueError, OverflowError) as e:
        raise VaultError("Invalid snapshot timestamp.") from e


def _new_id(created):
    return _ts(created).strftime("%Y%m%dT%H%M%S%fZ-") + secrets.token_hex(8)


def _path(v) -> Path:
    s = os.fspath(v)
    if not isinstance(s, str) or not s.strip() or "\0" in s:
        raise VaultError("Choose a local folder or file.")
    p = Path(s).expanduser()
    if ".." in p.parts or (os.name == "nt" and (s.startswith(("\\\\", "//")) or any(":" in c for c in p.parts[1:]))):
        raise VaultError("Network/device paths, streams and '..' are not supported. Select a local folder.")
    return Path(os.path.abspath(p))


def _link(st) -> bool:
    return stat.S_ISLNK(st.st_mode) or bool(getattr(st, "st_file_attributes", 0) & 0x400)


def _dir(p: Path, create=False, track=None):
    """Check each component before use; never follow directory reparse points."""
    for q in (*reversed(p.parents), p):
        try:
            st = q.lstat()
        except FileNotFoundError:
            if not create:
                raise
            try:
                q.mkdir(mode=0o700)
                if track is not None:
                    track.append(q)
            except FileExistsError:
                pass
            st = q.lstat()
        if _link(st) or not stat.S_ISDIR(st.st_mode):
            raise VaultError("Expected a local directory, not a link, reparse point or file.")
    return p


def _scope(p, label):
    home = Path.home().absolute()
    ignored = {"documents", "desktop", "downloads", "appdata", "local", "roaming", "program files",
               "program files (x86)", "windows", "users", "programdata"}
    # Exact special folders only; ordinary nested save locations remain valid.
    if not p.name or p == home or p in home.parents or p.name.casefold() in ignored:
        raise VaultError(f"Too broad a {label} folder. " + _FOCUS)


def _pair(save_dir, vault_dir):
    a, b = _path(save_dir), _path(vault_dir)
    _scope(a, "save")
    _scope(b, "vault")
    if a == b or a in b.parents or b in a.parents:
        raise VaultError("Save and vault directories must be separate, not inside one another.")
    _dir(a)
    # A Windows short (8.3) name, or a mounted volume alias, can refer to an
    # already-selected directory under a different string. Check identities too.
    existing = next(p for p in (b, *b.parents) if os.path.lexists(p))
    _dir(existing)
    if any(os.path.samefile(a, p) for p in (existing, *existing.parents)):
        raise VaultError("Save and vault directories overlap under a filesystem alias.")
    if existing == b and any(os.path.samefile(b, p) for p in (a, *a.parents)):
        raise VaultError("Save and vault directories overlap under a filesystem alias.")
    _dir(b, create=True)
    return a, b


def _stable(st):
    return (st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns)


def _same_open_identity(initial, opened, *, windows=None):
    if windows is None:
        windows = os.name == "nt"
    # Windows path-based and handle-based stat may report different change
    # timestamps (including creation/change time semantics). In both families
    # ctime is still compared before and after the read, separately.
    # Never relax volume/file ID, size or mtime, even on Windows.
    a, b = _stable(initial), _stable(opened)
    return a[:4] == b[:4] if windows else a == b


def _regular(st, limit):
    if _link(st) or not stat.S_ISREG(st.st_mode) or getattr(st, "st_nlink", 1) > 1:
        raise VaultError("Links, reparse points, hard-linked files and special files are not save data.")
    if not (0 <= st.st_size <= limit):
        raise VaultError("File exceeds the vault size limit.")


@contextlib.contextmanager
def _read(path: Path, limit, expected=None):
    _dir(path.parent)
    initial = path.lstat()
    _regular(initial, limit)
    if expected is not None and _stable(initial) != _stable(expected):
        raise VaultError(_BUSY)
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0))
    with os.fdopen(fd, "rb") as f:
        opened = os.fstat(fd)
        _regular(opened, limit)
        if not _same_open_identity(initial, opened):
            raise VaultError(_BUSY)
        yield f
        final_fd, final_path = os.fstat(fd), path.lstat()
        _regular(final_fd, limit)
        _regular(final_path, limit)
        if _stable(final_fd) != _stable(opened) or _stable(final_path) != _stable(initial):
            raise VaultError(_BUSY)


def _stream(source, dest=None, limit=MAX_FILE):
    h = hashlib.sha256()
    n = 0
    while True:
        chunk = source.read(min(CHUNK, limit - n + 1))
        if not chunk:
            return n, h.hexdigest()
        n += len(chunk)
        if n > limit:
            raise VaultError("Data exceeds its declared or permitted size.")
        h.update(chunk)
        if dest is not None:
            dest.write(chunk)


def _digest(p, expected=None, limit=MAX_FILE):
    with _read(p, limit, expected) as f:
        return _stream(f, limit=limit)[1]


def _generic(name: str):
    if not name or len(name.encode("utf-8")) > 160 or unicodedata.normalize("NFC", name) != name:
        return False
    if not name[0].isalnum() or name.strip(" .") != name or ".." in name:
        return False
    if not all(c.isalnum() or c in " _-.()[]" for c in name):
        return False
    folded = name.casefold()
    reserved = unicodedata.normalize("NFKC", folded).split(".")[0].rstrip(" .")
    if reserved in {"con", "aux", "prn", "nul", *(f"com{i}" for i in range(10)), *(f"lpt{i}" for i in range(10))}:
        return False
    base = folded.removesuffix(".bak")
    return base.endswith((".sav", ".save")) or bool(re.fullmatch(r"sgta[0-9]{2,8}", base))


def _shape(name):
    if not isinstance(name, str) or len(name) > 220:
        return None
    parts = name.split("/")
    if len(parts) == 1 and _generic(parts[0]):
        return "generic"
    if (len(parts) == 5 and _PROFILE.fullmatch(parts[0]) and _GUID.fullmatch(parts[1])
            and _GROUP.fullmatch(parts[2]) and _VERSION.fullmatch(parts[3]) and parts[4] in _LEAVES):
        return "native"
    return None


def _validate_set(names):
    if len(names) > MAX_FILES:
        raise VaultError("Too many save files.")
    folded = {n.casefold() for n in names}
    if len(folded) != len(names):
        raise VaultError("Duplicate or case-conflicting save name.")
    shapes = {_shape(n) for n in names}
    if None in shapes or len(shapes) > 1:
        raise VaultError("Unsupported or mixed save layout.")
    if "native" in shapes:
        containers = {}
        # Windows is usually case-insensitive; do not merge alternate parent spellings.
        identity = {}
        for n in names:
            parts = n.split("/")
            for depth in range(1,5):
                prefix = "/".join(parts[:depth])
                if identity.setdefault(prefix.casefold(), prefix) != prefix:
                    raise VaultError("Case-conflicting save directories.")
            key, leaf = n.rsplit("/", 1)
            containers.setdefault(key, set()).add(leaf)
        if any(leaves != _LEAVES for leaves in containers.values()):
            raise VaultError("Incomplete save container: expected 0, 1, blobs and manifest together.")
    return next(iter(shapes), None)


def _scan(root, empty_ok=True):
    _dir(root)
    result = {}
    seen = 0
    total = 0

    def entries(p):
        nonlocal seen
        _dir(p)
        out = []
        with os.scandir(p) as it:
            for ent in it:
                seen += 1
                if seen > MAX_DIR_ENTRIES:
                    raise VaultError("Too many directory entries. " + _FOCUS)
                out.append((ent.name, ent.stat(follow_symlinks=False)))
        return sorted(out, key=lambda x: x[0])

    def add(name, st):
        nonlocal total
        # DirEntry.stat() can report zero file IDs on Windows. The ordinary
        # lstat()/fstat() APIs are compared throughout instead.
        _regular(st, MAX_FILE)
        st = (root / name).lstat()
        _regular(st, MAX_FILE)
        total += st.st_size
        if total > MAX_TOTAL or len(result) >= MAX_FILES:
            raise VaultError("Save set exceeds the supported snapshot limits.")
        result[name] = st

    def inside(p, prefix, depth):
        rows = entries(p)
        if not rows:
            raise VaultError("Empty or incomplete save container. Close the game and retry.")
        for name, st in rows:
            rel = prefix + "/" + name
            if depth == 4:
                if name not in _LEAVES:
                    raise VaultError("Unrecognized file in save container; nothing was copied.")
                add(rel, st)
            else:
                pattern = {1: _GUID, 2: _GROUP, 3: _VERSION}[depth]
                if not pattern.fullmatch(name) or _link(st) or not stat.S_ISDIR(st.st_mode):
                    raise VaultError("Unrecognized directory in save container; nothing was copied.")
                inside(p / name, rel, depth + 1)

    base = entries(root)
    native = any(_PROFILE.fullmatch(n) for n, _ in base)
    for name, st in base:
        if native:
            if name in {"desktop.ini", ".DS_Store", "Thumbs.db"}:
                continue
            if not _PROFILE.fullmatch(name) or _link(st) or not stat.S_ISDIR(st.st_mode):
                raise VaultError("Unexpected entry in game save root. Select only the saves directory.")
            inside(root / name, name, 1)
        elif _generic(name):
            add(name, st)
    _validate_set(list(result))
    if not result and not empty_ok:
        raise VaultError("No supported save files found. " + _FOCUS)
    return result


def preview(save_dir):
    root = _path(save_dir)
    _scope(root, "save")
    return [{"name": n, "bytes": s.st_size, "modifiedAt": _utc(s.st_mtime)}
            for n, s in _scan(root).items()]


def _strict_object(pairs):
    out = {}
    for k, v in pairs:
        if k in out:
            raise VaultError("Duplicate manifest field.")
        out[k] = v
    return out


def _manifest(z, ident):
    infos = z.infolist()
    items = {}
    for item in infos:
        n = item.filename
        if (n in items or item.orig_filename != n or item.flag_bits & 1 or item.is_dir()
                or item.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                or item.file_size < 0 or item.file_size > (MAX_MANIFEST if n == "manifest.json" else MAX_FILE)):
            raise VaultError("Invalid ZIP member or unsupported compression.")
        typ = stat.S_IFMT(item.external_attr >> 16)
        if typ not in (0, stat.S_IFREG) or (item.external_attr & 0x400):
            raise VaultError("Only ordinary files are accepted in snapshots.")
        items[n] = item
    if "manifest.json" not in items:
        raise VaultError("Not a Save Vault snapshot.")
    with z.open(items.pop("manifest.json")) as f:
        raw = f.read(MAX_MANIFEST + 1)
    if len(raw) > MAX_MANIFEST:
        raise VaultError("Manifest is too large.")
    data = json.loads(raw.decode("utf-8"), object_pairs_hook=_strict_object)
    if not isinstance(data, dict) or set(data) != {"format", "version", "id", "createdAt", "kind", "files"}:
        raise VaultError("Invalid snapshot manifest.")
    if data["format"] != "vice-city-save-vault" or type(data["version"]) is not int or data["version"] != 1:
        raise VaultError("Unsupported snapshot format.")
    if not isinstance(data["id"], str) or not _ID.fullmatch(data["id"]) or (ident and data["id"] != ident):
        raise VaultError("Snapshot identifier does not match the archive.")
    when = _ts(data["createdAt"])
    if data["id"].split("-")[0] != when.strftime("%Y%m%dT%H%M%S%fZ"):
        raise VaultError("Snapshot ID and timestamp disagree.")
    if not isinstance(data["kind"], str) or data["kind"] not in _KINDS:
        raise VaultError("Invalid snapshot kind.")
    rows = data["files"]
    if not isinstance(rows, list) or not 1 <= len(rows) <= MAX_FILES:
        raise VaultError("Invalid number of saved files.")
    total = 0
    for row in rows:
        if not isinstance(row, dict) or set(row) != {"name", "bytes", "modifiedAt", "sha256"}:
            raise VaultError("Invalid saved file metadata.")
        name, size, digest = row["name"], row["bytes"], row["sha256"]
        if not _shape(name) or type(size) is not int or not 0 <= size <= MAX_FILE:
            raise VaultError("Unsafe member name or size.")
        if not isinstance(digest, str) or not _SHA.fullmatch(digest):
            raise VaultError("Invalid saved file digest.")
        _ts(row["modifiedAt"])
        entry = items.pop("data/" + name, None)
        if entry is None or entry.file_size != size:
            raise VaultError("Manifest does not match ZIP contents.")
        total += size
    _validate_set([r["name"] for r in rows])
    if items or total > MAX_TOTAL:
        raise VaultError("Unexpected ZIP contents or excessive expanded size.")
    return data


def _archive(p, ident=None, full=False, stage=None):
    """Check bounded central directory before allocating ZIP entry objects."""
    try:
        with _read(p, MAX_ARCHIVE) as f:
            length = os.fstat(f.fileno()).st_size
            if length < 22:
                raise VaultError("Truncated snapshot.")
            f.seek(-22, os.SEEK_END)
            sig, disk, disk2, n, count, size, start, comment = struct.unpack("<4s4H2LH", f.read(22))
            if (sig != b"PK\x05\x06" or disk or disk2 or comment or n != count or not 2 <= n <= MAX_FILES + 1
                    or size > 1 << 20 or size < n * 46 or start + size + 22 != length):
                raise VaultError("Invalid or oversized snapshot ZIP directory.")
            f.seek(0)
            with zipfile.ZipFile(f) as z:
                if len(z.infolist()) != count:
                    raise VaultError("ZIP directory length mismatch.")
                m = _manifest(z, ident)
                if full or stage is not None:
                    for idx, row in enumerate(m["files"]):
                        out = (stage / str(idx)).open("xb") if stage is not None else contextlib.nullcontext(None)
                        with out as sink, z.open("data/" + row["name"]) as source:
                            sz, h = _stream(source, sink, row["bytes"])
                            if sz != row["bytes"] or h != row["sha256"]:
                                raise VaultError("Snapshot integrity check failed; no save files were replaced.")
                            if sink is not None:
                                sink.flush()
                                os.fsync(sink.fileno())
                        if stage is not None:
                            ns = int(_ts(row["modifiedAt"]).timestamp() * 1_000_000_000)
                            os.utime(stage / str(idx), ns=(ns, ns))
                return m
    except VaultError:
        raise
    except (zipfile.BadZipFile, EOFError, UnicodeError, json.JSONDecodeError,
            zlib.error, NotImplementedError, OverflowError, TypeError, RecursionError, RuntimeError, struct.error) as e:
        raise VaultError("Unreadable or corrupted snapshot. No save files were replaced.") from e


def _info(m):
    return {"id":m["id"], "createdAt":m["createdAt"], "kind":m["kind"],
            "files":len(m["files"]), "bytes":sum(r["bytes"] for r in m["files"]),
            "latestSaveAt":max(r["modifiedAt"] for r in m["files"])}


def _candidates(directory):
    _dir(directory)
    with os.scandir(directory) as entries:
        found = []
        for i, en in enumerate(entries):
            if i >= MAX_DIR_ENTRIES:
                raise VaultError("Vault folder is too large; choose a dedicated vault.")
            if en.name.endswith(".zip") and _ID.fullmatch(en.name[:-4]):
                found.append(en.name[:-4])
    return sorted(found, reverse=True)


def list_snapshot_status(vault_dir):
    """Report manifest-validated local snapshots and the number not readable here.

    A cloud placeholder, offline file or corrupt entry is not equivalent to an
    empty vault. Payload hashes are checked by restore/import, not during listing.
    """
    directory = _path(vault_dir)
    _scope(directory, "vault")
    _dir(directory, create=True)
    valid = []
    unavailable = 0
    for ident in _candidates(directory):
        try:
            valid.append(_info(_archive(directory / (ident + ".zip"), ident)))
        except (OSError, VaultError):
            unavailable += 1
    return {"snapshots": valid, "unavailable": unavailable}


def list_snapshots(vault_dir):
    return list_snapshot_status(vault_dir)["snapshots"]


def _no_replace(source, dest):
    """Publish a complete file atomically, never clobbering another writer."""
    _dir(source.parent)
    _dir(dest.parent)
    if os.name == "nt":
        # Unlike POSIX rename, Windows rename fails when dest already exists.
        os.rename(source, dest)
    else:
        os.link(source, dest, follow_symlinks=False)
        source.unlink()


@contextlib.contextmanager
def _operation(*paths):
    # Local-only OS file locks, released by the OS if the application stops.
    h = hashlib.sha256(os.fsencode(Path.home())).hexdigest()[:16]
    base = _dir(_path(tempfile.gettempdir()) / ("vice-save-vault-locks-" + h), create=True)
    if os.name != "nt" and (base.stat().st_uid != os.getuid() or base.stat().st_mode & 0o077):
        raise VaultError("Unsafe lock directory permissions.")
    with _LOCK, contextlib.ExitStack() as stack:
        for path in sorted({os.path.normcase(str(p)) for p in paths}):
            fpath = base / (hashlib.sha256(os.fsencode(path)).hexdigest() + ".lock")
            if os.path.lexists(fpath):
                _regular(fpath.lstat(), 8)
            fd = os.open(fpath, os.O_CREAT | os.O_RDWR | getattr(os, "O_NOFOLLOW", 0), 0o600)
            f = stack.enter_context(os.fdopen(fd, "r+b"))
            _regular(os.fstat(fd), 8)
            try:
                if os.name == "nt":
                    import msvcrt
                    if os.fstat(fd).st_size == 0:
                        f.write(b"0"); f.flush()
                    f.seek(0)
                    msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
                else:
                    import fcntl
                    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError as e:
                raise VaultError("Another backup or restore is running. Please retry.") from e
        yield


def _same_contents(m):
    return sorted((r["name"], r["bytes"], r["sha256"]) for r in m["files"])


def _durable_dir(directory):
    if os.name != "nt":
        fd = os.open(directory, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


def _backup(root, directory, kind, before=None):
    before = _scan(root, empty_ok=False) if before is None else before
    if not before:
        raise VaultError("Nothing to back up.")
    created = _utc()
    ident = _new_id(created)
    m = {"format":"vice-city-save-vault","version":1,"id":ident,"createdAt":created,"kind":kind,"files":[]}
    fd, tempname = tempfile.mkstemp(prefix=".vicevault-backup-", suffix=".part", dir=directory)
    tmp = Path(tempname)
    try:
        with os.fdopen(fd, "w+b") as output:
            with zipfile.ZipFile(output, "w", zipfile.ZIP_DEFLATED, compresslevel=4, allowZip64=False) as z:
                for name, st in sorted(before.items()):
                    with _read(root / name, MAX_FILE, st) as source, z.open("data/" + name, "w") as member:
                        size, h = _stream(source, member, st.st_size)
                    if size != st.st_size:
                        raise VaultError(_BUSY)
                    m["files"].append({"name":name,"bytes":size,"modifiedAt":_utc(st.st_mtime),"sha256":h})
                z.writestr("manifest.json", json.dumps(m, separators=(",", ":"), ensure_ascii=False).encode("utf-8"))
            output.flush()
            os.fsync(output.fileno())
        _archive(tmp, ident, full=True)
        for row in m["files"]:
            if _digest(root / row["name"], before[row["name"]]) != row["sha256"]:
                raise VaultError(_BUSY)
        after = _scan(root)
        if {n:_stable(s) for n,s in before.items()} != {n:_stable(s) for n,s in after.items()}:
            raise VaultError(_BUSY)
        if kind != "pre-restore":
            for old_id in _candidates(directory):
                old_file = directory / (old_id + ".zip")
                try:
                    old = _archive(old_file, old_id)
                    if old["kind"] == "pre-restore":
                        continue
                    if _same_contents(old) == _same_contents(m):
                        _archive(old_file, old_id, full=True)
                        return old, True
                except (OSError, VaultError):
                    continue
                break
        _no_replace(tmp, directory / (ident + ".zip"))
        _durable_dir(directory)
        return m, False
    finally:
        tmp.unlink(missing_ok=True)


def _create(save_dir, vault_dir, kind):
    root, directory = _pair(save_dir, vault_dir)
    with _operation(root, directory):
        m, unchanged = _backup(root, directory, kind)
    return {**_info(m), "unchanged":unchanged}


def backup(save_dir, vault_dir):
    return _create(save_dir, vault_dir, "manual")


def backup_after_exit(save_dir, vault_dir):
    return _create(save_dir, vault_dir, "after-exit")


def import_archive(vault_dir, archive_file):
    directory = _path(vault_dir)
    _scope(directory, "vault")
    _dir(directory, create=True)
    origin = _path(archive_file)
    with _operation(directory):
        fd, name = tempfile.mkstemp(dir=directory, prefix=".vicevault-import-", suffix=".part")
        tmp = Path(name)
        try:
            with os.fdopen(fd, "wb") as target, _read(origin, MAX_ARCHIVE) as source:
                _stream(source, target, MAX_ARCHIVE)
                target.flush(); os.fsync(target.fileno())
            m = _archive(tmp, full=True)
            dest = directory / (m["id"] + ".zip")
            if os.path.lexists(dest):
                if _digest(tmp, limit=MAX_ARCHIVE) != _digest(dest, limit=MAX_ARCHIVE):
                    raise VaultError("Snapshot ID already exists with different content; no file was replaced.")
                return {**_info(m), "unchanged":True}
            _no_replace(tmp, dest)
            _durable_dir(directory)
            return {**_info(m), "unchanged":False}
        finally:
            tmp.unlink(missing_ok=True)


def restore(save_dir, vault_dir, id):
    """Caller confirms before invoking. Never prune unrelated existing files."""
    if not isinstance(id, str) or not _ID.fullmatch(id):
        raise VaultError("Invalid snapshot ID.")
    root, directory = _pair(save_dir, vault_dir)
    with _operation(root, directory):
        work = Path(tempfile.mkdtemp(prefix=".vicevault-restore-", dir=root.parent))
        preserve = False
        rollback_id = None
        try:
            new = _dir(work / "new", create=True)
            old = _dir(work / "old", create=True)
            m = _archive(directory / (id + ".zip"), id, stage=new)
            cur = _scan(root)
            if not cur and any(x.name not in {"desktop.ini", ".DS_Store", "Thumbs.db"} for x in root.iterdir()):
                raise VaultError("Restore to the matching save root or a truly empty folder, not a game installation.")
            family = _validate_set([r["name"] for r in m["files"]])
            if cur and _validate_set(list(cur)) != family:
                raise VaultError("Snapshot and destination use different save layouts.")
            if family == "native" and cur:
                target_profiles = {tuple(n.casefold().split("/")[:2]) for n in cur}
                archive_profiles = {tuple(r["name"].casefold().split("/")[:2]) for r in m["files"]}
                if target_profiles != archive_profiles:
                    raise VaultError("Profile/game IDs differ. Restore using the same profile or select an empty folder; IDs are never rewritten.")
                # A higher retained version inside the very same container could
                # override the imported version in the emulator. Never fake success.
                vmap = {}
                for row in m["files"]:
                    parts = row["name"].casefold().split("/")
                    grp, ver = "/".join(parts[:3]), int(parts[3][1:])
                    vmap[grp] = max(ver, vmap.get(grp, 0))
                for name in cur:
                    parts = name.casefold().split("/")
                    group = "/".join(parts[:3])
                    if group in vmap and int(parts[3][1:]) > vmap[group]:
                        raise VaultError("Destination has a newer container version. Back it up, then restore into an empty save folder; extra versions are never removed.")
            lookup = {name.casefold(): name for name in cur}
            dirs = {}
            for n in cur:
                parts = n.split("/")
                for stop in range(1, len(parts)):
                    prefix = "/".join(parts[:stop])
                    dirs[prefix.casefold()] = prefix
            todo = []
            for i, row in enumerate(m["files"]):
                name = lookup.get(row["name"].casefold(), row["name"])
                if name not in cur:
                    bits = name.split("/")
                    for stop in range(len(bits)-1, 0, -1):
                        old_prefix = dirs.get("/".join(bits[:stop]).casefold())
                        if old_prefix is not None:
                            name = old_prefix + "/" + "/".join(bits[stop:])
                            break
                dest = root / name
                existed = name in cur
                if existed and _digest(dest, cur[name]) == row["sha256"]:
                    continue
                if not existed and os.path.lexists(dest):
                    raise VaultError("Destination collides with an unrecognized file or directory.")
                todo.append((i, row, name, existed))
            if not todo:
                return {**_info(m), "changedFiles":0, "unchanged":True}
            safe_rows = {}
            if cur:
                safety, _ = _backup(root, directory, "pre-restore", before=cur)
                rollback_id = safety["id"]
                safe_rows = {r["name"]:r for r in safety["files"]}
            done = []
            made_dirs = []
            try:
                for i, row, name, existed in todo:
                    dest = root / name
                    _dir(dest.parent, create=True, track=made_dirs)
                    saved = old / str(i)
                    if existed:
                        if _digest(dest, cur[name]) != safe_rows[name]["sha256"]:
                            raise VaultError(_BUSY)
                        os.rename(dest, saved)
                    done.append((dest, saved if existed else None, row, False))
                    if existed and _digest(saved) != safe_rows[name]["sha256"]:
                        raise VaultError(_BUSY)
                    _no_replace(new / str(i), dest)
                    done[-1] = (dest, saved if existed else None, row, True)
                # Re-read each installed file while original bytes are still available.
                for path, _, row, _ in done:
                    if _digest(path) != row["sha256"]:
                        raise VaultError("The destination changed during restore.")
                for parent in {d[0].parent for d in done}:
                    _durable_dir(parent)
            except BaseException as e:
                failures = []
                for dest, saved, row, wrote in reversed(done):
                    try:
                        _dir(dest.parent)
                        if wrote and os.path.lexists(dest):
                            if _digest(dest) != row["sha256"]:
                                raise VaultError("A restored file was subsequently changed externally.")
                            os.rename(dest, work / ("rolled-back-" + secrets.token_hex(8)))
                        if saved and os.path.lexists(saved):
                            _no_replace(saved, dest)
                    except (OSError, VaultError) as rollback_err:
                        failures.append(rollback_err)
                for d in reversed(made_dirs):
                    try: d.rmdir()
                    except OSError: pass
                if failures:
                    preserve = True
                    raise VaultError(f"Restore interrupted; external changes were preserved. Recovery files: {work}. Pre-restore snapshot: {rollback_id or 'none'}.") from e
                raise
            return {**_info(m), "changedFiles":len(done), "unchanged":False,
                    **({"previousId":rollback_id} if rollback_id else {})}
        finally:
            if not preserve:
                shutil.rmtree(work)
