import hashlib
import importlib.util
import json
import pathlib
import struct
import tempfile
import unittest
import zipfile

SPEC = importlib.util.spec_from_file_location(
    "package_windows", pathlib.Path(__file__).with_name("package-windows.py"))
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
COMMIT = "a" * 40
CONSOLE = b'<script type="module" src="/assets/index-Ab3_x-9.js"></script>'


def program(machine=0x8664, body=b""):
    header = bytearray(64)
    header[:2] = b"MZ"
    struct.pack_into("<I", header, 60, 64)
    return bytes(header) + b"PE\0\0" + struct.pack("<H", machine) + body


class PackageWindows(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        self.release = self.root / "release"
        self.release.mkdir()
        (self.release / "mesh-tray.exe").write_bytes(program(body=CONSOLE))
        (self.release / "mesh-panel.exe").write_bytes(program(body=b"panel"))
        self.redist = self.root / "redist"
        for name in ("CRT/vcruntime140.dll", "CRT/msvcp140.dll", "OpenMP/vcomp140.dll"):
            file = self.redist / f"Microsoft.VC143.{name}"
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(program(body=name.encode()))

    def package(self, version="0.1.0-dev.abc", commit=COMMIT):
        return MODULE.package(self.release, self.root / "out", version=version,
                              engine_commit=commit, redist=self.redist)

    def test_archive_holds_the_programs_and_visual_cpp_and_matches_its_checksums(self):
        archive = self.package()
        self.assertEqual(archive.name, "Mesh-0.1.0-dev.abc-windows-x64-UNSIGNED.zip")
        with zipfile.ZipFile(archive) as bundle:
            self.assertEqual(bundle.namelist(), [f"Mesh/{name}" for name in (
                "mesh-tray.exe", "mesh-panel.exe", "msvcp140.dll", "vcruntime140.dll", "vcomp140.dll")])
            manifest = json.loads((self.root / "out/SHA256.json").read_text(encoding="utf-8"))
            self.assertEqual(len(manifest["files"]), 5)
            for name, digest in manifest["files"].items():
                content = bundle.read(f"Mesh/{name}")
                self.assertEqual(hashlib.sha256(content).hexdigest(), digest)
        self.assertEqual(manifest["engine_commit"], COMMIT)
        digest, name = archive.with_name(archive.name + ".sha256").read_text().split()
        self.assertEqual(digest, hashlib.sha256(archive.read_bytes()).hexdigest())
        self.assertEqual(name, archive.name)

    def test_refuses_a_missing_program(self):
        (self.release / "mesh-panel.exe").unlink()
        with self.assertRaisesRegex(ValueError, "Build mesh-panel.exe first"):
            self.package()
        self.assertFalse((self.root / "out").exists())

    def test_refuses_what_is_not_a_64_bit_windows_program(self):
        for content in (b"", b"#!/bin/sh\n" * 20, program(machine=0x14C), program()[:66]):
            (self.release / "mesh-tray.exe").write_bytes(content)
            with self.assertRaisesRegex(ValueError, "not a 64-bit Windows program"):
                self.package()

    def test_refuses_an_engine_built_without_the_console_page(self):
        (self.release / "mesh-tray.exe").write_bytes(program(body=b"index.html"))
        with self.assertRaisesRegex(ValueError, "no console page"):
            self.package()
        self.assertFalse((self.root / "out").exists())

    def test_refuses_visual_cpp_files_that_are_missing_or_for_another_processor(self):
        openmp = self.redist / "Microsoft.VC143.OpenMP/vcomp140.dll"
        openmp.write_bytes(program(machine=0xAA64))
        with self.assertRaisesRegex(ValueError, "not for 64-bit"):
            self.package()
        openmp.unlink()
        with self.assertRaisesRegex(ValueError, "No vcomp140.dll"):
            self.package()
        self.assertFalse((self.root / "out").exists())

    def test_refuses_loose_versions_commits_and_an_existing_destination(self):
        for version in ("", "1.2", "1.2.3/../x", "v1.2.3"):
            with self.assertRaisesRegex(ValueError, "Version"):
                self.package(version=version)
        with self.assertRaisesRegex(ValueError, "Engine commit"):
            self.package(commit="main")
        (self.root / "out").mkdir()
        with self.assertRaisesRegex(ValueError, "already exists"):
            self.package()


if __name__ == "__main__":
    unittest.main()
