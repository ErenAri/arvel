#!/usr/bin/env python3
"""
ARVEL V7-BATCH-2 Zero-Asterisk 5-Language Benchmark Harness (`arvel-db`).
Compiles and benchmarks C++23, Rust, Zig, Go, and ARVEL on EQUAL `x86-64-v3` (AVX2+FMA)
across 3 real data-oriented engine workloads:
  1. `olap`   — 10M-row Columnar OLAP (TPC-H Q6 + Q1)
  2. `rag`    — 65,536 x 128D Hybrid AI Vector + Columnar Metadata Top-10 RAG Search
  3. `wal-kv` — Durable io_uring WAL (64 x 256 framed records + fsync + replay + 100K lookups)
"""
import argparse
import os
import re
import shutil
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
BENCH_DIR = Path(__file__).resolve().parent
IS_WIN = sys.platform.startswith("win")
EXE_EXT = ".exe" if IS_WIN else ""


def find_bin(*names):
    for n in names:
        p = shutil.which(n)
        if p:
            return p
    return None


def tool_version(exe, flag="--version"):
    if not exe:
        return "none"
    try:
        r = subprocess.run([exe, flag], capture_output=True, text=True, timeout=10)
        out = (r.stdout or r.stderr).strip().splitlines()
        return out[0] if out else "unknown"
    except Exception:
        return "unknown"


def measure_text_bytes(exe_path: Path) -> int:
    if not IS_WIN and shutil.which("size"):
        r = subprocess.run(["size", str(exe_path)], capture_output=True, text=True)
        lines = r.stdout.strip().splitlines()
        if len(lines) >= 2:
            parts = lines[1].split()
            if parts and parts[0].isdigit():
                return int(parts[0])
    return exe_path.stat().st_size if exe_path.exists() else 0


def count_unsafe_blocks(src_path: Path, lang: str) -> str:
    if lang == "cpp":
        return "unguarded"
    if lang == "zig":
        return "unguarded"
    if lang == "go":
        return "0 (GC)"
    txt = src_path.read_text(encoding="utf-8", errors="ignore")
    cnt = len(re.findall(r"\bunsafe\b", txt))
    return str(cnt)


def timed_build(cmd, env=None) -> float:
    t0 = time.perf_counter()
    r = subprocess.run(cmd, env=env, capture_output=True, text=True)
    dt = (time.perf_counter() - t0) * 1000.0
    if r.returncode != 0:
        raise RuntimeError(
            f"Build failed ({r.returncode}): {' '.join(cmd)}\nSTDOUT:\n{r.stdout}\nSTDERR:\n{r.stderr}"
        )
    return dt


def build_lang(arvel, cxx, rustc, zig, go_bin, workload: str, lang: str, work: Path):
    wdir = BENCH_DIR / workload
    dev_exe = work / f"{workload}_{lang}_dev{EXE_EXT}"
    rel_exe = work / f"{workload}_{lang}_rel{EXE_EXT}"
    env = os.environ.copy()

    if lang == "cpp":
        src = wdir / "cpp" / "main.cpp"
        extra = ["-pthread"] if not IS_WIN else ["-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH"]
        dev_ms = timed_build([cxx, "-std=c++23", "-O0", "-march=x86-64-v3", str(src), "-o", str(dev_exe)] + extra, env)
        rel_ms = timed_build([cxx, "-std=c++23", "-O3", "-march=x86-64-v3", "-ffp-contract=off", str(src), "-o", str(rel_exe)] + extra, env)
        unsafe_str = count_unsafe_blocks(src, lang)
    elif lang == "rust":
        src = wdir / "rust" / "main.rs"
        dev_ms = timed_build([rustc, "--edition=2024", "-C", "opt-level=0", "-C", "target-cpu=x86-64-v3", str(src), "-o", str(dev_exe)], env)
        rel_ms = timed_build([rustc, "--edition=2024", "-C", "opt-level=3", "-C", "target-cpu=x86-64-v3", str(src), "-o", str(rel_exe)], env)
        unsafe_str = count_unsafe_blocks(src, lang)
    elif lang == "zig":
        src = wdir / "zig" / "main.zig"
        dev_ms = timed_build([zig, "build-exe", "-lc", "-ODebug", "-mcpu=x86_64_v3", str(src), f"-femit-bin={dev_exe}"], env)
        rel_ms = timed_build([zig, "build-exe", "-lc", "-OReleaseFast", "-mcpu=x86_64_v3", str(src), f"-femit-bin={rel_exe}"], env)
        unsafe_str = count_unsafe_blocks(src, lang)
    elif lang == "go":
        src = wdir / "go" / "main.go"
        env["GOAMD64"] = "v3"
        dev_ms = timed_build([go_bin, "build", "-gcflags=all=-N -l", "-o", str(dev_exe), str(src)], env)
        rel_ms = timed_build([go_bin, "build", "-o", str(rel_exe), str(src)], env)
        unsafe_str = count_unsafe_blocks(src, lang)
    elif lang == "arvel":
        src_dir = wdir / "arvel"
        env["ARVEL_BUILD_DIR"] = str(work / f"ab_{workload}_arvel")
        dev_ms = timed_build([arvel, "build", str(src_dir), "--tier1", "--target-cpu=x86-64-v3", "--out", str(dev_exe)], env)
        rel_ms = timed_build([arvel, "build", str(src_dir), "--release", "--target-cpu=x86-64-v3", "--out", str(rel_exe)], env)
        unsafe_str = count_unsafe_blocks(src_dir / "main.arvel.impl", lang)
    else:
        raise ValueError(lang)

    return {
        "exe": rel_exe,
        "dev_ms": dev_ms,
        "rel_ms": rel_ms,
        "text_bytes": measure_text_bytes(rel_exe),
        "unsafe": unsafe_str,
    }


def run_timed(exe: Path, env: dict, cwd: Path):
    rss_kb = 0
    if not IS_WIN and Path("/usr/bin/time").exists():
        r = subprocess.run(["/usr/bin/time", "-f", "MAXRSS=%M", str(exe)], env=env, cwd=cwd, capture_output=True, text=True)
        for line in r.stderr.splitlines():
            if line.startswith("MAXRSS="):
                try:
                    rss_kb = int(line.split("=", 1)[1].strip())
                except ValueError:
                    pass
    else:
        r = subprocess.run([str(exe)], env=env, cwd=cwd, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"Run failed ({r.returncode}) for {exe}:\nSTDOUT:\n{r.stdout}\nSTDERR:\n{r.stderr}")
    lines = [ln.strip() for ln in r.stdout.strip().splitlines() if ln.strip()]
    if len(lines) < 2:
        raise RuntimeError(f"Unexpected output from {exe}: {r.stdout!r}")
    query_ms = float(lines[0])
    chk = lines[1].lower()
    return query_ms, chk, rss_kb


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--iters", type=int, default=3)
    ap.add_argument("--olap-n", type=int, default=10_000_000)
    ap.add_argument("--rag-n", type=int, default=65_536)
    ap.add_argument("--rag-q", type=int, default=64)
    ap.add_argument("--wal-batches", type=int, default=64)
    ap.add_argument("--wal-bsize", type=int, default=256)
    ap.add_argument("--wal-lookups", type=int, default=100_000)
    ap.add_argument("--c2-batches", type=int, default=256)
    ap.add_argument("--c2-bsize", type=int, default=512)
    ap.add_argument("--c2-lookups", type=int, default=250_000)
    ap.add_argument("--b2-reps", type=int, default=16)
    ap.add_argument("--c3-pages", type=int, default=4096)
    ap.add_argument("--c3-rounds", type=int, default=1024)
    ap.add_argument("--with-b2", action="store_true")
    ap.add_argument("--with-c2", action="store_true")
    ap.add_argument("--with-c3", action="store_true")
    ap.add_argument("--with-c3-mt", action="store_true")
    ap.add_argument("--with-sqlite", action="store_true")
    ap.add_argument("--threads", type=int, default=4)
    ap.add_argument("--only", type=str, default="")
    ap.add_argument("--arvel", type=str, default="")
    args = ap.parse_args()

    arvel = args.arvel or str(ROOT / "target" / "release" / f"arvel{EXE_EXT}")
    if not Path(arvel).exists():
        arvel = find_bin("arvel") or arvel
    cxx = find_bin("clang++-22", "clang++")
    rustc = find_bin("rustc")
    zig = find_bin("zig")
    go_bin = find_bin("go")

    langs = []
    if cxx:
        langs.append("cpp")
    if rustc:
        langs.append("rust")
    if zig:
        langs.append("zig")
    if go_bin:
        langs.append("go")
    langs.append("arvel")

    print("=== V7_ARVEL_DB TOOLCHAIN VERSIONS (EQUAL x86-64-v3) ===")
    print(f"clang++: {tool_version(cxx)}")
    print(f"rustc  : {tool_version(rustc)}")
    print(f"zig    : {tool_version(zig, 'version')}")
    print(f"go     : {tool_version(go_bin, 'version')}")
    print(f"PARAMS : olap_n={args.olap_n} rag_n={args.rag_n} rag_q={args.rag_q} wal={args.wal_batches}x{args.wal_bsize}+{args.wal_lookups} threads={args.threads} iters={args.iters}")

    workloads = ["olap", "rag"]
    if args.with_b2:
        workloads.append("rag-b2")
    workloads.append("wal-kv")
    if args.with_c2:
        workloads.append("wal-c2")
    if args.with_c3:
        workloads.append("async-pages")
    if args.with_c3_mt:
        workloads.append("c3-mt")
    if args.only:
        workloads = [w.strip() for w in args.only.split(",") if w.strip()]

    run_env = os.environ.copy()
    run_env["V7_OLAP_N"] = str(args.olap_n)
    run_env["V7_RAG_N"] = str(args.rag_n)
    run_env["V7_RAG_Q"] = str(args.rag_q)
    run_env["V7_RAG_REPS"] = "1"
    run_env["V7_WAL_BATCHES"] = str(args.wal_batches)
    run_env["V7_WAL_BSIZE"] = str(args.wal_bsize)
    run_env["V7_WAL_LOOKUPS"] = str(args.wal_lookups)
    run_env["V7_WAL_PREINIT"] = "0"
    run_env["V81_PAGES"] = str(args.c3_pages)
    run_env["V81_ROUNDS"] = str(args.c3_rounds)
    run_env["V81_SHARDS"] = "1"
    run_env["V7_THREADS"] = str(args.threads)

    with tempfile.TemporaryDirectory(prefix="arvel_v7_db_") as tmp:
        work = Path(tmp)
        built_cache = {}
        for wl in workloads:
            print(f"=== V7_ARVEL_DB [{wl}] ===")
            if wl == "wal-c2":
                src_wl = "wal-kv"
            elif wl == "rag-b2":
                src_wl = "rag"
            elif wl == "c3-mt":
                src_wl = "async-pages"
            else:
                src_wl = wl
            wl_env = run_env.copy()
            if wl == "wal-c2":
                wl_env["V7_WAL_BATCHES"] = str(args.c2_batches)
                wl_env["V7_WAL_BSIZE"] = str(args.c2_bsize)
                wl_env["V7_WAL_LOOKUPS"] = str(args.c2_lookups)
                wl_env["V7_WAL_PREINIT"] = "1"
            elif wl == "rag-b2":
                wl_env["V7_RAG_REPS"] = str(args.b2_reps)
            elif wl == "c3-mt":
                wl_env["V81_SHARDS"] = "4"
            else:
                wl_env["V7_WAL_PREINIT"] = "0"
                wl_env["V7_RAG_REPS"] = "1"
                wl_env["V81_SHARDS"] = "1"
            results = {}
            ref_chk = None
            for lang in langs:
                key = (src_wl, lang)
                if key not in built_cache:
                    built_cache[key] = build_lang(arvel, cxx, rustc, zig, go_bin, src_wl, lang, work)
                b = built_cache[key]
                times = []
                max_rss = 0
                chk = None
                for _ in range(args.iters):
                    qms, c, rss = run_timed(b["exe"], wl_env, work)
                    times.append(qms)
                    max_rss = max(max_rss, rss)
                    chk = c
                if ref_chk is None:
                    ref_chk = chk
                match = 1 if chk == ref_chk else 0
                med_ms = statistics.median(times)
                results[lang] = {
                    "ms": med_ms,
                    "chk": chk,
                    "match": match,
                    "dev_ms": b["dev_ms"],
                    "rel_ms": b["rel_ms"],
                    "rss_kb": max_rss,
                    "text_bytes": b["text_bytes"],
                    "unsafe": b["unsafe"],
                }

            cpp_ms = results.get("cpp", results["arvel"])["ms"]
            rust_ms = results.get("rust", results["arvel"])["ms"]
            for lang in langs:
                r = results[lang]
                sec = max(r["ms"] / 1000.0, 1e-9)
                if wl == "olap":
                    tp = f"{(args.olap_n / 1e6) / sec:.1f} Mrows/s"
                elif wl == "rag":
                    tp = f"{args.rag_q / sec:.1f} QPS"
                elif wl == "rag-b2":
                    tp = f"{(args.rag_q * args.b2_reps) / sec:.1f} QPS ({r['ms'] / args.b2_reps:.2f} ms/batch)"
                elif wl in ("async-pages", "c3-mt"):
                    total_ios = args.c3_rounds * 16 * 2
                    tp = f"{total_ios / sec:.0f} IOPS ({(total_ios * 4096 / (1024 * 1024)) / sec:.0f} MB/s)"
                elif wl == "wal-c2":
                    total_ops = args.c2_batches * args.c2_bsize + args.c2_lookups
                    tp = f"{total_ops / sec:.0f} ops/s"
                else:
                    total_ops = args.wal_batches * args.wal_bsize + args.wal_lookups
                    tp = f"{total_ops / sec:.0f} ops/s"
                vs_cpp = r["ms"] / cpp_ms if cpp_ms > 0 else 1.0
                vs_rust = r["ms"] / rust_ms if rust_ms > 0 else 1.0
                print(
                    f"V7_ARVEL_DB [{wl:<6}] [{lang:<5}]: ms={r['ms']:.2f} tp=\"{tp}\" "
                    f"vs_cpp={vs_cpp:.2f}x vs_rust={vs_rust:.2f}x chk={r['chk']} match={r['match']} "
                    f"dev_ms={r['dev_ms']:.1f} rel_ms={r['rel_ms']:.1f} rss_kb={r['rss_kb']} "
                    f"text_bytes={r['text_bytes']} unsafe={r['unsafe']}"
                )
                if r["match"] != 1:
                    raise SystemExit(
                        f"CHECKSUM MISMATCH in {wl} for {lang}: got {r['chk']} != ref {ref_chk}"
                    )

            if wl == "wal-c2" and args.with_sqlite:
                sq_times = []
                sq_chk = 0
                for _ in range(args.iters):
                    dbp = work / "v8_ref_sqlite.db"
                    for p in [dbp, Path(str(dbp) + "-wal"), Path(str(dbp) + "-shm")]:
                        if p.exists():
                            p.unlink()
                    conn = sqlite3.connect(str(dbp), isolation_level=None)
                    conn.execute("PRAGMA journal_mode=WAL;")
                    conn.execute("PRAGMA synchronous=FULL;")
                    conn.execute("CREATE TABLE kv (k INTEGER PRIMARY KEY, v INTEGER);")
                    t0 = time.perf_counter()
                    cur = conn.cursor()
                    for b in range(args.c2_batches):
                        cur.execute("BEGIN;")
                        for r_i in range(args.c2_bsize):
                            seq = b * args.c2_bsize + r_i
                            key = (seq * 2654435761) & 8191
                            if (seq % 10) == 9:
                                cur.execute("DELETE FROM kv WHERE k = ?;", (key,))
                            else:
                                cur.execute(
                                    "INSERT OR REPLACE INTO kv (k, v) VALUES (?, ?);",
                                    (key, seq * 131 + 17),
                                )
                        cur.execute("COMMIT;")
                    chk_acc = 0
                    for l_i in range(args.c2_lookups):
                        key = (l_i * 2654435761) & 8191
                        row = cur.execute("SELECT v FROM kv WHERE k = ?;", (key,)).fetchone()
                        if row is not None:
                            chk_acc = (chk_acc + row[0]) & 0xFFFFFFFFFFFFFFFF
                    sq_times.append((time.perf_counter() - t0) * 1000.0)
                    sq_chk = chk_acc
                    conn.close()
                sq_ms = statistics.median(sq_times)
                sq_sec = max(sq_ms / 1000.0, 1e-9)
                sq_ops = args.c2_batches * args.c2_bsize + args.c2_lookups
                sq_tp = f"{sq_ops / sq_sec:.0f} ops/s"
                sq_chk_hex = f"0x{sq_chk:016x}"
                sq_match = 1 if sq_chk_hex == ref_chk else 0
                print(
                    f"V8_SQLITE3_REF [wal-c2] [sqlite3]: ms={sq_ms:.2f} tp=\"{sq_tp}\" "
                    f"vs_arvel={sq_ms / max(results['arvel']['ms'], 1e-9):.2f}x "
                    f"chk={sq_chk_hex} match={sq_match} (informational PRAGMA journal_mode=WAL; synchronous=FULL)"
                )


if __name__ == "__main__":
    main()
