#!/usr/bin/env python3
"""Exercise real Wine PnP/XInput with process-local SDL replacement pads.

Requires a Linux x86_64 host, cc, pkg-config, SDL2 >= 2.24 development headers,
llvm-mingw and a Wine WoW64 engine. No game, windows or physical pads are used.
The same fixture fails with stock Wine 11.18/11.23 and passes with the fix.
"""

import argparse
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wine", type=Path, required=True)
    parser.add_argument("--llvm-mingw", type=Path, required=True)
    parser.add_argument("--sdl-library", type=Path, required=True)
    parser.add_argument("--driver", type=Path, help="test this driver in a private engine copy")
    parser.add_argument("--debug", action="store_true", help="include Wine driver initialization traces")
    args = parser.parse_args()
    source = Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory(prefix="bahamut-controller-regression-") as temporary:
        work = Path(temporary)
        wine = args.wine.resolve()
        if args.driver:
            engine = work / "engine"
            def link_or_copy(source, destination):
                try:
                    return os.link(source, destination)
                except OSError:
                    return shutil.copy2(source, destination)

            shutil.copytree(wine.parent.parent, engine, symlinks=True, copy_function=link_or_copy)
            driver = engine / "lib/wine/x86_64-windows/winebus.sys"
            driver.unlink()  # break the hard link before installing the test driver
            shutil.copyfile(args.driver, driver)
            wine = engine / "bin/wine"
        server = wine.parent / "wineserver"
        cflags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "sdl2"], text=True))
        subprocess.run(["cc", "-shared", "-fPIC", *cflags, str(source / "sdl-replacement.c"), "-ldl", "-o", str(work / "libSDL2-2.0.so.0")], check=True)
        subprocess.run([str(args.llvm_mingw.resolve() / "bin/i686-w64-mingw32-clang++"), "-O2", "-static", str(source / "xinput-replacement.cpp"), "-o", str(work / "replacement.exe")], check=True)
        env = os.environ.copy()
        env.update(
            WINEPREFIX=str(work / "prefix"), DISPLAY="", WAYLAND_DISPLAY="",
            WINEDEBUG="-all", WINEDLLOVERRIDES="xinput1_3=b;mscoree,mshtml=;winemenubuilder.exe=d",
            SDL_JOYSTICK_HIDAPI="0",
            SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT="0xbeef/0xb001,0xbeef/0xb002,0xbeef/0xb003",
        )
        # Only this newly created temporary prefix is ever stopped.
        def stop():
            subprocess.run([str(server), "-k"], env=env, check=False, timeout=15)
            subprocess.run([str(server), "-w"], env=env, check=True, timeout=15)

        with (work / "wine.log").open("w+") as log:
            try:
                subprocess.run([str(wine), "wineboot", "-u"], env=env, stdout=log, stderr=log, check=True, timeout=120)
                for name, value in [("Enable SDL", "1"), ("Map Controllers", "1"), ("DisableHidraw", "1")]:
                    subprocess.run([str(wine), "reg", "add", r"HKLM\System\CurrentControlSet\Services\winebus", "/v", name, "/t", "REG_DWORD", "/d", value, "/f"], env=env, stdout=log, stderr=log, check=True, timeout=30)
                stop()
                env.update(LD_LIBRARY_PATH=str(work), BAHAMUT_TEST_SDL_LIBRARY=str(args.sdl_library.resolve()))
                if args.debug:
                    env["WINEDEBUG"] = "-all,err+all,+hid,+loaddll,+ntoskrnl"
                result = subprocess.run([str(wine), str(work / "replacement.exe")], env=env, stdout=log, stderr=log, timeout=60)
                log.seek(0)
                print(log.read())
                if result.returncode:
                    raise SystemExit(result.returncode)
                print("PASS: all three replacement controllers delivered XInput button presses")
            finally:
                stop()


if __name__ == "__main__":
    main()
