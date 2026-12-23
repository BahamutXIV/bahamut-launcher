# Wine controller hot-plug fix

`winebus.sys` is an x86_64 Wine 11.18 builtin driver, distributed under LGPL
2.1 or later. The source archive includes `COPYING.LIB`, all corresponding
Wine source and headers used to build it, the change and this build recipe.
The launcher embeds the driver and installs it only into its own copy of the
matching managed Wine 11.18 engine. Other Wine versions and user overrides
are not modified.

Wine removes a HID device from its list on both the Unix removal event and
Windows `IRP_MN_REMOVE_DEVICE`. Initializing the removed list entry makes the
second removal harmless. Without it, a replacement arriving between these
events can disappear from the device list and never start reporting input.

Upstream: <https://dl.winehq.org/wine/source/11.x/wine-11.18.tar.xz>

SHA-256: `c6282f6d4daecf11f3ab9f9a2b6c598f67be7e28c363ba2cae8a3c44b611e7a4`

Build with Python 3.12 or newer and llvm-mingw **20260922 UCRT**:

```sh
python3 third_party/wine-controller/build.py --llvm-mingw /path/to/llvm-mingw --check
```

Remove `--check` to replace the embedded driver. From the distributed source
archive, run its `build.py` with `--output /path/to/winebus.sys`. No host Wine
SDK or network access is needed. To regenerate the source archive from the
upstream release, pass `--upstream-archive /path/to/wine-11.18.tar.xz`.

The native driver ABI and Unix library must match: this artifact is restricted
to the pinned x86_64 Wine 11.18 WoW64 engine. It is not a Windows driver install
or a replacement for arbitrary system Wine drivers.
