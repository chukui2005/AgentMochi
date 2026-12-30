"""Synthetic PE fixtures for the offline release preflight. No native execution."""
from pathlib import Path
import struct
import tempfile
import unittest

if __package__:
    from .check_windows_compat import check_binary
else:
    from check_windows_compat import check_binary


MANIFEST = b"""<assembly xmlns="urn:schemas-microsoft-com:asm.v1">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
<requestedExecutionLevel level="asInvoker" uiAccess="false"/>
</requestedPrivileges></security></trustInfo>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
<supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
</application></compatibility>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
<dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2,PerMonitor</dpiAwareness>
<consoleAllocationPolicy xmlns="http://schemas.microsoft.com/SMI/2024/WindowsSettings">detached</consoleAllocationPolicy>
</windowsSettings></application></assembly>"""

PE = 0x80
OPTIONAL = PE + 24
DIRECTORIES = OPTIONAL + 112
RAW = 0x200
RVA = 0x1000


def fixture(normal=b"KERNEL32.DLL", delay=None, manifest=MANIFEST):
    data = bytearray(0xA00)

    def pack(offset, fmt, *values):
        struct.pack_into("<" + fmt, data, offset, *values)

    pack(0, "2s", b"MZ")
    pack(0x3C, "I", PE)
    pack(PE, "4sHH12xHH", b"PE\0\0", 0x8664, 1, 240, 2)
    pack(OPTIONAL, "H", 0x20B)
    pack(OPTIONAL + 68, "H", 3)
    pack(OPTIONAL + 108, "I", 16)
    pack(OPTIONAL + 240, "8sIIII", b".rdata", 0x800, RVA, 0x800, RAW)
    pack(DIRECTORIES + 8, "II", RVA, 40)
    pack(RAW + 12, "I", RVA + 0x80)
    pack(RAW + 0x80, "64s", normal)
    if delay:
        pack(DIRECTORIES + 13 * 8, "II", RVA + 0x40, 64)
        pack(RAW + 0x40, "II", 1, RVA + 0xC0)
        pack(RAW + 0xC0, "64s", delay)
    pack(DIRECTORIES + 16, "II", RVA + 0x100, 0x700)
    resource = RAW + 0x100
    for offset, key, child in [(0, 24, 0x80000020), (0x20, 1, 0x80000040), (0x40, 1033, 0x60)]:
        pack(resource + offset + 14, "HII", 1, key, child)
    pack(resource + 0x60, "II", RVA + 0x200, len(manifest))
    pack(RAW + 0x200, f"{len(manifest)}s", manifest)
    return data


class WindowsCompatTests(unittest.TestCase):
    def check(self, data):
        with tempfile.TemporaryDirectory() as folder:
            exe = Path(folder) / "app.exe"
            exe.write_bytes(data)
            return check_binary(exe)

    def test_valid_manifest_and_inbox_imports(self):
        report = self.check(fixture(delay=b"api-ms-win-core-synch-l1-2-0.dll"))
        self.assertEqual(report["architecture"], "x64")
        self.assertEqual(report["execution_level"], "asInvoker")
        self.assertIn("kernel32.dll", report["imports"])
        self.assertEqual(report["delay_imports"], ["api-ms-win-core-synch-l1-2-0.dll"])

    def test_direct_and_delayed_runtimes_block_package(self):
        for dll in [b"VCRUNTIME140.dll", b"MSVCP140_1.DLL", b"ucrtbased.dll"]:
            for image in [fixture(dll), fixture(delay=dll)]:
                with self.subTest(dll=dll), self.assertRaisesRegex(ValueError, dll.decode().lower()):
                    self.check(image)

    def test_unreviewed_native_dependency(self):
        with self.assertRaisesRegex(ValueError, "unlisted.dll"):
            self.check(fixture(b"Unlisted.dll"))

    def test_windows_package_manager_uses_inbox_com(self):
        self.assertEqual(self.check(fixture(b"COMBASE.dll"))["imports"], ["combase.dll"])
        with self.assertRaisesRegex(ValueError, "combase-extra.dll"):
            self.check(fixture(delay=b"combase-extra.dll"))

    def test_machine_format_and_subsystem(self):
        for position, value in [(PE + 4, 0x14C), (PE + 22, 0x2002), (OPTIONAL, 0x10B),
                                (OPTIONAL + 68, 2)]:
            image = fixture()
            struct.pack_into("<H", image, position, value)
            with self.subTest(position=position), self.assertRaises(ValueError):
                self.check(image)

    def test_manifest_must_be_the_application_resource(self):
        image = fixture()
        struct.pack_into("<I", image, RAW + 0x100 + 0x20 + 16, 2)
        with self.assertRaisesRegex(ValueError, "application manifest"):
            self.check(image)

    def test_manifest_contract(self):
        for token in (b"asInvoker", b"false", b"PerMonitorV2", b"detached", b"8e0f7a12",
                      b"compatibility.v1", b"</assembly>"):
            with self.subTest(token=token), self.assertRaises(ValueError):
                self.check(fixture(manifest=MANIFEST.replace(token, b"missing")))

    def test_truncated_images_and_out_of_section_offsets(self):
        for cut in [0, 60, 0x90, RAW, 0x900]:
            with self.subTest(cut=cut), self.assertRaises(ValueError):
                self.check(fixture()[:cut])
        for position in [DIRECTORIES + 8, DIRECTORIES + 16, RAW + 12, RAW + 0x160]:
            image = fixture()
            struct.pack_into("<I", image, position, 0xFFFFFFFF)
            with self.subTest(position=position), self.assertRaises(ValueError):
                self.check(image)


if __name__ == "__main__":
    unittest.main()
