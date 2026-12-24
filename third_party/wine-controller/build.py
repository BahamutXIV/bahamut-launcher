#!/usr/bin/env python3
"""Rebuild the Wine 11.18 controller driver with llvm-mingw (no host Wine SDK).

The checked-in source bundle is sufficient to build offline. --upstream-archive
regenerates it from the hash-pinned Wine release, retaining every Wine header
used by the compiler, the modified sources, this recipe and the LGPL license.
"""

import argparse
import hashlib
import io
import os
from pathlib import Path
import shlex
import struct
import subprocess
import tarfile
import tempfile


UPSTREAM_SHA256 = "c6282f6d4daecf11f3ab9f9a2b6c598f67be7e28c363ba2cae8a3c44b611e7a4"
VERSION = "wine-11.18"
SOURCES = ["dlls/winebus.sys/main.c", "libs/winecrt0/unix_lib.c", "libs/winecrt0/debug.c"]
RESOURCES = ["dlls/winebus.sys/winebus.rc", "dlls/winebus.sys/winebus.inf"]
HERE = Path(__file__).resolve().parent


def source_bundle(source, dependencies, destination):
    files = {str(p.relative_to(source)): p.read_bytes() for p in dependencies}
    for name in ["build.py", "README.md", "fix.diff"]:
        files[name] = (HERE / name).read_bytes()
    files[f"{VERSION}/COPYING.LIB"] = (source / VERSION / "COPYING.LIB").read_bytes()
    with tarfile.open(destination, "w:xz", preset=9) as archive:
        for name, content in sorted(files.items()):
            entry = tarfile.TarInfo(name)
            entry.size = len(content)
            entry.mode = 0o644
            archive.addfile(entry, io.BytesIO(content))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--llvm-mingw", default=os.environ.get("LLVM_MINGW_ROOT"), required=not os.environ.get("LLVM_MINGW_ROOT"))
    parser.add_argument("--upstream-archive", type=Path)
    parser.add_argument("--output", type=Path, default=HERE / "winebus.sys")
    parser.add_argument("--check", action="store_true", help="compare against output without replacing it")
    args = parser.parse_args()
    compiler = Path(args.llvm_mingw).resolve() / "bin/x86_64-w64-mingw32-clang"
    with tempfile.TemporaryDirectory(prefix="bahamut-winebus-build-") as temporary:
        work = Path(temporary)
        if args.upstream_archive:
            if hashlib.sha256(args.upstream_archive.read_bytes()).hexdigest() != UPSTREAM_SHA256:
                raise SystemExit("Wine source archive SHA-256 mismatch")
            with tarfile.open(args.upstream_archive) as archive:
                members = [m for m in archive.getmembers() if m.isfile() and (
                    m.name.startswith(f"{VERSION}/include/") or m.name in
                    [f"{VERSION}/{name}" for name in SOURCES + RESOURCES + ["dlls/winebus.sys/unixlib.h", "COPYING.LIB"]]
                )]
                archive.extractall(work, members=members, filter="data")
            main_source = work / VERSION / SOURCES[0]
            text = main_source.read_text()
            old = "    list_remove(&ext->entry);\n"
            if text.count(old) != 1:
                raise SystemExit("unexpected Wine bus unlink implementation")
            main_source.write_text(text.replace(old, old + "    list_init(&ext->entry);\n"))
        elif (HERE / VERSION).is_dir():
            # Running from the distributed corresponding-source archive.
            import shutil
            shutil.copytree(HERE / VERSION, work / VERSION)
        else:
            with tarfile.open(HERE / "source.tar.xz") as archive:
                archive.extractall(work, filter="data")

        dependencies = {work / VERSION / name for name in RESOURCES}
        objects = []
        for index, name in enumerate(SOURCES):
            output = work / f"source-{index}.o"
            depfile = work / f"source-{index}.d"
            subprocess.run([
                str(compiler), "-c", "-O2", "-D__WINESRC__", "-D__WINE_PE_BUILD",
                "-Iinclude", "-isystem", "include/msvcrt", "-MD", "-MF", str(depfile),
                name, "-o", str(output),
            ], cwd=work / VERSION, check=True)
            words = shlex.split(depfile.read_text().replace("\\\n", " "))[1:]
            for word in words:
                path = ((work / VERSION) / word).resolve()
                if path.is_relative_to(work):
                    dependencies.add(path)
            objects.append(str(output))

        # Wineboot installs the driver service from this embedded INF. Omitting
        # it can appear to work in an existing prefix while failing in a new one.
        resource = work / "resource.o"
        subprocess.run([
            str(compiler.with_name("x86_64-w64-mingw32-windres")),
            "-i", "winebus.rc", "-o", str(resource),
        ], cwd=work / VERSION / "dlls/winebus.sys", check=True)
        objects.append(str(resource))
        output = work / "winebus.sys"
        subprocess.run([
            str(compiler), "-shared", "-nostdlib",
            "-Wl,--subsystem,native,--entry,DriverEntry,--no-insert-timestamp,--exclude-all-symbols",
            "-o", str(output), *objects, "-lntdll", "-lkernel32", "-lucrtbase", "-lntoskrnl", "-lhidparse",
        ], check=True)
        image = bytearray(output.read_bytes())
        # Equivalent to Wine's tools/winebuild/spec32.c make_builtin_files:
        # identify the PE as a Wine builtin so its matching Unix library loads.
        signature = b"Wine builtin DLL".ljust(32, b"\0")
        if image[:2] != b"MZ" or struct.unpack_from("<I", image, 0x3c)[0] < 64 + len(signature):
            raise SystemExit("unexpected PE header")
        image[64:64 + len(signature)] = signature
        if args.check:
            if args.output.read_bytes() != image:
                raise SystemExit("Wine controller driver differs; rebuild with the pinned llvm-mingw")
        else:
            args.output.write_bytes(image)
        if args.upstream_archive:
            source_bundle(work, dependencies, HERE / "source.tar.xz")
        print(f"{hashlib.sha256(image).hexdigest()}  {args.output}")


if __name__ == "__main__":
    main()
