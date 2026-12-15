/*
 * ARVEL C++20 In-Memory LLVM / TPDE-LLVM Bridge (Flat-POD C ABI)
 *
 * Consumes ONE single legalized LLVM IR text buffer in-memory (`llvm::Module&`),
 * eliminating bitcode serialization overhead and dual-IR divergence (INV-10, INV-11, P-12):
 *   - Linux x86-64/AArch64 ELF Tier-1: TPDE-LLVM (`ARVEL_ENABLE_TPDE`)
 *   - Tier-2 Release: LLVM -O2/-O3 + ThinLTO (`llvm::PassBuilder`)
 *   - Windows (COFF/PDB) / macOS (Mach-O) / full `-g` Tier-1 fallback: LLVM -O0 FastISel
 */

#ifndef ARVEL_LLVM_BRIDGE_H
#define ARVEL_LLVM_BRIDGE_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum ArvelBridgeTier {
    ARVEL_BRIDGE_TIER1_TPDE_OR_FASTISEL = 1,
    ARVEL_BRIDGE_TIER2_LLVM_O2          = 2,
    ARVEL_BRIDGE_TIER2_LLVM_O3          = 3
} ArvelBridgeTier;

typedef struct ArvelBridgeRequest {
    const char* ir_utf8;
    size_t      ir_len;
    const char* target_triple;
    const char* out_obj_path;
    uint32_t    tier;          /* ArvelBridgeTier */
    uint32_t    split_dwarf;   /* 1 = emit .dwo on ELF */
    uint32_t    full_debug;    /* 1 = force LLVM FastISel fallback for full DWARF/PDB */
    uint32_t    _reserved;
} ArvelBridgeRequest;

typedef struct ArvelBridgeResult {
    int32_t     status;        /* 0 = OK, non-zero = error */
    uint32_t    used_tpde;     /* 1 = compiled by TPDE-LLVM, 0 = LLVM TargetMachine */
    uint64_t    obj_bytes;
    char        error_msg[256];
} ArvelBridgeResult;

ArvelBridgeResult arvel_bridge_compile_ir(const ArvelBridgeRequest* req);

#ifdef __cplusplus
}
#endif

#endif /* ARVEL_LLVM_BRIDGE_H */
