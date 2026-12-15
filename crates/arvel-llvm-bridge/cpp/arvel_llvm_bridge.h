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
    double      codegen_only_ms; /* Pure in-memory codegen time excluding .ll text parse */
    char        error_msg[256];
} ArvelBridgeResult;

/* Flat-POD CanonIrView for direct in-memory llvm::IRBuilder construction (Spec 04 Sec 3.1) */
typedef enum ArvelCanonOpTag {
    ARVEL_COP_CONST_I64 = 1,
    ARVEL_COP_PARAM     = 2,
    ARVEL_COP_ADD_WRAP  = 3,
    ARVEL_COP_SUB_WRAP  = 4,
    ARVEL_COP_MUL_WRAP  = 5,
    ARVEL_COP_XOR       = 6,
    ARVEL_COP_RET_I64   = 7
} ArvelCanonOpTag;

typedef struct ArvelCanonInstPod {
    uint32_t id;
    uint32_t op;
    uint32_t lhs;
    uint32_t rhs;
    int64_t  imm;
} ArvelCanonInstPod;

typedef struct ArvelCanonFnPod {
    const char*              name;
    uint32_t                 param_count;
    uint32_t                 inst_count;
    const ArvelCanonInstPod* insts;
} ArvelCanonFnPod;

typedef struct ArvelCanonModuleView {
    const char*            name;
    uint32_t               fn_count;
    const ArvelCanonFnPod* fns;
} ArvelCanonModuleView;

ArvelBridgeResult arvel_bridge_compile_ir(const ArvelBridgeRequest* req);
ArvelBridgeResult arvel_bridge_compile_canon_view(const ArvelCanonModuleView* view,
                                                  const ArvelBridgeRequest* req);

#ifdef __cplusplus
}
#endif

#endif /* ARVEL_LLVM_BRIDGE_H */
