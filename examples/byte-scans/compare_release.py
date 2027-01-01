"""Compare an extracted v1.0.0 toolchain with a development build on this host."""

import argparse
import sys
import os
from pathlib import Path
import subprocess
import tempfile


def check(exe, cwd, released):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        src = root / "src"
        src.mkdir()
        (src / "probe.arvel.api").write_text(
            "api module demo::probe;\npub fn increment(let n: i64) -> i64;\n"
        )
        (src / "probe.arvel.impl").write_text(
            "impl module demo::probe;\nfn increment(let n: i64) -> i64 { return n +% 1; }\n"
        )
        print(exe, subprocess.check_output([exe, "--version"], cwd=cwd, text=True).strip())
        for i, flags in enumerate([[], ["--no-alloc"], ["--no-block"],
                                   ["--effect-root", "increment", "--no-alloc"]]):
            lib = root / (f"probe{i}.dll" if os.name == "nt" else f"probe{i}.so")
            header = root / f"probe{i}.h"
            result = subprocess.run(
                [exe, "build", src, "--release", "--lib", "--target-cpu=x86-64-v3",
                 "--emit-c-header", header, "--out", lib, *flags],
                cwd=cwd, env=dict(os.environ, ARVEL_BUILD_DIR=str(root / f"obj{i}")),
                capture_output=True, text=True,
            )
            if released and flags:
                if not result.returncode or f"unknown flag: {flags[0]}" not in result.stderr:
                    raise RuntimeError(f"expected v1.0.0 rejection of {flags}: {result.stderr}")
                print(result.stderr.splitlines()[0])
                continue
            if result.returncode or "increment" not in header.read_text():
                raise RuntimeError(result.stderr or "missing header declaration")
            # A short-lived process unloads the DLL before Windows cleans up the directory.
            subprocess.run([sys.executable, "-c", """
import ctypes, sys
fn = ctypes.CDLL(sys.argv[1]).increment
fn.argtypes = [ctypes.c_int64]
fn.restype = ctypes.c_int64
if fn(41) != 42 or fn(2**63 - 1) != -(2**63):
    raise RuntimeError("C ABI result mismatch")
""", lib], check=True)
            print("increment C ABI passed", *flags)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("development", type=Path)
    args = parser.parse_args()
    check(args.release.resolve(), args.release.resolve().parents[1], True)
    check(args.development.resolve(), Path(__file__).resolve().parents[2], False)
