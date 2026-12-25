#!/usr/bin/env python3
"""Builds anonymous, reproducible release archives for all platforms on one Linux machine.

usage: scripts/release.py [target...]    (no arguments builds everything)

Requirements, besides the rustup targets in TARGETS:
  - linux, windows: zig and cargo-zigbuild
  - linux: the development files of alsa-lib
  - macos: osxcross, with its target/bin on PATH
  - android: cargo-ndk and the Android NDK (ANDROID_NDK_HOME, or the newest one in ~/Android/ndk)

User names, build paths and timestamps are kept out of the result. The binary is searched for
them afterwards, and the script fails if any are found.
"""

import getpass
import gzip
import io
import os
import pathlib
import re
import shutil
import socket
import struct
import subprocess
import sys
import tarfile

ROOT = pathlib.Path(__file__).resolve().parent.parent

TARGETS = [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-pc-windows-gnu",
    "aarch64-pc-windows-gnullvm",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
    "x86_64-linux-android",
    "aarch64-linux-android",
]

# The oldest glibc on which the Linux binaries can be started.
GLIBC = "2.17"


def main():
    for target in sys.argv[1:] or TARGETS:
        if target not in TARGETS:
            sys.exit(f"unknown target {target}, expected one of: {' '.join(TARGETS)}")
        release(target)


def release(target):
    home = pathlib.Path.home()
    cargo = pathlib.Path(os.environ.get("CARGO_HOME", home / ".cargo"))
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()

    # For overlapping prefixes the last match is used, so the general ones come first.
    flags = [
        f"--remap-path-prefix={home}=/home",
        f"--remap-path-prefix={cargo}=/cargo",
        f"--remap-path-prefix={sysroot}=/rust",
        f"--remap-path-prefix={ROOT}=/sgtune",
    ]
    env = dict(os.environ, SOURCE_DATE_EPOCH="0", ZERO_AR_DATE="1")
    env.pop("RUSTFLAGS", None)
    tool = ["zigbuild", "--target", target]
    if "windows" in target:
        if target.endswith("gnullvm"):
            # --unwindlib=libunwind is ignored by zig cc, so the library is named explicitly.
            flags += ["-Clink-arg=-lunwind"]
    elif "apple" in target:
        # The library paths of the SDK are not found by zig, so the clang of osxcross is used.
        tool = ["build", "--target", target]
        env["MACOSX_DEPLOYMENT_TARGET"] = "11.0"
        env[f"CARGO_TARGET_{target.upper().replace('-', '_')}_LINKER"] = osxcross(target)
    elif "android" in target:
        tool = ["ndk", "--target", target, "--platform", "26", "build"]
        env.setdefault("ANDROID_NDK_HOME", str(max((home / "Android/ndk").glob("*"), default="")))
    else:
        tool = ["zigbuild", "--target", f"{target}.{GLIBC}"]
        env["PKG_CONFIG_ALLOW_CROSS"] = "1"
        env["PKG_CONFIG_LIBDIR"] = str(alsa(target))
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    print(f"==> {target}", flush=True)
    subprocess.run(["cargo", *tool, "--release", "--locked"], cwd=ROOT, env=env, check=True)

    exe = "sgtune.exe" if "windows" in target else "sgtune"
    data = (ROOT / "target" / target / "release" / exe).read_bytes()
    if "windows" in target:
        data = without_timestamps(data)
    check(data, [str(home), str(ROOT), str(cargo), sysroot, getpass.getuser(), socket.gethostname()])

    out = ROOT / "dist"
    out.mkdir(exist_ok=True)
    path = out / f"sgtune-{target}.tar.gz"
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        texts = [(name, (ROOT / name).read_bytes(), 0o644) for name in ("README.md", "LICENSE")]
        for name, content, mode in [(exe, data, 0o755), *texts]:
            info = tarfile.TarInfo(f"sgtune/{name}")
            info.size, info.mode, info.mtime = len(content), mode, 0
            tar.addfile(info, io.BytesIO(content))
    with open(path, "wb") as f, gzip.GzipFile(filename="", fileobj=f, mode="wb", mtime=0) as z:
        z.write(raw.getvalue())
    print(path)


def osxcross(target):
    cpu = target.split("-")[0]
    for d in os.environ["PATH"].split(os.pathsep):
        for clang in sorted(pathlib.Path(d).glob(f"{cpu}-apple-darwin*-clang")):
            return str(clang)
    sys.exit(f"no {cpu}-apple-darwin*-clang on PATH, osxcross is required")


def alsa(target):
    """Writes a libasound for the target that is only used for linking, and its pkg-config file.

    It has empty functions with the names and symbol versions of the library of this machine, so no
    ALSA package for the other architecture is needed. The real library is loaded at run time.
    """
    out = ROOT / "target" / "alsa" / target
    out.mkdir(parents=True, exist_ok=True)
    libdir = subprocess.check_output(["pkg-config", "--variable=libdir", "alsa"], text=True).strip()
    symbols = subprocess.check_output(["readelf", "--dyn-syms", "-W", f"{libdir}/libasound.so"], text=True)
    versions = {}
    for name, version in re.findall(r" FUNC .* (\w+)@@(\S+)", symbols):
        versions.setdefault(version, []).append(name)
    names = [n for v in versions.values() for n in v]
    (out / "stub.c").write_text("".join(f"void {n}(void) {{}}\n" for n in names))
    (out / "stub.map").write_text("".join(f"{v} {{ global: {'; '.join(n)}; }};\n" for v, n in versions.items()))
    zig = [shutil.which("zig") or sys.exit("zig is required"), "cc", "-target", f"{target.split('-')[0]}-linux-gnu.{GLIBC}"]
    subprocess.run(
        [*zig, "-shared", "-nostdlib", "-fno-builtin", "-w", "-Wl,-soname,libasound.so.2", "-Wl,--version-script=stub.map",
         "-o", "libasound.so", "stub.c"],
        cwd=out, check=True)
    (out / "alsa.pc").write_text(f"Name: alsa\nDescription: ALSA\nVersion: 1.2.0\nLibs: -L{out} -lasound\n")
    return out


def without_timestamps(data):
    """Sets the timestamps in the header and the debug directory of a Windows program to the epoch.

    There is no option for this in zig's linker.
    """
    data = bytearray(data)
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe : pe + 4] != b"PE\0\0" or struct.unpack_from("<H", data, pe + 24)[0] != 0x20B:
        sys.exit("not a 64-bit Windows program")
    struct.pack_into("<I", data, pe + 8, 0)
    sections, optional = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    # The debug directory is entry 6 of the data directories.
    debug, size = struct.unpack_from("<II", data, pe + 24 + 112 + 6 * 8)
    for i in range(sections):
        length, start, _, raw = struct.unpack_from("<IIII", data, pe + 24 + optional + 40 * i + 8)
        if size and start <= debug < start + length:
            for entry in range(debug - start + raw, debug - start + raw + size, 28):
                struct.pack_into("<I", data, entry + 4, 0)
    return bytes(data)


def check(data, words):
    general = {"root", "/root", "localhost", "user"}
    for w in {w for w in words if w not in general and len(w) > 3}:
        for form in (w, w.replace("\\", "/")):
            if form.encode() in data or form.encode("utf-16-le") in data:
                sys.exit(f"the binary contains \"{form}\"")


main()
