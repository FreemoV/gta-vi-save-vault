"""Generate embedded release notices for the exact locked MSVC target graph.

Build-time only; no secrets, user files, or runtime network. Missing license text
fails closed. Explicit pinned WebView2 upstream notices cover the statically linked
Microsoft SDK loader, not merely the Rust bindings license.
"""
from __future__ import annotations
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-pc-windows-msvc"
RUST = "1.100.1"
SDK_LOADER_SHA = "89c6b872783b8f6c3cedbff618adb42082d455c615453ae10cfc753f1e8f25d8"
PINNED_NOTICES = {
    "webview2-rs-MIT.txt": "0dcf41516e608bbcb6cdc5229feb7b86fe4a643b85e7df251133c93408fdac73",
    "Microsoft-WebView2-1.0.3800.47-LICENSE.txt": "0af8f1b807512aae39c2ac1aa4d0cae65cabecb6fd554b8439a5162a0d6eca55",
    "Microsoft-WebView2-1.0.3800.47-NOTICE.txt": "106423785c5b7eba0a8e61d1837f2132e9c828e20ad530f565d981c1df60dd90",
}
# Exact frozen read-only decoder source/reference and dependency notices.
DECODER_NOTICES = {
    "byteorder-1.5.1-COPYING": "01c266bced4a434da0051174d6bee16a4c82cf634e2679b6155d40d75012390f",
    "byteorder-1.5.1-LICENSE-MIT": "0f96a83840e146e43c0ec96a22ec1f392e0680e6c1226e6f3ba87e0740af850f",
    "byteorder-1.5.1-UNLICENSE": "7e12e5df4bae12cb21581ba157ced20e1986a0508dd10d0e8a4ab9a4cf94e85c",
    "crc-3.4.0-LICENSE-APACHE": "470355a7eed93fcc4281ec2e0f82ca3b94e7af1e4d83629f91de8cfac34d750e",
    "crc-3.4.0-LICENSE-MIT": "3488679340a49ecc34d342c4009d2dabf76f4a21f12aec2ca99b15805d656544",
    "crc-catalog-2.5.0-Apache-2.0.txt": "d3cdb764b98283ee7c3a3cea8d374e2a2957322374378d1f3263f4d512741fc3",
    "crc-catalog-2.5.0-MIT.txt": "5ef8fcfb6cccec8fcae043c834099a60c8b7406408db576e026d2b7e67dc5cf5",
    "iced-x86-1.21.0-LICENSE.txt": "93a47598376fd3f276b631e75149340087153c6ff1635a53c5790249e9124e2d",
    "lazy_static-1.5.1-LICENSE-APACHE": "a60eea817514531668d7e00765731449fe14d059d3249e0bc93b36de45f759f2",
    "lazy_static-1.5.1-LICENSE-MIT": "23f18e03dc49df91622fe2a76176497404e46ced8a715d9d2b67a7446571cca3",
    "lzma-rs-0.3.0-LICENSE": "ad9f07faa5f6f671df93523293cf8c1ce24f14886fa101013c21536c7890c59b",
    "OpenRage-MIT.txt": "2a4ac8202654f6d9fd506aaca41e719f1c74bf02401c9f62b50e05c325cfc0e9",
    "SAVE-DECODER-NOTICES.md": "04b8ba161528b9af6a24da1f95d0d4e3010210f977a11b2e3577d7ee7b49ba1c",
    "Twiggy4K-gta-vi-save-tools-MIT.txt": "dd92e2eb76bfa03cc20f0f9af13b18e7abaf573880c987b76d10fbe7b036224d",
}
# These crates omit their full license texts in the published tarball.
# Match the pinned source commit before using the exact upstream copy.
DECODER_UPSTREAM = {
    ("iced-x86", "1.21.0"): ("c50f29b7bc305696895c075f3fc7719751426b12", ("iced-x86-1.21.0-LICENSE.txt",)),
    ("crc-catalog", "2.5.0"): ("ed4ad631f22b05055c21a3a4127eb7cf6d75bb62", ("crc-catalog-2.5.0-Apache-2.0.txt", "crc-catalog-2.5.0-MIT.txt")),
}
CRATE_REFS = {
    ("webview2-com", "0.39.1"): "edc2caf886175ccaebe86078c9cfe1ae2a187328",
    ("webview2-com-sys", "0.39.1"): "edc2caf886175ccaebe86078c9cfe1ae2a187328",
    ("webview2-com-macros", "0.8.1"): "dffa41a8a46d3f5565eefbff2de57d38d399f158",
}
NAME = re.compile(r"^(?:licen[cs]e|copying|notice|copyright|third[-_ ]?party)(?:$|[-_. ])", re.I)


def exact(path, digest):
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Pinned license or SDK loader mismatch: {path.name}")
    return data


def graph(meta):
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    packages = {p["id"]: p for p in meta["packages"]}
    seen = set()
    queue = [meta["resolve"]["root"]]
    if queue[0] is None:
        raise ValueError("Expected one root Cargo package.")
    while queue:
        key = queue.pop()
        if key in seen:
            continue
        seen.add(key)
        queue.extend(d["pkg"] for d in nodes[key]["deps"]
                     if any(kind["kind"] != "dev" for kind in d["dep_kinds"]))
    return sorted((packages[key] for key in seen if packages[key]["source"]),
                  key=lambda p: (p["name"], p["version"]))


def collect(metadata, sysroot):
    texts: dict[str, tuple[bytes, list[str]]] = {}
    packages = graph(metadata)
    def add(source, data):
        data.decode("utf-8-sig")  # fail on unknown/binary text
        ident = hashlib.sha256(data).hexdigest()
        if ident not in texts:
            texts[ident] = (data, [])
        texts[ident][1].append(source)

    for name in ("THIRD-PARTY-NOTICES.md", "licenses/LeonidaSaveEditor-MIT.txt", "licenses/NotHGM-gta6-hash-database-MIT.txt"):
        add(name, (ROOT / name).read_bytes())
    for name, digest in PINNED_NOTICES.items():
        add(name, exact(ROOT / "licenses" / name, digest))
    for name, digest in DECODER_NOTICES.items():
        add(name, exact(ROOT / "licenses" / name, digest))
    # Preserve the full official copyright document, in its original HTML text
    # format, including all stdlib component/license notices.
    add(f"Rust {RUST} standard library COPYRIGHT-library.html",
        (sysroot / "share/doc/rust/COPYRIGHT-library.html").read_bytes())
    sdk_found = False
    manifest = []
    for package in packages:
        name, version = package["name"], package["version"]
        directory = Path(package["manifest_path"]).parent
        prefix = f"{name} {version}"
        if not package.get("license") and not package.get("license_file"):
            raise ValueError(f"Undeclared crate license: {prefix}")
        manifests = set()
        for path in directory.rglob("*"):
            if path.is_file() and (NAME.match(path.name) or any(
                    part.casefold() == "licenses" for part in path.relative_to(directory).parts[:-1])):
                manifests.add(path)
        if package.get("license_file"):
            manifests.add(directory / package["license_file"])
        if (name, version) in CRATE_REFS:
            source = json.loads((directory / ".cargo_vcs_info.json").read_text(encoding="utf-8"))
            if source["git"]["sha1"] != CRATE_REFS[(name, version)]:
                raise ValueError(f"Pinned WebView2 binding source mismatch: {prefix}")
            add(f"{prefix}: upstream root MIT license, {source['git']['sha1']}",
                exact(ROOT / "licenses/webview2-rs-MIT.txt", PINNED_NOTICES["webview2-rs-MIT.txt"]))
            if name == "webview2-com-sys":
                exact(directory / "x64/WebView2LoaderStatic.lib", SDK_LOADER_SHA)
                sdk_found = True
        elif (name, version) in DECODER_UPSTREAM:
            commit, license_names = DECODER_UPSTREAM[(name, version)]
            source = json.loads((directory / ".cargo_vcs_info.json").read_text(encoding="utf-8"))
            if source["git"]["sha1"] != commit:
                raise ValueError(f"Pinned decoder dependency source mismatch: {prefix}")
            for license_name in license_names:
                add(f"{prefix}: upstream {license_name}, {commit}",
                    exact(ROOT / "licenses" / license_name, DECODER_NOTICES[license_name]))
        elif not manifests:
            raise ValueError(f"Missing distributed crate license text: {prefix}")
        for path in sorted(manifests):
            if path.is_symlink() or not path.is_file() or path.stat().st_size > 4 * 1024 * 1024:
                raise ValueError(f"Unexpected license file in {prefix}")
            relative = path.resolve().relative_to(directory.resolve()).as_posix()
            add(f"{prefix}: {relative}", path.read_bytes())
        manifest.append(f"{prefix} — {package.get('license') or package['license_file']}")
    if not sdk_found:
        raise ValueError("Pinned Microsoft WebView2 static loader missing.")
    out = [f"Vice City Save Vault — complete build notices\nRust {RUST}; target {TARGET}.\n"
           f"Locked target dependency closure ({len(packages)} crates; includes build deps, excludes dev-only):\n"
           .encode("utf-8"), ("\n".join(manifest) + "\n").encode("utf-8")]
    for digest, (data, names) in sorted(texts.items()):
        title = "\n" + "=" * 70 + "\n" + "\n".join(sorted(names)) + "\nSHA-256 " + digest + "\n" + "=" * 70 + "\n"
        out.extend((title.encode("utf-8"), data, b"\n"))
    return b"".join(out), len(packages), len(texts)


def main():
    ver = subprocess.check_output(["rustc", "--version"], text=True).split()[1]
    if ver != RUST:
        raise ValueError("Build toolchain is not the pinned Rust version.")
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET],
        cwd=ROOT, timeout=300))
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    data, crates, unique = collect(metadata, sysroot)
    target = ROOT / "build-notices.txt"
    target.write_bytes(data)
    print(f"Embedded notices: {crates} locked dependency packages, {unique} distinct license documents, {len(data):,} bytes.")
    print("SHA256", hashlib.sha256(data).hexdigest())


if __name__ == "__main__":
    main()
