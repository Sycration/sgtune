#!/usr/bin/env python3
"""Builds an anonymous, reproducible release archive.

usage: scripts/release.py <target> [--ndk]

User names, build paths and timestamps are kept out of the result. The binary is searched for
them afterwards, and the script fails if any are found.
"""

import getpass
import gzip
import io
import os
import pathlib
import socket
import subprocess
import sys
import tarfile

ROOT = pathlib.Path(__file__).resolve().parent.parent


def main():
    target = sys.argv[1]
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
    if target.endswith("windows-msvc"):
        flags += ["-Ctarget-feature=+crt-static", "-Clink-arg=/Brepro", "-Clink-arg=/PDBALTPATH:sgtune.pdb"]
    elif target.endswith("windows-gnu"):
        flags += ["-Clink-arg=-Wl,--no-insert-timestamp"]

    env = dict(os.environ, SOURCE_DATE_EPOCH="0", ZERO_AR_DATE="1")
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    env.pop("RUSTFLAGS", None)
    build = ["build", "--release", "--locked", "--target", target]
    if "--ndk" in sys.argv:
        build = ["ndk", "--target", target, "--platform", "26"] + build[:3]
    subprocess.run(["cargo", *build], cwd=ROOT, env=env, check=True)

    exe = "sgtune.exe" if "windows" in target else "sgtune"
    data = (ROOT / "target" / target / "release" / exe).read_bytes()
    check(data, [str(home), str(ROOT), str(cargo), sysroot, getpass.getuser(), socket.gethostname()])

    out = ROOT / "dist"
    out.mkdir(exist_ok=True)
    path = out / f"sgtune-{target}.tar.gz"
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for name, content, mode in [(exe, data, 0o755), ("README.md", (ROOT / "README.md").read_bytes(), 0o644)]:
            info = tarfile.TarInfo(f"sgtune/{name}")
            info.size, info.mode, info.mtime = len(content), mode, 0
            tar.addfile(info, io.BytesIO(content))
    with open(path, "wb") as f, gzip.GzipFile(filename="", fileobj=f, mode="wb", mtime=0) as z:
        z.write(raw.getvalue())
    print(path)


def check(data, words):
    # Names of build containers are too general to be searched for.
    general = {"root", "runner", "runneradmin", "/root", "localhost", "user", ""}
    for w in {w for w in words if w not in general and len(w) > 3}:
        for form in (w, w.replace("\\", "/")):
            if form.encode() in data or form.encode("utf-16-le") in data:
                sys.exit(f"the binary contains \"{form}\"")


main()
