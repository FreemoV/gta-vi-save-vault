"""Build the portable source ZIP from an explicit set of source files."""

import argparse
import hashlib
from pathlib import Path
import stat
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = "vice-city-save-vault-windows"
REQUIRED = (
    "main.py",
    "Launch Save Vault.cmd",
    "README.md",
    "SECURITY.md",
    "vault/app.py",
    "vault/core.py",
    "web/index.html",
    "web/app.js",
    "web/style.css",
)
ALLOWED_WEB_EXTENSIONS = {".html", ".js", ".css", ".svg", ".woff2", ".webp", ".png"}
MAX_ASSET_BYTES = 4 * 1024 * 1024


def source(relative):
    path = ROOT / relative
    for part in (path, *path.parents):
        if part == ROOT:
            break
        attrs = part.lstat()
        if part.is_symlink() or getattr(attrs, "st_file_attributes", 0) & 0x400:
            raise ValueError(f"Refusing source symlink or reparse point: {relative}")
    if not stat.S_ISREG(path.stat().st_mode):
        raise ValueError(f"Not a regular source file: {relative}")
    if path.stat().st_size > MAX_ASSET_BYTES:
        raise ValueError(f"Source file too large: {relative}")
    return path


def project_files():
    files = set(REQUIRED)
    for folder, extensions in (("vault", {".py"}), ("web", ALLOWED_WEB_EXTENSIONS)):
        for path in (ROOT / folder).rglob("*"):
            rel = path.relative_to(ROOT)
            if path.suffix.casefold() in extensions and not any(
                segment.startswith(".") or segment == "__pycache__" for segment in rel.parts
            ):
                files.add(rel.as_posix())
    for optional in ("LICENSE",):
        if (ROOT / optional).exists():
            files.add(optional)
    return [(relative, source(relative)) for relative in sorted(files)]


def build(output):
    files = project_files()
    output.mkdir(parents=True, exist_ok=True)
    target = output / f"{PACKAGE}.zip"
    with ZipFile(target, "w", compression=ZIP_DEFLATED, compresslevel=9) as bundle:
        for relative, path in files:
            info = ZipInfo(f"{PACKAGE}/{relative}")
            info.create_system = 3
            info.external_attr = (stat.S_IFREG | 0o644) << 16
            bundle.writestr(info, path.read_bytes(), compress_type=ZIP_DEFLATED, compresslevel=9)
    with ZipFile(target) as bundle:
        if bundle.testzip() is not None:
            raise ValueError("ZIP verification failed")
    digest = hashlib.sha256(target.read_bytes()).hexdigest()
    checksum = target.with_suffix(".zip.sha256")
    checksum.write_text(f"{digest}  {target.name}\n", encoding="ascii", newline="\n")
    print(f"{target.name}: {target.stat().st_size:,} bytes, {len(files)} files")
    print(f"SHA256 {digest}")
    return target


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    build(parser.parse_args().output)
