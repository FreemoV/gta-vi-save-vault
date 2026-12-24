"""Verify one ordinary x64 MSVC PE and its declared imported DLL names."""
from __future__ import annotations
import hashlib
from pathlib import Path
import re
import struct
import sys

# Windows system DLLs. Fail closed on a sidecar, external runtime, or a new
# dependency until it is examined. The static WebView2 SDK loader discovers the
# already-installed Evergreen renderer at runtime rather than importing a DLL
# adjacent to this executable.
# ComBase.dll is a standard system COM DLL: https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-cofreeunusedlibrariesex
SYSTEM = set("""advapi32 bcrypt bcryptprimitives cabinet cfgmgr32 clbcatq comctl32
combase comdlg32 crypt32 cryptbase cryptnet cryptsp dataexchange dbghelp dcomp ddraw
dinput8 dnsapi dwmapi dwrite dxgi d3d11 gdi32 gdi32full hid imm32 iphlpapi kernel32
kernelbase ktmw32 mpr msacm32 msctf msvcrt mswsock ncrypt netapi32 ntdll normaliz
ole32 oleacc oleaut32 powrprof propsys psapi rpcrt4 sechost secur32 setupapi
shcore shell32 shlwapi sspicli textinputframework ucrtbase user32 userenv uxtheme
version webio wevtapi winhttp wininet winmm winspool wintrust wldap32 ws2_32
wtsapi32 wow64 avrt dbgcore windows.storage windowscodecs""".split())


def inspect(data):
    def u16(o):return struct.unpack_from("<H", data, o)[0]
    def u32(o):return struct.unpack_from("<I", data, o)[0]
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError("Not a PE executable.")
    pe = u32(0x3c)
    if pe + 24 > len(data) or data[pe:pe+4] != b"PE\0\0" or u16(pe+4) != 0x8664:
        raise ValueError("Expected Windows x86-64 PE.")
    optional = pe + 24
    optional_size = u16(pe + 20)
    if optional_size < 112 or optional + optional_size > len(data) or u16(optional) != 0x20b:
        raise ValueError("Expected PE32+ optional header.")
    nsections = u16(pe+6)
    if nsections < 1 or nsections > 96 or optional + optional_size + nsections*40 > len(data):
        raise ValueError("Invalid PE sections.")
    sections = []
    for i in range(nsections):
        off = optional + optional_size + 40*i
        virtual_size, virtual_address, raw_size, raw_at = struct.unpack_from("<IIII", data, off + 8)
        if raw_at + raw_size > len(data):
            raise ValueError("Section exceeds executable.")
        sections.append((virtual_address, max(virtual_size, raw_size), raw_at, raw_size))
    def rva_to_offset(rva, size=1):
        for addr, extent, pos, avail in sections:
            if addr <= rva < addr + extent and rva - addr + size <= avail:
                return pos + (rva - addr)
        raise ValueError("Import RVA outside file-backed section.")
    result = set()
    count = min(u32(optional+108), (optional_size-112)//8)
    for index, length, name_field in ((1,20,12),(13,32,4)):
        if index >= count:
            continue
        rva, size = struct.unpack_from("<II", data, optional + 112 + index*8)
        if rva == size == 0:
            continue
        if not rva or size < length or size > 1<<20:
            raise ValueError("Invalid import directory.")
        found_end = False
        for offset in range(0, size-length+1, length):
            at = rva_to_offset(rva+offset, length)
            entry = data[at:at+length]
            if not any(entry):
                found_end = True
                break
            name_rva=struct.unpack_from("<I",entry,name_field)[0]
            if index==13 and not (struct.unpack_from("<I",entry)[0]&1):
                raise ValueError("Unsupported VA-based delay import.")
            pos=rva_to_offset(name_rva)
            end=data.find(b"\x00",pos,pos+256)
            if end < 0:
                raise ValueError("Invalid import name.")
            name=data[pos:end].decode("ascii").lower()
            if not re.fullmatch(r"[a-z0-9_.-]+\.dll",name):
                raise ValueError("Nonstandard import name.")
            result.add(name)
        if not found_end:
            raise ValueError("Unterminated PE import directory.")
    return result


def main():
    path=Path(sys.argv[1])
    if not path.is_file() or path.is_symlink() or path.suffix.lower()!=".exe" or path.stat().st_size>64<<20:
        raise ValueError("Expected a single ordinary EXE below 64 MiB.")
    if list(path.parent.iterdir()) != [path] and {p.name for p in path.parent.iterdir()} != {path.name}:
        raise ValueError("Release directory must contain only the executable.")
    data=path.read_bytes()
    imports=inspect(data)
    if not imports:
        raise ValueError("Cannot verify empty DLL import table.")
    unexpected=sorted(d for d in imports if d[:-4] not in SYSTEM and not d.startswith(("api-ms-win-", "ext-ms-win-")))
    print("Imported DLLs:", ", ".join(sorted(imports)))
    if unexpected:
        raise ValueError("Review possible non-system dependency: "+", ".join(unexpected))
    print(f"Verified Windows x64 PE, {len(data):,} bytes; SHA256 {hashlib.sha256(data).hexdigest()}")


if __name__=="__main__":
    main()
