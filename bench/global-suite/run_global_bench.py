#!/usr/bin/env python3
"""
V6-GLOBAL-BENCH — 5-Language Global Standardized Benchmark Runner
Benchmarks ARVEL vs C (clang-22 -O3), Rust (rustc -O3), Zig (-OReleaseFast), Go (go build)
on 5 CLBG / hanabi1224 kernels + 2 Kostya benchmarks, reporting both baseline x86-64 and
equal-ISA x86-64-v3 (AVX2+FMA) where vectorization/FMA matters.
"""
import argparse
import hashlib
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SUITE = ROOT / "bench" / "global-suite"
IS_WIN = platform.system() == "Windows"
EXE = ".exe" if IS_WIN else ""


def detect_cc() -> str:
    env_cc = os.environ.get("ARVEL_CC")
    if env_cc and shutil.which(env_cc):
        return env_cc
    for c in ("clang-22", "clang", "gcc"):
        if shutil.which(c):
            return c
    raise RuntimeError("No C compiler found")


def detect_arvel() -> str:
    for cand in (
        ROOT / "target" / "release" / f"arvel{EXE}",
        ROOT / "target" / "debug" / f"arvel{EXE}",
    ):
        if cand.exists():
            return str(cand)
    raise RuntimeError("arvel binary not found; build target/release/arvel first")


def tool_version(cmd: list[str]) -> str:
    try:
        out = subprocess.check_output(cmd, stderr=subprocess.STDOUT, text=True)
        return out.strip().splitlines()[0]
    except Exception:
        return "unavailable"


def text_section_bytes(exe_path: Path) -> int:
    if not IS_WIN and shutil.which("size"):
        try:
            out = subprocess.check_output(["size", str(exe_path)], text=True)
            lines = out.strip().splitlines()
            if len(lines) >= 2:
                return int(lines[1].split()[0])
        except Exception:
            pass
    return exe_path.stat().st_size if exe_path.exists() else 0


def compile_timed(cmd: list[str], env: dict | None = None) -> float:
    t0 = time.perf_counter()
    res = subprocess.run(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    dt = (time.perf_counter() - t0) * 1000.0
    if res.returncode != 0:
        raise RuntimeError(
            f"Compile failed ({res.returncode}): {' '.join(cmd)}\n"
            f"STDOUT:\n{res.stdout.decode(errors='replace')}\n"
            f"STDERR:\n{res.stderr.decode(errors='replace')}"
        )
    return dt


def run_timed(cmd: list[str], env: dict | None, iters: int) -> tuple[float, bytes, int]:
    times = []
    out_bytes = b""
    rss_kb = 0
    has_gtime = (not IS_WIN) and Path("/usr/bin/time").exists()
    for _ in range(iters):
        if has_gtime:
            t0 = time.perf_counter()
            res = subprocess.run(
                ["/usr/bin/time", "-f", "MAXRSS=%M", *cmd],
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            dt = (time.perf_counter() - t0) * 1000.0
            if res.returncode != 0:
                raise RuntimeError(f"Run failed: {cmd}\n{res.stderr.decode(errors='replace')}")
            out_bytes = res.stdout
            m = re.search(r"MAXRSS=(\d+)", res.stderr.decode(errors="replace"))
            if m:
                rss_kb = max(rss_kb, int(m.group(1)))
            times.append(dt)
        else:
            t0 = time.perf_counter()
            res = subprocess.run(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            dt = (time.perf_counter() - t0) * 1000.0
            if res.returncode != 0:
                raise RuntimeError(f"Run failed: {cmd}\n{res.stderr.decode(errors='replace')}")
            out_bytes = res.stdout
            times.append(dt)
    return statistics.median(times), out_bytes, rss_kb


def build_lang(arvel: str, cc: str, bench: str, lang: str, work: Path, v3: bool) -> dict:
    tag = f"{bench}_{lang}{'_v3' if v3 else ''}"
    exe = work / f"{tag}{EXE}"
    dev_exe = work / f"{tag}_dev{EXE}"
    libs = [] if IS_WIN else ["-lm", "-pthread"]
    dev_ms = 0.0

    if lang == "arvel":
        src = SUITE / bench / "arvel"
        env_b = dict(os.environ, ARVEL_BUILD_DIR=str(work / f"ab_{tag}"))
        if not v3:
            dev_ms = compile_timed([arvel, "build", str(src), "--tier1", "--out", str(dev_exe)], env_b)
            rel_ms = compile_timed([arvel, "build", str(src), "--release", "--out", str(exe)], env_b)
        else:
            rel_ms = compile_timed(
                [arvel, "build", str(src), "--release", "--target-cpu=x86-64-v3", "--out", str(exe)],
                env_b,
            )
    elif lang == "c":
        src = SUITE / bench / "c" / "main.c"
        if not v3:
            dev_ms = compile_timed([cc, "-std=c11", "-ffp-contract=off", "-O0", str(src), "-o", str(dev_exe), *libs])
            rel_ms = compile_timed([cc, "-std=c11", "-ffp-contract=off", "-O3", str(src), "-o", str(exe), *libs])
        else:
            rel_ms = compile_timed([cc, "-std=c11", "-ffp-contract=off", "-O3", "-march=x86-64-v3", str(src), "-o", str(exe), *libs])
    elif lang == "rust":
        src = SUITE / bench / "rust" / "main.rs"
        if not v3:
            dev_ms = compile_timed(["rustc", "--edition", "2021", "-C", "opt-level=0", str(src), "-o", str(dev_exe)])
            rel_ms = compile_timed(["rustc", "--edition", "2021", "-C", "opt-level=3", str(src), "-o", str(exe)])
        else:
            rel_ms = compile_timed(
                ["rustc", "--edition", "2021", "-C", "opt-level=3", "-C", "target-cpu=x86-64-v3", str(src), "-o", str(exe)]
            )
    elif lang == "zig":
        src = SUITE / bench / "zig" / "main.zig"
        if not v3:
            dev_ms = compile_timed(["zig", "build-exe", str(src), "-lc", "-ODebug", f"-femit-bin={dev_exe}"])
            rel_ms = compile_timed(["zig", "build-exe", str(src), "-lc", "-OReleaseFast", f"-femit-bin={exe}"])
        else:
            rel_ms = compile_timed(
                ["zig", "build-exe", str(src), "-lc", "-OReleaseFast", "-mcpu=x86_64_v3", f"-femit-bin={exe}"]
            )
    elif lang == "go":
        src = SUITE / bench / "go" / "main.go"
        if not v3:
            dev_ms = compile_timed(["go", "build", "-gcflags=all=-N -l", "-o", str(dev_exe), str(src)])
            rel_ms = compile_timed(["go", "build", "-ldflags=-s -w", "-o", str(exe), str(src)])
        else:
            env_go = dict(os.environ, GOAMD64="v3")
            rel_ms = compile_timed(["go", "build", "-ldflags=-s -w", "-o", str(exe), str(src)], env_go)
    else:
        raise ValueError(lang)

    return {"exe": exe, "dev_ms": dev_ms, "rel_ms": rel_ms, "text_bytes": text_section_bytes(exe)}


def sha256_short(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()[:16]


def run_benchmark(
    arvel: str,
    cc: str,
    langs: list[str],
    work: Path,
    bench: str,
    run_args: list[str],
    iters: int,
    mode: str,
    v3: bool = False,
) -> None:
    tag = f"{bench} x86-64-v3" if v3 else bench
    prefix = "GLOBAL_V3" if v3 else "GLOBAL"
    print(f"=== V6_GLOBAL_BENCH [{tag}] ===")
    ref_out = None
    ref_val = None
    c_ms = None
    rust_ms = None
    results = []
    env_vars = {
        "binary-trees": "GLOBAL_BT_N",
        "n-body": "GLOBAL_NBODY_N",
        "spectral-norm": "GLOBAL_SN_N",
        "mandelbrot": "GLOBAL_MANDEL_N",
        "fannkuch-redux": "GLOBAL_FK_N",
        "brainfuck": "GLOBAL_BF_FILE",
        "matmul": "GLOBAL_MATMUL_N",
    }
    run_env = dict(os.environ)
    if bench in env_vars and run_args:
        run_env[env_vars[bench]] = run_args[0]
    for lang in langs:
        b = build_lang(arvel, cc, bench, lang, work, v3=v3)
        ms, out, rss = run_timed([str(b["exe"]), *run_args], run_env, iters)
        if mode == "exact_text":
            txt = out.decode("utf-8").replace("\r\n", "\n").strip()
            if ref_out is None:
                ref_out = txt
            assert txt == ref_out, f"{tag} output mismatch for {lang}:\nGOT:\n{txt}\nEXP:\n{ref_out}"
            proof = f"sha256={sha256_short(txt.encode())} match=1"
            if len(txt) <= 48 and "\n" not in txt:
                proof = f"out={txt} match=1"
        elif mode == "sha256":
            h = sha256_short(out)
            if ref_out is None:
                ref_out = h
            assert h == ref_out, f"{tag} SHA-256 mismatch for {lang}: {h} != {ref_out} (len={len(out)})"
            proof = f"sha256={h} bytes={len(out)} match=1"
        elif mode == "float_tol":
            txt = out.decode("utf-8").strip()
            val = float(txt)
            if ref_val is None:
                ref_val = val
            assert abs(val - ref_val) <= 1e-4, f"{tag} float mismatch for {lang}: {val} != {ref_val}"
            proof = f"out={txt} match=1"
        else:
            raise ValueError(mode)

        if lang == "c":
            c_ms = ms
        elif lang == "rust":
            rust_ms = ms
        results.append((lang, ms, b, rss, proof))

    for lang, ms, b, rss, proof in results:
        rc = (ms / c_ms) if c_ms else 1.0
        rr = (ms / rust_ms) if rust_ms else 1.0
        print(
            f"{prefix} [{bench:14s}] [{lang:5s}]: ms={ms:.2f} vs_c={rc:.2f}x vs_rust={rr:.2f}x "
            f"{proof} dev_ms={b['dev_ms']:.1f} rel_ms={b['rel_ms']:.1f} "
            f"rss_kb={rss} text_bytes={b['text_bytes']}"
        )


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--iters", type=int, default=3)
    ap.add_argument("--bt-n", type=int, default=19)
    ap.add_argument("--nbody-n", type=int, default=20000000)
    ap.add_argument("--sn-n", type=int, default=3500)
    ap.add_argument("--mandel-n", type=int, default=4000)
    ap.add_argument("--fk-n", type=int, default=11)
    ap.add_argument("--matmul-n", type=int, default=1000)
    ap.add_argument("--only", type=str, default="")
    args = ap.parse_args()

    arvel = detect_arvel()
    cc = detect_cc()
    has_zig = shutil.which("zig") is not None
    has_go = shutil.which("go") is not None
    langs = ["c", "rust"] + (["zig"] if has_zig else []) + (["go"] if has_go else []) + ["arvel"]

    print("=== V6_GLOBAL_BENCH TOOLCHAIN VERSIONS ===")
    print("clang :", tool_version([cc, "--version"]))
    print("rustc :", tool_version(["rustc", "--version"]))
    print("zig   :", tool_version(["zig", "version"]) if has_zig else "none")
    print("go    :", tool_version(["go", "version"]) if has_go else "none")
    print(f"PARAMS: bt={args.bt_n} nbody={args.nbody_n} sn={args.sn_n} mandel={args.mandel_n} fk={args.fk_n} matmul={args.matmul_n} iters={args.iters}")

    only = set(x.strip() for x in args.only.split(",") if x.strip())
    bf_file = str(SUITE / "brainfuck" / "bench.b")

    specs = [
        ("binary-trees", [str(args.bt_n)], "exact_text", False),
        ("n-body", [str(args.nbody_n)], "exact_text", True),
        ("spectral-norm", [str(args.sn_n)], "exact_text", True),
        ("mandelbrot", [str(args.mandel_n)], "sha256", True),
        ("fannkuch-redux", [str(args.fk_n)], "exact_text", False),
        ("brainfuck", [bf_file], "sha256", False),
        ("matmul", [str(args.matmul_n)], "float_tol", True),
    ]

    with tempfile.TemporaryDirectory(prefix="arvel_v6_global_") as td:
        work = Path(td)
        for bench, rargs, mode, do_v3 in specs:
            if only and bench not in only:
                continue
            run_benchmark(arvel, cc, langs, work, bench, rargs, args.iters, mode, v3=False)
            if do_v3:
                run_benchmark(arvel, cc, langs, work, bench, rargs, args.iters, mode, v3=True)


if __name__ == "__main__":
    main()
