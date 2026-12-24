"""Package an already-built Windows x64 executable with notices and SHA-256."""
from __future__ import annotations

import argparse
import hashlib
from importlib.metadata import distribution
from pathlib import Path
import stat
import struct
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
NAME = "vice-city-save-vault-windows-x64"
EXE_NAME = "Vice City Save Vault.exe"
BUILD_DEPS = ("altgraph", "packaging", "pefile", "pyinstaller",
              "pyinstaller-hooks-contrib", "pywin32-ctypes", "setuptools")


def require_x64_pe(data):
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError("Expected Windows PE executable")
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if pe + 26 > len(data) or data[pe:pe + 4] != b"PE\0\0":
        raise ValueError("Malformed Windows PE executable")
    machine = struct.unpack_from("<H", data, pe + 4)[0]
    optional_magic = struct.unpack_from("<H", data, pe + 24)[0]
    if machine != 0x8664 or optional_magic != 0x20B:
        raise ValueError("Executable is not Windows x86-64")


def write_member(z, name, data):
    info = ZipInfo(f"{NAME}/{name}")
    info.create_system = 3
    info.external_attr = (stat.S_IFREG | 0o644) << 16
    z.writestr(info, data, compress_type=ZIP_DEFLATED, compresslevel=9)


def notices():
    for name in BUILD_DEPS:
        package = distribution(name)
        matching = sorted(p for p in (package.files or ())
                          if p.parts[0].endswith(".dist-info")
                          and p.name.lower().startswith(("license", "copying", "notice")))
        if not matching:
            raise ValueError(f"No dependency license found for {name}")
        for path in matching:
            yield f"licenses/{name}/{path.name}", package.locate_file(path).read_bytes()


def build(executable, output):
    if executable.is_symlink() or not executable.is_file() or executable.stat().st_size > 64 << 20:
        raise ValueError("Expected one ordinary executable under 64 MiB")
    pe = executable.read_bytes()
    require_x64_pe(pe)
    output.mkdir(parents=True, exist_ok=True)
    artifact = output / f"{NAME}.zip"
    with ZipFile(artifact, "w") as bundle:
        write_member(bundle, EXE_NAME, pe)
        for filename in ("README.md", "SECURITY.md", "LICENSE"):
            file = ROOT / filename
            if file.is_file():
                write_member(bundle, filename, file.read_bytes())
        license_file = ROOT / "licenses" / "CPython-3.14.11-LICENSE.txt"
        write_member(bundle, f"licenses/{license_file.name}", license_file.read_bytes())
        for path, data in notices():
            write_member(bundle, path, data)
    with ZipFile(artifact) as bundle:
        if bundle.testzip() is not None:
            raise ValueError("Standalone ZIP integrity verification failed")
    digest = hashlib.sha256(artifact.read_bytes()).hexdigest()
    artifact.with_suffix(".zip.sha256").write_text(
        f"{digest}  {artifact.name}\n", encoding="ascii", newline="\n"
    )
    print(f"Windows x64 EXE: {len(pe):,} bytes")
    print(f"{artifact.name}: {artifact.stat().st_size:,} bytes")
    print(f"SHA256 {digest}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    args = parser.parse_args()
    build(args.executable, args.output)
