"""Check a trusted AgentMochi client for packaging, without loading or running it.

This checks PE metadata, not OS compatibility, dynamic loads, or every API's
availability. See https://learn.microsoft.com/windows/win32/debug/pe-format .
"""
import argparse
import json
from pathlib import Path
import re
import struct
import xml.etree.ElementTree as ET


# Reviewed Windows components. New dependencies require a packaging decision,
# even when a developer's workstation happens to have the DLL installed.
WINDOWS_DLLS = frozenset(name + ".dll" for name in """
    advapi32 bcrypt bcryptprimitives combase comdlg32 crypt32 d2d1 d3d11 dcomp dwmapi
    dwrite dxgi gdi32 imm32 kernel32 kernelbase ntdll ole32 oleaut32 rpcrt4
    secur32 shell32 shlwapi ucrtbase user32 userenv version winhttp ws2_32
""".split())
API_SET = re.compile(r"api-ms-win-(?:core|crt)-[a-z0-9-]+-l\d+-\d+-\d+\.dll")
OS_ID = "{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"
NS = {
    "asm": "urn:schemas-microsoft-com:asm.v3",
    "compat": "urn:schemas-microsoft-com:compatibility.v1",
    "dpi": "http://schemas.microsoft.com/SMI/2016/WindowsSettings",
    "console": "http://schemas.microsoft.com/SMI/2024/WindowsSettings",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


class ClientImage:
    """Read the PE32+ data directories via section-relative file offsets."""

    def __init__(self, data):
        self.data = data
        require(data.startswith(b"MZ"), "Missing DOS header")
        pe, = self.unpack("<I", 0x3C)
        require(data[pe:pe + 4] == b"PE\0\0", "Missing PE signature")
        machine, count, size, flags = self.unpack("<HH12xHH", pe + 4)
        require(machine == 0x8664, f"Expected x64 client, machine 0x{machine:04x}")
        require(flags & 2 and not flags & 0x2000, "Expected an executable, not a DLL")
        optional = pe + 24
        require(size >= 112 and self.unpack("<H", optional)[0] == 0x20B, "Expected PE32+")
        require(self.unpack("<H", optional + 68)[0] == 3, "Expected Windows console subsystem")
        self.directory = optional + 112
        self.count, = self.unpack("<I", optional + 108)
        require(3 <= self.count <= (size - 112) // 8, "Invalid PE directory count")
        require(0 < count <= 96, "Invalid PE section count")
        self.sections = []
        for index in range(count):
            rva, length, address = self.unpack("<III", optional + size + 40 * index + 12)
            require(address + length <= len(data), "Section exceeds file")
            self.sections.append((rva, length, address))

    def unpack(self, fmt, offset):
        require(0 <= offset <= len(self.data) - struct.calcsize(fmt), "Truncated PE structure")
        return struct.unpack_from(fmt, self.data, offset)

    def locate(self, rva, size):
        for start, length, address in self.sections:
            if start <= rva and rva - start + size <= length:
                return address + rva - start, address + length
        raise ValueError(f"Unmapped PE address 0x{rva:x}")

    def directory_range(self, index):
        if index >= self.count:
            return 0, 0
        rva, size = self.unpack("<II", self.directory + 8 * index)
        if rva == size == 0:
            return 0, 0
        require(rva and size, f"Incomplete PE directory {index}")
        return self.locate(rva, size)[0], size

    def imports(self, delay=False):
        base, size = self.directory_range(13 if delay else 1)
        if delay and not size:
            return []
        width = 32 if delay else 20
        names = set()
        for pos in range(base, base + size - width + 1, width):
            if not any(self.data[pos:pos + width]):
                require(names, "Empty import table")
                return sorted(names)
            if delay:
                flags, name_rva = self.unpack("<II", pos)
                require(flags == 1, "Unsupported delay import descriptor")
            else:
                name_rva, = self.unpack("<I", pos + 12)
            name, end = self.locate(name_rva, 1)
            zero = self.data.find(b"\0", name, min(name + 256, end))
            require(zero > name, "Invalid imported DLL name")
            names.add(self.data[name:zero].decode("ascii").lower())
        raise ValueError("Missing or unterminated import table")

    def manifests(self):
        # Resolve RT_MANIFEST / CREATEPROCESS_MANIFEST_RESOURCE_ID / language.
        base, size = self.directory_range(2)

        def entries(offset, wanted=None):
            require(offset + 16 <= size, "Missing manifest resource directory")
            named, numeric = self.unpack("<HH", base + offset + 12)
            table = offset + 16
            require(table + 8 * (named + numeric) <= size, "Truncated resource directory")
            matches = []
            for i in range(named, named + numeric):
                key, value = self.unpack("<II", base + table + 8 * i)
                if wanted is None or key == wanted:
                    matches.append(value)
            return matches

        offset = 0
        for key in (24, 1):
            found = entries(offset, key)
            require(len(found) == 1 and found[0] & 0x80000000, "Missing application manifest")
            offset = found[0] & 0x7fffffff
        languages = entries(offset)
        require(languages, "Missing application manifest language")
        for leaf in languages:
            require(leaf + 16 <= size, "Invalid manifest entry")
            rva, length = self.unpack("<II", base + leaf)
            require(0 < length <= 1024 * 1024, "Invalid manifest size")
            start, _ = self.locate(rva, length)
            yield self.data[start:start + length]


def verify_manifest(data):
    try:
        root = ET.fromstring(data)
    except (ET.ParseError, LookupError) as exc:
        raise ValueError("Invalid manifest XML") from exc
    require(root.tag == "{urn:schemas-microsoft-com:asm.v1}assembly", "Invalid manifest root")
    privilege = root.find(
        "asm:trustInfo/asm:security/asm:requestedPrivileges/asm:requestedExecutionLevel", NS)
    require(privilege is not None and privilege.get("level") == "asInvoker"
            and privilege.get("uiAccess", "false") == "false", "Expected asInvoker without UIAccess")
    oses = root.findall("compat:compatibility/compat:application/compat:supportedOS", NS)
    require(any(os.get("Id", "").lower() == OS_ID for os in oses),
            "Missing Windows 11 compatibility declaration")
    settings = "asm:application/asm:windowsSettings/"
    dpi = root.findtext(settings + "dpi:dpiAwareness", "", NS)
    require([part.strip() for part in dpi.split(",")] == ["PerMonitorV2", "PerMonitor"],
            "Expected PerMonitorV2 and PerMonitor fallback")
    policy = root.findtext(settings + "console:consoleAllocationPolicy", "", NS)
    require(policy.strip() == "detached", "Missing detached console policy")


def check_binary(binary):
    image = ClientImage(Path(binary).read_bytes())
    regular, delayed = image.imports(), image.imports(delay=True)
    names = sorted(set(regular + delayed))
    unsupported = [name for name in names if name not in WINDOWS_DLLS and not API_SET.fullmatch(name)]
    runtime = [name for name in unsupported if name.startswith(
        ("vcruntime", "msvcp", "msvcr", "concrt", "vcomp", "mfc", "ucrtbased"))]
    require(not runtime, f"External Microsoft C/C++ runtime required: {', '.join(runtime)}. "
                         "Build the x64 MSVC client with -C target-feature=+crt-static.")
    require(not unsupported, f"Unreviewed DLL dependencies: {', '.join(unsupported)}")
    for manifest in image.manifests():
        verify_manifest(manifest)
    return dict(architecture="x64", subsystem="console", imports=names, delay_imports=delayed,
                execution_level="asInvoker", dpi="PerMonitorV2, PerMonitor", console_policy="detached")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(check_binary(args.binary), indent=2))
    except (OSError, ValueError) as error:
        parser.exit(1, f"Windows client preflight failed: {error}\n")
