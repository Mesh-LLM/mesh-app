#!/usr/bin/env python3
"""Package Mesh for Windows. Never launches, signs or touches a profile.

The engine files for the PC's graphics card are not in the package: the app
gets the right ones the first time it shares."""
import argparse
import hashlib
import json
import mmap
import pathlib
import re
import shutil
import struct
import zipfile

PROGRAMS = ("mesh-tray.exe", "mesh-panel.exe")
X64 = 0x8664
# Named by the console's index.html, which is embedded as is.
CONSOLE_SCRIPT = re.compile(rb"assets/index-[A-Za-z0-9_-]+\.js")


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def machine(path):
    """The processor a Windows program is built for, None if it isn't one."""
    with path.open("rb") as stream:
        header = stream.read(64)
        if len(header) < 64 or header[:2] != b"MZ":
            return None
        stream.seek(struct.unpack_from("<I", header, 60)[0])
        signature = stream.read(6)
    if len(signature) < 6 or signature[:4] != b"PE\0\0":
        return None
    return struct.unpack_from("<H", signature, 4)[0]


def has_console(path):
    """Whether the console page is inside. A build made before the page exists
    succeeds with an empty one, and Chat then opens on nothing."""
    with path.open("rb") as stream, \
            mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as content:
        return CONSOLE_SCRIPT.search(content) is not None


def visual_cpp(folder):
    """The Visual C++ files both programs and the engine's DLLs import. Windows
    only has them once some program installed them, and their setup asks for an
    administrator. The app tells its engine to look for them beside it."""
    files = sorted(file for kind in ("CRT", "OpenMP")
                   for file in folder.glob(f"Microsoft.VC*.{kind}/*.dll"))
    names = {file.name.lower() for file in files}
    for name in ("vcruntime140.dll", "msvcp140.dll", "vcomp140.dll"):
        if name not in names:
            raise ValueError(f"No {name} in {folder}")
    if any(machine(file) != X64 for file in files):
        raise ValueError(f"{folder} is not for 64-bit programs")
    return files


def package(release, destination, *, version, engine_commit, redist):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?", version):
        raise ValueError("Version must look like 1.2.3 or 1.2.3-dev.abc")
    if not re.fullmatch(r"[0-9a-f]{40}", engine_commit):
        raise ValueError("Engine commit must be a full lowercase Git SHA")
    if destination.exists():
        raise ValueError("Destination already exists; refusing replacement")
    for name in PROGRAMS:
        if not (release / name).is_file():
            raise ValueError(f"Build {name} first")
        if machine(release / name) != X64:
            raise ValueError(f"{name} is not a 64-bit Windows program")
    if not has_console(release / "mesh-tray.exe"):
        raise ValueError("mesh-tray.exe has no console page: build the page, then "
                         "cargo clean --release -p mesh-llm-ui, then build again")
    files = [release / name for name in PROGRAMS] + visual_cpp(redist)
    app = destination / "Mesh"
    app.mkdir(parents=True)
    for file in files:
        shutil.copy2(file, app / file.name)
    manifest = {
        "app_version": version,
        "engine_commit": engine_commit,
        "files": {file.name: sha(app / file.name) for file in files},
    }
    text = json.dumps(manifest, indent=2) + "\n"
    (destination / "SHA256.json").write_text(text, encoding="utf-8", newline="\n")
    archive = destination / f"Mesh-{version}-windows-x64-UNSIGNED.zip"
    with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED) as bundle:
        for file in files:
            bundle.write(app / file.name, f"Mesh/{file.name}")
    line = f"{sha(archive)}  {archive.name}\n"
    archive.with_name(archive.name + ".sha256").write_text(line, encoding="utf-8", newline="\n")
    return archive


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=pathlib.Path, help="folder with both programs")
    parser.add_argument("destination", type=pathlib.Path)
    parser.add_argument("--version", required=True)
    parser.add_argument("--engine-commit", required=True)
    parser.add_argument("--redist", type=pathlib.Path, required=True,
                        help=r"VC\Redist\MSVC\<version>\x64 of Visual Studio")
    args = parser.parse_args()
    print(package(args.release.resolve(), args.destination.resolve(),
                  version=args.version, engine_commit=args.engine_commit,
                  redist=args.redist.resolve()))
