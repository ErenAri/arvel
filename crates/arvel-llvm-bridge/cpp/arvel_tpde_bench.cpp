/*
 * Live Linux ELF In-Memory TPDE-LLVM vs LLVM -O0 vs LLVM -O3 Benchmark & Parity Harness
 *
 * Compiles one or more legalized ARVEL `.ll` files in memory via `arvel_bridge_compile_ir`:
 *   1. Tier-1 TPDE-LLVM (when ARVEL_ENABLE_TPDE=1, full_debug=0)
 *   2. Tier-1 LLVM -O0 FastISel (same IR, full_debug=1)
 *   3. Tier-2 LLVM -O3 (same IR)
 * Reports exact wall-clock codegen ms and TPDE-LLVM vs LLVM -O0 speedup ratio.
 */

#include "arvel_llvm_bridge.h"

#include <chrono>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <sstream>
#include <string>
#include <vector>

namespace fs = std::filesystem;

static std::string read_file(const fs::path& p) {
    std::ifstream ifs(p, std::ios::binary);
    std::ostringstream oss;
    oss << ifs.rdbuf();
    return oss.str();
}

int main(int argc, char** argv) {
    if (argc < 4) {
        std::fprintf(stderr, "Usage: %s <label> <out_dir> <file1.ll> [file2.ll ...]\n", argv[0]);
        return 2;
    }
    const std::string label = argv[1];
    const fs::path out_dir = argv[2];
    fs::create_directories(out_dir / "tpde");
    fs::create_directories(out_dir / "o0");
    fs::create_directories(out_dir / "o3");

    std::vector<std::pair<std::string, std::string>> ir_files;
    for (int i = 3; i < argc; i++) {
        fs::path p(argv[i]);
        ir_files.emplace_back(p.stem().string(), read_file(p));
    }

    auto run_tier = [&](const char* subdir, uint32_t tier, uint32_t full_debug, uint64_t& total_bytes, uint32_t& tpde_count, double& pure_cg_ms) -> double {
        total_bytes = 0;
        tpde_count = 0;
        pure_cg_ms = 0.0;
        auto t0 = std::chrono::steady_clock::now();
        for (const auto& [stem, ir] : ir_files) {
            std::string out_obj = (out_dir / subdir / (stem + ".o")).string();
            ArvelBridgeRequest req{};
            req.ir_utf8 = ir.data();
            req.ir_len = ir.size();
            req.target_triple = "x86_64-unknown-linux-gnu";
            req.out_obj_path = out_obj.c_str();
            req.tier = tier;
            req.split_dwarf = 0;
            req.full_debug = full_debug;

            ArvelBridgeResult res = arvel_bridge_compile_ir(&req);
            if (res.status != 0) {
                std::fprintf(stderr, "[%s/%s] compile failed for %s: %s\n",
                             label.c_str(), subdir, stem.c_str(), res.error_msg);
                std::exit(1);
            }
            total_bytes += res.obj_bytes;
            tpde_count += res.used_tpde;
            pure_cg_ms += res.codegen_only_ms;
        }
        auto t1 = std::chrono::steady_clock::now();
        return std::chrono::duration<double, std::milli>(t1 - t0).count();
    };

    uint64_t tpde_bytes = 0, o0_bytes = 0, o3_bytes = 0;
    uint32_t tpde_used = 0, o0_used = 0, o3_used = 0;
    double tpde_pure_ms = 0.0, o0_pure_ms = 0.0, o3_pure_ms = 0.0;

    // Warmup 1st file to eliminate one-time LLVM TargetRegistry initialization jitter
    {
        std::string tmp_obj = (out_dir / "warmup.o").string();
        ArvelBridgeRequest req{};
        req.ir_utf8 = ir_files[0].second.data();
        req.ir_len = ir_files[0].second.size();
        req.target_triple = "x86_64-unknown-linux-gnu";
        req.out_obj_path = tmp_obj.c_str();
        req.tier = ARVEL_BRIDGE_TIER1_TPDE_OR_FASTISEL;
        req.full_debug = 0;
        (void)arvel_bridge_compile_ir(&req);
    }

    double tpde_ms = run_tier("tpde", ARVEL_BRIDGE_TIER1_TPDE_OR_FASTISEL, 0, tpde_bytes, tpde_used, tpde_pure_ms);
    double o0_ms   = run_tier("o0",   ARVEL_BRIDGE_TIER1_TPDE_OR_FASTISEL, 1, o0_bytes,   o0_used,   o0_pure_ms);
    double o3_ms   = run_tier("o3",   ARVEL_BRIDGE_TIER2_LLVM_O3,          0, o3_bytes,   o3_used,   o3_pure_ms);

    double speedup_e2e  = (tpde_ms > 0.0) ? (o0_ms / tpde_ms) : 0.0;
    double speedup_pure = (tpde_pure_ms > 0.0) ? (o0_pure_ms / tpde_pure_ms) : 0.0;
    std::printf(
        "TPDE_BENCH [%s]: modules=%zu tpde_used=%u/%zu pure_tpde_ms=%.2f pure_o0_ms=%.2f pure_o3_ms=%.2f pure_speedup_vs_o0=%.2fx e2e_tpde_ms=%.2f e2e_o0_ms=%.2f e2e_speedup=%.2fx tpde_bytes=%llu o0_bytes=%llu o3_bytes=%llu\n",
        label.c_str(),
        ir_files.size(),
        tpde_used,
        ir_files.size(),
        tpde_pure_ms,
        o0_pure_ms,
        o3_pure_ms,
        speedup_pure,
        tpde_ms,
        o0_ms,
        speedup_e2e,
        (unsigned long long)tpde_bytes,
        (unsigned long long)o0_bytes,
        (unsigned long long)o3_bytes);

    // Also verify direct flat-POD CanonIrView* -> llvm::IRBuilder -> TPDE-LLVM path!
    if (label == "100K_LOC") {
        ArvelCanonInstPod insts[5] = {
            {0, ARVEL_COP_PARAM, 0, 0, 0},
            {1, ARVEL_COP_PARAM, 1, 0, 0},
            {2, ARVEL_COP_MUL_WRAP, 0, 1, 0},
            {3, ARVEL_COP_ADD_WRAP, 2, 0, 0},
            {4, ARVEL_COP_RET_I64, 3, 0, 0},
        };
        ArvelCanonFnPod fn_pod = {"canon_irbuilder_smoke", 2, 5, insts};
        ArvelCanonModuleView view = {"canon_view_mod", 1, &fn_pod};
        std::string out_obj = (out_dir / "canon_view.o").string();
        ArvelBridgeRequest req{};
        req.target_triple = "x86_64-unknown-linux-gnu";
        req.out_obj_path = out_obj.c_str();
        req.tier = ARVEL_BRIDGE_TIER1_TPDE_OR_FASTISEL;
        ArvelBridgeResult r = arvel_bridge_compile_canon_view(&view, &req);
        if (r.status != 0 || r.used_tpde != 1) {
            std::fprintf(stderr, "CanonIrView -> IRBuilder -> TPDE failed: %s\n", r.error_msg);
            return 1;
        }
        std::printf("CANON_VIEW_IRBUILDER_TPDE: ok used_tpde=%u obj_bytes=%llu pure_cg_ms=%.3f\n",
                    r.used_tpde, (unsigned long long)r.obj_bytes, r.codegen_only_ms);
    }
    return 0;
}
