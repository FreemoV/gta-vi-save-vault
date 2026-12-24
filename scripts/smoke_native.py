"""Run exact executable's disposable native WebView2 smoke, with no live saves."""
import json
from pathlib import Path
import subprocess
import struct
import sys

def verify_icon(entry: Path) -> list[int]:
    """Verify the actual PE resource and the Explorer large/small icon path."""
    import ctypes as c
    from ctypes import wintypes as w

    k = c.WinDLL("kernel32", use_last_error=True)
    shell = c.WinDLL("shell32", use_last_error=True)
    user = c.WinDLL("user32", use_last_error=True)
    k.LoadLibraryExW.argtypes = [w.LPCWSTR, w.HANDLE, w.DWORD]
    k.LoadLibraryExW.restype = w.HMODULE
    k.FindResourceW.argtypes = [w.HMODULE, c.c_void_p, c.c_void_p]
    k.FindResourceW.restype = w.HANDLE
    k.SizeofResource.argtypes = [w.HMODULE, w.HANDLE]
    k.SizeofResource.restype = w.DWORD
    k.LoadResource.argtypes = [w.HMODULE, w.HANDLE]
    k.LoadResource.restype = w.HANDLE
    k.LockResource.argtypes = [w.HANDLE]
    k.LockResource.restype = c.c_void_p
    k.FreeLibrary.argtypes = [w.HMODULE]
    k.FreeLibrary.restype = w.BOOL
    # Resource-only mapping: doesn't run any code in the inspected executable.
    # LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE | LOAD_LIBRARY_AS_IMAGE_RESOURCE.
    module = k.LoadLibraryExW(str(entry), None, 0x40 | 0x20)
    if not module:
        raise c.WinError(c.get_last_error())

    def resource(kind: int, name: int, limit: int) -> bytes:
        found = k.FindResourceW(module, name, kind)
        if not found:
            raise ValueError(f"Missing PE resource type {kind}, id {name}.")
        size = k.SizeofResource(module, found)
        if not 0 < size <= limit:
            raise ValueError("Invalid PE resource size.")
        loaded = k.LoadResource(module, found)
        pointer = k.LockResource(loaded) if loaded else None
        if not pointer:
            raise ValueError("Could not read PE resource.")
        return c.string_at(pointer, size)

    sizes = [16, 24, 32, 48, 64, 128, 256]
    try:
        # RT_GROUP_ICON, ID 101. Seven multi-resolution RT_ICON images.
        group = resource(14, 101, 4096)
        if len(group) != 6 + 14 * len(sizes) or struct.unpack_from("<HHH", group) != (0, 1, len(sizes)):
            raise ValueError("Invalid Vault icon group header.")
        names = set()
        for i, size in enumerate(sizes):
            width, height, palette, reserved, planes, depth, length, name = struct.unpack_from("<BBBBHHIH", group, 6 + 14 * i)
            if (width, height, palette, reserved, planes, depth) != (size % 256, size % 256, 0, 0, 1, 32) or not name or name in names:
                raise ValueError(f"Invalid Vault icon entry for {size}.")
            names.add(name)
            image = resource(3, name, 400000)
            expected = 40 + size * size * 4 + ((size + 31) // 32) * 4 * size
            if len(image) != length or length != expected or struct.unpack_from("<IIIHHI", image) != (40, size, size * 2, 1, 32, 0):
                raise ValueError(f"Invalid Vault icon bitmap at {size}.")
            # Verify actual peach + mint glyph pixels, not a generic placeholder.
            if b"\x90\xb1\xff\xff" not in image or b"\xc7\xce\x7a\xff" not in image:
                raise ValueError(f"Original Vault V colours absent at {size}.")
    finally:
        if not k.FreeLibrary(module):
            raise c.WinError(c.get_last_error())

    shell.ExtractIconExW.argtypes = [w.LPCWSTR, c.c_int, c.POINTER(w.HICON), c.POINTER(w.HICON), w.UINT]
    shell.ExtractIconExW.restype = w.UINT
    user.DestroyIcon.argtypes = [w.HICON]
    user.DestroyIcon.restype = w.BOOL
    large, small = w.HICON(), w.HICON()
    try:
        count = shell.ExtractIconExW(str(entry), 0, c.byref(large), c.byref(small), 1)
        if count not in (1, 2) or not large or not small or large.value == small.value:
            raise ValueError("Explorer could not extract both Vault application icon sizes.")
    finally:
        for icon in (large, small):
            if icon:
                user.DestroyIcon(icon)
    return sizes



entry = Path(sys.argv[1]).resolve()
if not entry.is_file() or entry.suffix.lower() != ".exe":
    raise ValueError("Provide the verified Windows executable.")
binary = entry.read_bytes()
if len(binary) < 64 or binary[:2] != b"MZ":
    raise ValueError("Not a Windows executable.")
pe = struct.unpack_from("<I", binary, 0x3c)[0]
if pe + 94 > len(binary) or binary[pe:pe+4] != b"PE\0\0" or struct.unpack_from("<H", binary, pe+24+68)[0] != 2:
    raise ValueError("Expected the GUI subsystem (no console window); CLI redirects are tested separately.")
icon_sizes = verify_icon(entry)
proc = subprocess.run([str(entry), "--native-smoke"], capture_output=True,
                      timeout=90, check=True, text=True, encoding="utf-8")
report = json.loads(proc.stdout)
if (report.get("renderer") != "Microsoft WebView2" or not report.get("runtime")
        or report.get("statsRequests") != 1
        or report.get("externalNavigationBlocked") is not True
        or report.get("bridgeDisabled") is not True):
    raise ValueError("Native shell verification did not pass.")
viewport = report.get("viewport", {})
if not isinstance(viewport.get("width"), int) or not isinstance(viewport.get("scrollWidth"), int):
    raise ValueError("Expected measurable native viewport.")
if viewport["width"] < 300 or viewport["scrollWidth"] > viewport["width"] + 2:
    raise ValueError("Native viewport has unexpected horizontal overflow.")
report["iconResourceSizes"] = icon_sizes
print(json.dumps(report, ensure_ascii=False))
