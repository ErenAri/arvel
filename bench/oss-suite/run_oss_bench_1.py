#!/usr/bin/env python3
"""
ARVEL V4-OSS-BENCH-1 Unified 5-Language Open-Source Benchmark Runner.
Benchmarks ARVEL, C/C++23 (clang 22), Rust (rustc), Zig, and Go on:
  1. 1brc     (gunnarmorling/1brc format, configurable --rows, default 20,000,000)
  2. llama2   (karpathy/llama2.c forward pass, dim=256, 6 layers, 128 greedy steps)
  3. lz4      (lz4/lz4 official block format, >= 16 MB mixed corpus + C<->ARVEL cross-interop)

Measures dual-axis scorecard:
  - Runtime speed (median ms / MB/s / tok/s)
  - Bit-exact cross-language output verification (SHA-256 / 128 tokens / cross-decompression)
  - Clean Dev & Release compile time + 1-line incremental rebuild time
  - Peak RSS (KB) and `.text` size (bytes)
"""
import argparse
import hashlib
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SUITE = ROOT / "bench" / "oss-suite"
IS_WIN = os.name == "nt"
EXE = ".exe" if IS_WIN else ""


def find_arvel(explicit: str | None) -> str:
    if explicit:
        return explicit
    for cand in [
        ROOT / "target" / "release" / f"arvel{EXE}",
        ROOT / "target" / "debug" / f"arvel{EXE}",
    ]:
        if cand.exists():
            return str(cand)
    return "arvel"


def detect_cc(cpp_mode: bool = False) -> str:
    if cpp_mode:
        return "clang++-22" if shutil.which("clang++-22") else "clang++"
    return "clang-22" if shutil.which("clang-22") else "clang"


def tool_version(cmd: list[str]) -> str:
    try:
        out = subprocess.check_output(cmd, stderr=subprocess.STDOUT, text=True).strip()
        return out.splitlines()[0] if out else "unknown"
    except Exception:
        return "NOT_INSTALLED"


def text_section_bytes(binary: Path) -> int:
    if not binary.exists():
        return 0
    if not IS_WIN and shutil.which("size"):
        try:
            out = subprocess.check_output(["size", str(binary)], text=True).splitlines()
            if len(out) >= 2:
                return int(out[1].split()[0])
        except Exception:
            pass
    return binary.stat().st_size


def run_timed(cmd: list[str], env: dict[str, str], iters: int = 3) -> tuple[float, bytes, int]:
    times: list[float] = []
    last_out = b""
    peak_rss_kb = 0
    use_gnu_time = (not IS_WIN) and Path("/usr/bin/time").exists()
    for _ in range(iters):
        if use_gnu_time:
            t0 = time.perf_counter()
            p = subprocess.run(
                ["/usr/bin/time", "-f", "RSS_KB=%M", *cmd],
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=True,
            )
            dt = (time.perf_counter() - t0) * 1000.0
            last_out = p.stdout
            m = re.search(r"RSS_KB=(\d+)", p.stderr.decode("utf-8", "replace"))
            if m:
                peak_rss_kb = max(peak_rss_kb, int(m.group(1)))
        else:
            t0 = time.perf_counter()
            last_out = subprocess.check_output(cmd, env=env)
            dt = (time.perf_counter() - t0) * 1000.0
        times.append(dt)
    return statistics.median(times), last_out, peak_rss_kb


def compile_timed(cmd: list[str], env: dict[str, str] | None = None) -> float:
    t0 = time.perf_counter()
    p = subprocess.run(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if p.returncode != 0:
        sys.stderr.write(f"COMPILE FAILED ({cmd}):\n{p.stderr.decode('utf-8', 'replace')}\n")
        raise subprocess.CalledProcessError(p.returncode, cmd, p.stdout, p.stderr)
    return (time.perf_counter() - t0) * 1000.0


def build_all(
    arvel: str,
    workload: str,
    langs: list[str],
    work_dir: Path,
    cpp_mode: bool = False,
) -> dict[str, dict]:
    info: dict[str, dict] = {}
    wdir = SUITE / workload
    for lang in langs:
        out_dev = work_dir / f"{workload}_{lang}_dev{EXE}"
        out_rel = work_dir / f"{workload}_{lang}_rel{EXE}"
        env = dict(os.environ)
        env["ARVEL_BUILD_DIR"] = str(work_dir / f"ab_{workload}_{lang}")
        if lang == "arvel":
            src_dir = wdir / "arvel"
            dev_ms = compile_timed([arvel, "build", str(src_dir), "--tier1", "--out", str(out_dev)], env)
            rel_ms = compile_timed([arvel, "build", str(src_dir), "--release", "--out", str(out_rel)], env)
            # 1-line incremental rebuild (re-check + tier1 build on touched copy)
            inc_dir = work_dir / f"inc_{workload}_arvel"
            if inc_dir.exists():
                shutil.rmtree(inc_dir)
            shutil.copytree(src_dir, inc_dir)
            compile_timed([arvel, "build", str(inc_dir), "--tier1", "--out", str(out_dev)], env)
            impl_f = inc_dir / "main.arvel.impl"
            impl_f.write_text(impl_f.read_text(encoding="utf-8") + "\n// inc edit\n", encoding="utf-8")
            inc_ms = compile_timed([arvel, "build", str(inc_dir), "--tier1", "--out", str(out_dev)], env)
        elif lang in ("c", "cpp"):
            src = wdir / ("cpp/main.cpp" if cpp_mode else "c/main.c")
            cc = detect_cc(cpp_mode)
            extra = ["-std=c++23"] if cpp_mode else ["-std=c11", "-ffp-contract=off"]
            if IS_WIN and cpp_mode:
                extra.append("-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH")
            libs = [] if IS_WIN else ["-lm", "-pthread"]
            dev_ms = compile_timed([cc, *extra, "-O0", str(src), "-o", str(out_dev), *libs])
            rel_ms = compile_timed([cc, *extra, "-O3", str(src), "-o", str(out_rel), *libs])
            inc_ms = compile_timed([cc, *extra, "-O0", str(src), "-o", str(out_dev), *libs])
        elif lang == "rust":
            src = wdir / "rust" / "main.rs"
            dev_ms = compile_timed(["rustc", "--edition", "2021", "-C", "opt-level=0", str(src), "-o", str(out_dev)])
            rel_ms = compile_timed(["rustc", "--edition", "2021", "-C", "opt-level=3", str(src), "-o", str(out_rel)])
            inc_ms = compile_timed(["rustc", "--edition", "2021", "-C", "opt-level=0", str(src), "-o", str(out_dev)])
        elif lang == "zig":
            src = wdir / "zig" / "main.zig"
            dev_ms = compile_timed(["zig", "build-exe", str(src), "-lc", "-ODebug", f"-femit-bin={out_dev}"])
            rel_ms = compile_timed(["zig", "build-exe", str(src), "-lc", "-OReleaseFast", f"-femit-bin={out_rel}"])
            inc_ms = compile_timed(["zig", "build-exe", str(src), "-lc", "-ODebug", f"-femit-bin={out_dev}"])
        elif lang == "go":
            src = wdir / "go" / "main.go"
            dev_ms = compile_timed(["go", "build", "-gcflags=all=-N -l", "-o", str(out_dev), str(src)])
            rel_ms = compile_timed(["go", "build", "-o", str(out_rel), str(src)])
            inc_ms = compile_timed(["go", "build", "-o", str(out_dev), str(src)])
        else:
            continue
        info[lang] = {
            "exe": out_rel,
            "dev_ms": dev_ms,
            "rel_ms": rel_ms,
            "inc_ms": inc_ms,
            "text_bytes": text_section_bytes(out_rel),
        }
    return info


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--arvel", default=None)
    ap.add_argument("--rows", type=int, default=20_000_000)
    ap.add_argument("--lz4-mb", type=int, default=16)
    ap.add_argument("--iters", type=int, default=3)
    ap.add_argument("--work-dir", default=None)
    args = ap.parse_args()

    arvel = find_arvel(args.arvel)
    work_dir = Path(args.work_dir) if args.work_dir else Path(tempfile.mkdtemp(prefix="arvel_oss_bench_"))
    work_dir.mkdir(parents=True, exist_ok=True)

    # 0. Log exact versions of all 5 toolchains
    print("=== V4_OSS_BENCH_1 TOOLCHAIN VERSIONS ===")
    print(f"arvel : {arvel}")
    print(f"clang : {tool_version([detect_cc(False), '--version'])}")
    print(f"rustc : {tool_version(['rustc', '--version'])}")
    print(f"zig   : {tool_version(['zig', 'version'])}")
    print(f"go    : {tool_version(['go', 'version'])}")

    has_zig = shutil.which("zig") is not None
    has_go = shutil.which("go") is not None

    # 1. Generate deterministic datasets
    gen_exe = work_dir / f"gen_data{EXE}"
    compile_timed([detect_cc(False), "-O3", str(SUITE / "gen_data.c"), "-o", str(gen_exe)])
    brc_file = work_dir / "measurements.txt"
    llama_file = work_dir / "llama2.bin"
    lz4_file = work_dir / "corpus.bin"
    subprocess.run([str(gen_exe), "--1brc", str(brc_file), str(args.rows)], check=True)
    subprocess.run([str(gen_exe), "--llama2", str(llama_file)], check=True)
    subprocess.run([str(gen_exe), "--lz4", str(lz4_file), str(args.lz4_mb)], check=True)
    print(
        f"DATASETS: 1brc_rows={args.rows} ({brc_file.stat().st_size} B), "
        f"llama2={llama_file.stat().st_size} B, lz4={lz4_file.stat().st_size} B"
    )

    # 2. Workload 1: 1brc
    langs_1brc = ["cpp", "rust"] + (["zig"] if has_zig else []) + (["go"] if has_go else []) + ["arvel"]
    b_1brc = build_all(arvel, "1brc", langs_1brc, work_dir, cpp_mode=True)
    print("=== V4_OSS_BENCH_1 [1brc] ===")
    ref_sha = None
    for lang in langs_1brc:
        env = dict(os.environ, OSS_1BRC_FILE=str(brc_file))
        ms, out, rss = run_timed([str(b_1brc[lang]["exe"])], env, args.iters)
        norm = out.replace(b"\r\n", b"\n")
        sha = hashlib.sha256(norm).hexdigest()[:16]
        if ref_sha is None:
            ref_sha = sha
        assert sha == ref_sha, f"1brc SHA mismatch for {lang}: {sha} != {ref_sha}"
        b = b_1brc[lang]
        print(
            f"OSS_1BRC [{lang:5s}]: ms={ms:.2f} sha256={sha} "
            f"dev_ms={b['dev_ms']:.1f} rel_ms={b['rel_ms']:.1f} inc_ms={b['inc_ms']:.1f} "
            f"rss_kb={rss} text_bytes={b['text_bytes']}"
        )

    # 3. Workload 2: llama2.c
    langs_l2 = ["c", "rust"] + (["zig"] if has_zig else []) + (["go"] if has_go else []) + ["arvel"]
    b_l2 = build_all(arvel, "llama2", langs_l2, work_dir, cpp_mode=False)
    print("=== V4_OSS_BENCH_1 [llama2.c] ===")
    ref_toks = None
    for lang in langs_l2:
        env = dict(os.environ, OSS_LLAMA2_FILE=str(llama_file))
        ms, out, rss = run_timed([str(b_l2[lang]["exe"])], env, args.iters)
        lines = out.decode("utf-8").strip().splitlines()
        toks_line = lines[0]
        logits_line = lines[1] if len(lines) > 1 else ""
        if ref_toks is None:
            ref_toks = toks_line
        assert toks_line == ref_toks, f"llama2 token mismatch for {lang}!"
        tok_s = 128.0 / (ms / 1000.0)
        b = b_l2[lang]
        print(
            f"OSS_LLAMA2 [{lang:5s}]: ms={ms:.2f} tok_s={tok_s:.2f} {logits_line} tok_match=1 "
            f"dev_ms={b['dev_ms']:.1f} rel_ms={b['rel_ms']:.1f} inc_ms={b['inc_ms']:.1f} "
            f"rss_kb={rss} text_bytes={b['text_bytes']}"
        )

    # 3b. Equal-ISA x86-64-v3 (AVX2+FMA) 5-language llama2.c comparison (V5 Pillar 2 fairness)
    print("=== V5_OSS_BENCH [llama2.c x86-64-v3] ===")
    for lang in langs_l2:
        out_v3 = work_dir / f"llama2_{lang}_v3{EXE}"
        env_b = dict(os.environ, ARVEL_BUILD_DIR=str(work_dir / f"ab_llama2_v3_{lang}"))
        if lang == "arvel":
            rel_ms = compile_timed(
                [arvel, "build", str(SUITE / "llama2" / "arvel"), "--release", "--target-cpu=x86-64-v3", "--out", str(out_v3)],
                env_b,
            )
        elif lang == "c":
            libs = [] if IS_WIN else ["-lm", "-pthread"]
            rel_ms = compile_timed(
                [detect_cc(False), "-std=c11", "-ffp-contract=off", "-O3", "-march=x86-64-v3", str(SUITE / "llama2" / "c" / "main.c"), "-o", str(out_v3), *libs]
            )
        elif lang == "rust":
            rel_ms = compile_timed(
                ["rustc", "--edition", "2021", "-C", "opt-level=3", "-C", "target-cpu=x86-64-v3", str(SUITE / "llama2" / "rust" / "main.rs"), "-o", str(out_v3)]
            )
        elif lang == "zig":
            rel_ms = compile_timed(
                ["zig", "build-exe", str(SUITE / "llama2" / "zig" / "main.zig"), "-lc", "-OReleaseFast", "-mcpu=x86_64_v3", f"-femit-bin={out_v3}"]
            )
        elif lang == "go":
            env_go = dict(os.environ, GOAMD64="v3")
            rel_ms = compile_timed(
                ["go", "build", "-ldflags=-s -w", "-o", str(out_v3), str(SUITE / "llama2" / "go" / "main.go")],
                env_go,
            )
        else:
            continue
        env_r = dict(os.environ, OSS_LLAMA2_FILE=str(llama_file))
        ms, out, rss = run_timed([str(out_v3)], env_r, args.iters)
        lines = out.decode("utf-8").strip().splitlines()
        toks_line = lines[0]
        logits_line = lines[1] if len(lines) > 1 else ""
        assert toks_line == ref_toks, f"llama2 x86-64-v3 token mismatch for {lang}!"
        tok_s = 128.0 / (ms / 1000.0)
        print(
            f"OSS_LLAMA2_V3 [{lang:5s}]: ms={ms:.2f} tok_s={tok_s:.2f} {logits_line} tok_match=1 "
            f"rel_ms={rel_ms:.1f} rss_kb={rss} text_bytes={text_section_bytes(out_v3)}"
        )

    # 4. Workload 3: lz4-block
    langs_lz4 = ["c", "rust"] + (["zig"] if has_zig else []) + (["go"] if has_go else []) + ["arvel"]
    b_lz4 = build_all(arvel, "lz4", langs_lz4, work_dir, cpp_mode=False)
    print("=== V4_OSS_BENCH_1 [lz4-block] ===")
    ref_cbytes = None
    for lang in langs_lz4:
        env = dict(os.environ, OSS_LZ4_MODE="bench", OSS_LZ4_IN=str(lz4_file))
        ms, out, rss = run_timed([str(b_lz4[lang]["exe"])], env, 1)
        line = out.decode("utf-8").strip()
        m = re.search(r"comp_bytes=(\d+)\s+comp_mb_s=([0-9.]+)\s+decomp_mb_s=([0-9.]+)\s+ok=1", line)
        assert m, f"lz4 bad output for {lang}: {line}"
        cbytes, cmb, dmb = int(m.group(1)), float(m.group(2)), float(m.group(3))
        if ref_cbytes is None:
            ref_cbytes = cbytes
        assert cbytes == ref_cbytes, f"lz4 comp_bytes mismatch for {lang}: {cbytes} != {ref_cbytes}"
        b = b_lz4[lang]
        print(
            f"OSS_LZ4 [{lang:5s}]: comp_bytes={cbytes} comp_mb_s={cmb:.2f} decomp_mb_s={dmb:.2f} "
            f"dev_ms={b['dev_ms']:.1f} rel_ms={b['rel_ms']:.1f} inc_ms={b['inc_ms']:.1f} "
            f"rss_kb={rss} text_bytes={b['text_bytes']}"
        )

    # True bidirectional C <-> ARVEL LZ4 cross-decompression check
    orig_sha = hashlib.sha256(lz4_file.read_bytes()).hexdigest()[:16]
    a_lz4 = work_dir / "arvel.lz4"
    c_lz4 = work_dir / "c.lz4"
    a2c = work_dir / "arvel_to_c.bin"
    c2a = work_dir / "c_to_arvel.bin"
    orig_len = str(lz4_file.stat().st_size)
    subprocess.run(
        [str(b_lz4["arvel"]["exe"])],
        env=dict(os.environ, OSS_LZ4_MODE="compress", OSS_LZ4_IN=str(lz4_file), OSS_LZ4_OUT=str(a_lz4)),
        check=True,
    )
    subprocess.run(
        [str(b_lz4["c"]["exe"])],
        env=dict(os.environ, OSS_LZ4_MODE="decompress", OSS_LZ4_IN=str(a_lz4), OSS_LZ4_OUT=str(a2c), OSS_LZ4_ORIG_LEN=orig_len),
        check=True,
    )
    subprocess.run(
        [str(b_lz4["c"]["exe"])],
        env=dict(os.environ, OSS_LZ4_MODE="compress", OSS_LZ4_IN=str(lz4_file), OSS_LZ4_OUT=str(c_lz4)),
        check=True,
    )
    subprocess.run(
        [str(b_lz4["arvel"]["exe"])],
        env=dict(os.environ, OSS_LZ4_MODE="decompress", OSS_LZ4_IN=str(c_lz4), OSS_LZ4_OUT=str(c2a), OSS_LZ4_ORIG_LEN=orig_len),
        check=True,
    )
    h_a2c = hashlib.sha256(a2c.read_bytes()).hexdigest()[:16]
    h_c2a = hashlib.sha256(c2a.read_bytes()).hexdigest()[:16]
    assert orig_sha == h_a2c == h_c2a, f"LZ4 cross-interop failed: {orig_sha} vs {h_a2c} vs {h_c2a}"
    print(f"OSS_LZ4_CROSS_INTEROP: OK (orig={orig_sha} arvel->c={h_a2c} c->arvel={h_c2a})")
    print("V4_OSS_BENCH_1_COMPLETE: OK")


if __name__ == "__main__":
    main()
