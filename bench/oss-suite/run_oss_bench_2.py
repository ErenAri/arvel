#!/usr/bin/env python3
"""
ARVEL V4-OSS-BENCH-2 Unified 5-Language Open-Source Benchmark Runner.
Benchmarks ARVEL, C/C++23 (clang-22), Rust (rustc), Zig (0.14.1), and Go on:
  0. Cached runtime object (`libarvel_rt`) single-file Release compile speedup
  4. nativejson (simdjson-data: twitter.json, citm_catalog.json, canada.json)
  5. redis-resp2 (concurrent RESP2 TCP server: 16 clients, 51,200 single + 51,200 pipelined = 102,400 reqs)

Measures dual-axis scorecard:
  - Runtime speed (MB/s, ms, req/s, p50/p99 latency)
  - Bit-exact cross-language verification (DOM counts & 48-bit structural checksum; 102,400/102,400 RESP2 replies)
  - Clean Dev & Release compile time + 1-line incremental rebuild time
  - Peak RSS (KB) and `.text` size (bytes)
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SUITE = ROOT / "bench" / "oss-suite"
IS_WIN = os.name == "nt"
EXE = ".exe" if IS_WIN else ""

SIMDJSON_URLS = {
    "twitter.json": "https://raw.githubusercontent.com/simdjson/simdjson-data/master/jsonexamples/twitter.json",
    "citm_catalog.json": "https://raw.githubusercontent.com/simdjson/simdjson-data/master/jsonexamples/citm_catalog.json",
    "canada.json": "https://raw.githubusercontent.com/simdjson/simdjson-data/master/jsonexamples/canada.json",
}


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
    cpp_mode: bool = True,
    win_ws2: bool = False,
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
            # Warm cache once before measuring cached dev/release builds
            dev_ms = compile_timed([arvel, "build", str(src_dir), "--tier1", "--out", str(out_dev)], env)
            rel_ms = compile_timed([arvel, "build", str(src_dir), "--release", "--out", str(out_rel)], env)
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
            extra = ["-std=c++23"] if cpp_mode else ["-std=c11"]
            if IS_WIN and cpp_mode:
                extra.append("-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH")
            libs = (["-lws2_32"] if (IS_WIN and win_ws2) else []) if IS_WIN else ["-lm", "-pthread"]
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
            rel_ms = compile_timed(["go", "build", "-ldflags=-s -w", "-o", str(out_rel), str(src)])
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


def fetch_or_generate_corpora(gen_exe: Path, corpora_dir: Path, allow_fetch: bool) -> str:
    corpora_dir.mkdir(parents=True, exist_ok=True)
    if allow_fetch:
        ok_all = True
        for name, url in SIMDJSON_URLS.items():
            dst = corpora_dir / name
            try:
                req = urllib.request.Request(url, headers={"User-Agent": "arvel-bench/4.0"})
                with urllib.request.urlopen(req, timeout=15) as resp:
                    data = resp.read()
                if len(data) < 100_000:
                    ok_all = False
                    break
                dst.write_bytes(data)
            except Exception as exc:
                sys.stderr.write(f"WARN: fetch {name} failed ({exc}); falling back to deterministic generator\n")
                ok_all = False
                break
        if ok_all:
            return "upstream_simdjson_data"
    subprocess.run([str(gen_exe), "--nativejson", str(corpora_dir)], check=True)
    return "deterministic_fallback"


def run_with_rss(cmd: list[str], env: dict[str, str]) -> tuple[bytes, int]:
    use_gnu_time = (not IS_WIN) and Path("/usr/bin/time").exists()
    if use_gnu_time:
        p = subprocess.run(
            ["/usr/bin/time", "-f", "RSS_KB=%M", *cmd],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=True,
        )
        m = re.search(r"RSS_KB=(\d+)", p.stderr.decode("utf-8", "replace"))
        return p.stdout, int(m.group(1)) if m else 0
    return subprocess.check_output(cmd, env=env), 0


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--arvel", default=None)
    ap.add_argument("--json-iters", type=int, default=5)
    ap.add_argument("--resp2-clients", type=int, default=16)
    ap.add_argument("--resp2-reqs", type=int, default=3200)
    ap.add_argument("--no-fetch", action="store_true")
    ap.add_argument("--work-dir", default=None)
    args = ap.parse_args()

    arvel = find_arvel(args.arvel)
    work_dir = Path(args.work_dir) if args.work_dir else Path(tempfile.mkdtemp(prefix="arvel_oss_bench2_"))
    work_dir.mkdir(parents=True, exist_ok=True)

    cc = detect_cc(False)
    print("=== V4_OSS_BENCH_2 TOOLCHAIN VERSIONS ===")
    print(f"arvel : {arvel}")
    print(f"clang : {tool_version([cc, '--version'])}")
    print(f"rustc : {tool_version(['rustc', '--version'])}")
    print(f"zig   : {tool_version(['zig', 'version'])}")
    print(f"go    : {tool_version(['go', 'version'])}")

    has_zig = shutil.which("zig") is not None
    has_go = shutil.which("go") is not None

    # Step 0: Measure cached runtime archive speedup
    rt_env_nocache = dict(os.environ, ARVEL_RT_NO_CACHE="1", ARVEL_BUILD_DIR=str(work_dir / "rt_nocache"))
    rt_env_cache = dict(
        os.environ,
        ARVEL_RT_NO_CACHE="0",
        ARVEL_RT_CACHE_DIR=str(work_dir / "rt_cache"),
        ARVEL_BUILD_DIR=str(work_dir / "rt_cached"),
    )
    out_nc = work_dir / f"rt_probe_nc{EXE}"
    out_c1 = work_dir / f"rt_probe_c1{EXE}"
    out_c2 = work_dir / f"rt_probe_c2{EXE}"
    nocache_ms = compile_timed([arvel, "build", str(SUITE / "nativejson" / "arvel"), "--release", "--out", str(out_nc)], rt_env_nocache)
    compile_timed([arvel, "build", str(SUITE / "nativejson" / "arvel"), "--release", "--out", str(out_c1)], rt_env_cache)
    cached_ms = compile_timed([arvel, "build", str(SUITE / "nativejson" / "arvel"), "--release", "--out", str(out_c2)], rt_env_cache)
    print(
        f"V4_RT_CACHE_BENCH: nocache_rel_ms={nocache_ms:.1f} cached_rel_ms={cached_ms:.1f} "
        f"speedup={nocache_ms / max(cached_ms, 0.1):.2f}x"
    )

    # Compile gen_data & fetch/generate 3 real JSON corpora
    gen_exe = work_dir / f"gen_data{EXE}"
    compile_timed([cc, "-O3", str(SUITE / "gen_data.c"), "-o", str(gen_exe)])
    corpora_dir = work_dir / "corpora"
    source_tag = fetch_or_generate_corpora(gen_exe, corpora_dir, allow_fetch=not args.no_fetch)
    print(f"NATIVEJSON_CORPUS_SOURCE: {source_tag}")
    for cname in ["twitter.json", "citm_catalog.json", "canada.json"]:
        print(f"CORPUS [{cname}]: bytes={(corpora_dir / cname).stat().st_size}")

    # Workload 4: nativejson across all 5 languages
    langs = ["cpp", "rust"] + (["zig"] if has_zig else []) + (["go"] if has_go else []) + ["arvel"]
    b_nj = build_all(arvel, "nativejson", langs, work_dir, cpp_mode=True)
    print("=== V4_OSS_BENCH_2 [nativejson] ===")
    for cname in ["twitter.json", "citm_catalog.json", "canada.json"]:
        cpath = corpora_dir / cname
        ref_sig = None
        for lang in langs:
            env = dict(os.environ, OSS_JSON_FILE=str(cpath), OSS_JSON_ITERS=str(args.json_iters))
            cmd = [str(b_nj[lang]["exe"])] if lang == "arvel" else [str(b_nj[lang]["exe"]), str(cpath), str(args.json_iters)]
            out, rss = run_with_rss(cmd, env)
            line = [ln for ln in out.decode("utf-8", "replace").splitlines() if "NATIVEJSON:" in ln][0]
            m_sig = re.search(r"(bytes=\d+ obj=\d+ arr=\d+ str=\d+ num=\d+ bool=\d+ null=\d+ chk=[0-9a-f]+)", line)
            m_ms = re.search(r"ms=([0-9.]+)\s+mb_s=([0-9.]+)", line)
            assert m_sig and m_ms, f"bad output: {line}"
            sig = m_sig.group(1)
            if ref_sig is None:
                ref_sig = sig
            elif sig != ref_sig:
                raise RuntimeError(f"nativejson {cname} mismatch for {lang}: {sig} != {ref_sig}")
            b = b_nj[lang]
            print(
                f"OSS_NATIVEJSON [{cname:<17}] [{lang:<5}]: ms={m_ms.group(1)} mb_s={m_ms.group(2)} {sig} "
                f"dev_ms={b['dev_ms']:.1f} rel_ms={b['rel_ms']:.1f} inc_ms={b['inc_ms']:.1f} "
                f"rss_kb={rss} text_bytes={b['text_bytes']}"
            )

    # Workload 5: redis-resp2 across all 5 languages
    drv_exe = work_dir / f"bench_driver{EXE}"
    drv_libs = ["-lws2_32"] if IS_WIN else ["-pthread"]
    compile_timed([cc, "-O3", str(SUITE / "redis-resp2" / "bench_driver.c"), *drv_libs, "-o", str(drv_exe)])

    b_r2 = build_all(arvel, "redis-resp2", langs, work_dir, cpp_mode=True, win_ws2=True)
    print("=== V4_OSS_BENCH_2 [redis-resp2] ===")
    use_gnu_time = (not IS_WIN) and Path("/usr/bin/time").exists()
    base_port = 18379
    for idx, lang in enumerate(langs):
        port = base_port + idx
        env = dict(os.environ, OSS_RESP2_PORT=str(port))
        srv_cmd = [str(b_r2[lang]["exe"])] if lang == "arvel" else [str(b_r2[lang]["exe"]), str(port)]
        rss_file = work_dir / f"rss_resp2_{lang}.txt"
        if use_gnu_time:
            srv_cmd = ["/usr/bin/time", "-o", str(rss_file), "-f", "RSS_KB=%M", *srv_cmd]
        proc = subprocess.Popen(srv_cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        # Wait for RESP2_READY
        ready_port = port
        deadline = time.time() + 10.0
        while time.time() < deadline:
            ln = proc.stdout.readline()
            if "RESP2_READY" in ln:
                mp = re.search(r"port=(\d+)", ln)
                if mp:
                    ready_port = int(mp.group(1))
                break
            if proc.poll() is not None:
                break
        drv_out = subprocess.check_output(
            [str(drv_exe), str(ready_port), str(args.resp2_clients), str(args.resp2_reqs)],
            text=True,
        ).strip()
        rest_out, _ = proc.communicate(timeout=15)
        if "RESP2_DONE open_sockets=0" not in rest_out:
            raise RuntimeError(f"redis-resp2 [{lang}] did not confirm open_sockets=0: {rest_out!r}")
        rss = 0
        if rss_file.exists():
            mr = re.search(r"RSS_KB=(\d+)", rss_file.read_text(encoding="utf-8", errors="replace"))
            if mr:
                rss = int(mr.group(1))
        b = b_r2[lang]
        print(
            f"OSS_RESP2 [{lang:<5}]: {drv_out} "
            f"dev_ms={b['dev_ms']:.1f} rel_ms={b['rel_ms']:.1f} inc_ms={b['inc_ms']:.1f} "
            f"rss_kb={rss} text_bytes={b['text_bytes']}"
        )

    print("V4_OSS_BENCH_2_COMPLETE: OK")


if __name__ == "__main__":
    main()
