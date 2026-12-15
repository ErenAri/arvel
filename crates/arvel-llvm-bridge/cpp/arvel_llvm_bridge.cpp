/*
 * ARVEL C++20 In-Memory LLVM / TPDE-LLVM Bridge Implementation
 */

#include "arvel_llvm_bridge.h"

#include <chrono>
#include <cstring>
#include <fstream>
#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

#include "llvm/ADT/StringRef.h"
#include "llvm/AsmParser/Parser.h"
#include "llvm/IR/IRBuilder.h"
#include "llvm/IR/LLVMContext.h"
#include "llvm/IR/LegacyPassManager.h"
#include "llvm/IR/Module.h"
#include "llvm/MC/TargetRegistry.h"
#include "llvm/Passes/PassBuilder.h"
#include "llvm/Support/FileSystem.h"
#include "llvm/Support/MemoryBuffer.h"
#include "llvm/Support/SourceMgr.h"
#include "llvm/Support/TargetSelect.h"
#include "llvm/Support/raw_ostream.h"
#include "llvm/Target/TargetMachine.h"
#include "llvm/Target/TargetOptions.h"
#include "llvm/TargetParser/Triple.h"

#ifdef ARVEL_ENABLE_TPDE
#include "tpde-llvm/LLVMCompiler.hpp"
#endif

static void set_err(ArvelBridgeResult& res, const std::string& msg) {
    res.status = 1;
    std::strncpy(res.error_msg, msg.c_str(), sizeof(res.error_msg) - 1);
    res.error_msg[sizeof(res.error_msg) - 1] = '\0';
}

static ArvelBridgeResult compile_in_memory_module(llvm::Module& mod, const ArvelBridgeRequest* req) {
    ArvelBridgeResult res{};
    std::string triple_str = (req->target_triple && req->target_triple[0] != '\0')
        ? std::string(req->target_triple)
#if LLVM_VERSION_MAJOR >= 21
        : mod.getTargetTriple().str();
#else
        : mod.getTargetTriple();
#endif
    llvm::Triple triple(triple_str);

    auto t_cg0 = std::chrono::steady_clock::now();

#ifdef ARVEL_ENABLE_TPDE
    // Tier-1 Linux ELF x86-64/AArch64 fast-path: compile in-memory llvm::Module& directly via TPDE-LLVM!
    const bool eligible_for_tpde =
        req->tier == ARVEL_BRIDGE_TIER1_TPDE_OR_FASTISEL &&
        req->full_debug == 0 &&
        triple.isOSBinFormatELF() &&
        (triple.getArch() == llvm::Triple::x86_64 || triple.getArch() == llvm::Triple::aarch64);

    if (eligible_for_tpde) {
        auto compiler = tpde_llvm::LLVMCompiler::create(triple);
        if (compiler) {
            std::vector<uint8_t> elf_bytes;
            if (compiler->compile_to_elf(mod, elf_bytes)) {
                auto t_cg1 = std::chrono::steady_clock::now();
                res.codegen_only_ms = std::chrono::duration<double, std::milli>(t_cg1 - t_cg0).count();
                std::ofstream out(req->out_obj_path, std::ios::binary);
                out.write(reinterpret_cast<const char*>(elf_bytes.data()),
                          static_cast<std::streamsize>(elf_bytes.size()));
                res.status = 0;
                res.used_tpde = 1;
                res.obj_bytes = static_cast<uint64_t>(elf_bytes.size());
                return res;
            }
        }
    }
#endif

    // Tier-2 Release (-O2/-O3) OR Windows/macOS/full-debug Tier-1 LLVM FastISel fallback (INV-11)
    std::string lookup_err;
#if LLVM_VERSION_MAJOR >= 21
    const llvm::Target* target = llvm::TargetRegistry::lookupTarget(triple, lookup_err);
#else
    const llvm::Target* target = llvm::TargetRegistry::lookupTarget(triple_str, lookup_err);
#endif
    if (!target) {
        set_err(res, "TargetRegistry lookup failed: " + lookup_err);
        return res;
    }

    llvm::TargetOptions opts;
    opts.AllowFPOpFusion = llvm::FPOpFusion::Strict; // Strict IEEE-754 (INV-10)
    opts.EnableFastISel = (req->tier == ARVEL_BRIDGE_TIER1_TPDE_OR_FASTISEL);

    auto cg_opt = (req->tier == ARVEL_BRIDGE_TIER1_TPDE_OR_FASTISEL)
        ? llvm::CodeGenOptLevel::None
        : (req->tier == ARVEL_BRIDGE_TIER2_LLVM_O3 ? llvm::CodeGenOptLevel::Aggressive
                                                   : llvm::CodeGenOptLevel::Default);

    std::unique_ptr<llvm::TargetMachine> tm(
#if LLVM_VERSION_MAJOR >= 21
        target->createTargetMachine(triple, "generic", "", opts, llvm::Reloc::PIC_, std::nullopt, cg_opt));
#else
        target->createTargetMachine(triple_str, "generic", "", opts, llvm::Reloc::PIC_, std::nullopt, cg_opt));
#endif
    if (!tm) {
        set_err(res, "createTargetMachine returned null");
        return res;
    }

    mod.setDataLayout(tm->createDataLayout());

    if (req->tier == ARVEL_BRIDGE_TIER2_LLVM_O2 || req->tier == ARVEL_BRIDGE_TIER2_LLVM_O3) {
        llvm::LoopAnalysisManager lam;
        llvm::FunctionAnalysisManager fam;
        llvm::CGSCCAnalysisManager cgam;
        llvm::ModuleAnalysisManager mam;
        llvm::PassBuilder pb(tm.get());
        pb.registerModuleAnalyses(mam);
        pb.registerCGSCCAnalyses(cgam);
        pb.registerFunctionAnalyses(fam);
        pb.registerLoopAnalyses(lam);
        pb.crossRegisterProxies(lam, fam, cgam, mam);

        auto opt_lvl = (req->tier == ARVEL_BRIDGE_TIER2_LLVM_O3)
            ? llvm::OptimizationLevel::O3
            : llvm::OptimizationLevel::O2;
        llvm::ModulePassManager mpm = pb.buildPerModuleDefaultPipeline(opt_lvl);
        mpm.run(mod, mam);
    }

    llvm::SmallVector<char, 0> obj_buf;
    llvm::raw_svector_ostream dest_mem(obj_buf);
    llvm::legacy::PassManager emit_pm;
    if (tm->addPassesToEmitFile(emit_pm, dest_mem, nullptr, llvm::CodeGenFileType::ObjectFile)) {
        set_err(res, "TargetMachine cannot emit object file");
        return res;
    }
    emit_pm.run(mod);
    auto t_cg1 = std::chrono::steady_clock::now();
    res.codegen_only_ms = std::chrono::duration<double, std::milli>(t_cg1 - t_cg0).count();

    std::ofstream out(req->out_obj_path, std::ios::binary);
    if (!out) {
        set_err(res, "cannot open output object file");
        return res;
    }
    out.write(obj_buf.data(), static_cast<std::streamsize>(obj_buf.size()));
    res.status = 0;
    res.used_tpde = 0;
    res.obj_bytes = static_cast<uint64_t>(obj_buf.size());
    return res;
}

extern "C" ArvelBridgeResult arvel_bridge_compile_ir(const ArvelBridgeRequest* req) {
    ArvelBridgeResult res{};
    if (!req || !req->ir_utf8 || !req->out_obj_path) {
        set_err(res, "null request or output path");
        return res;
    }

    static bool targets_initialized = []() {
        llvm::InitializeNativeTarget();
        llvm::InitializeNativeTargetAsmPrinter();
        llvm::InitializeNativeTargetAsmParser();
        return true;
    }();
    (void)targets_initialized;

    llvm::LLVMContext ctx;
    llvm::SMDiagnostic sm_diag;
    auto mem_buf = llvm::MemoryBuffer::getMemBuffer(
        llvm::StringRef(req->ir_utf8, req->ir_len), "arvel_cgu.ll", false);
    std::unique_ptr<llvm::Module> mod = llvm::parseAssembly(*mem_buf, sm_diag, ctx);
    if (!mod) {
        set_err(res, "LLVM IR parse error: " + sm_diag.getMessage().str());
        return res;
    }

    return compile_in_memory_module(*mod, req);
}

extern "C" ArvelBridgeResult arvel_bridge_compile_canon_view(const ArvelCanonModuleView* view,
                                                             const ArvelBridgeRequest* req) {
    ArvelBridgeResult res{};
    if (!view || !req || !req->out_obj_path) {
        set_err(res, "null view or request");
        return res;
    }

    static bool targets_initialized = []() {
        llvm::InitializeNativeTarget();
        llvm::InitializeNativeTargetAsmPrinter();
        llvm::InitializeNativeTargetAsmParser();
        return true;
    }();
    (void)targets_initialized;

    llvm::LLVMContext ctx;
    llvm::Module mod(view->name ? view->name : "arvel_canon_mod", ctx);
    if (req->target_triple && req->target_triple[0] != '\0') {
#if LLVM_VERSION_MAJOR >= 21
        mod.setTargetTriple(llvm::Triple(req->target_triple));
#else
        mod.setTargetTriple(req->target_triple);
#endif
    }

    llvm::IRBuilder<> builder(ctx);
    llvm::Type* i64_ty = llvm::Type::getInt64Ty(ctx);

    for (uint32_t fi = 0; fi < view->fn_count; fi++) {
        const ArvelCanonFnPod& fpod = view->fns[fi];
        std::vector<llvm::Type*> ptys(fpod.param_count, i64_ty);
        llvm::FunctionType* fty = llvm::FunctionType::get(i64_ty, ptys, false);
        llvm::Function* fn = llvm::Function::Create(
            fty, llvm::Function::ExternalLinkage, fpod.name ? fpod.name : "fn", mod);
        llvm::BasicBlock* entry = llvm::BasicBlock::Create(ctx, "entry", fn);
        builder.SetInsertPoint(entry);

        std::unordered_map<uint32_t, llvm::Value*> vals;
        for (uint32_t ii = 0; ii < fpod.inst_count; ii++) {
            const ArvelCanonInstPod& inst = fpod.insts[ii];
            switch (inst.op) {
                case ARVEL_COP_CONST_I64:
                    vals[inst.id] = llvm::ConstantInt::get(i64_ty, static_cast<uint64_t>(inst.imm), true);
                    break;
                case ARVEL_COP_PARAM:
                    vals[inst.id] = fn->getArg(inst.lhs);
                    break;
                case ARVEL_COP_ADD_WRAP:
                    vals[inst.id] = builder.CreateAdd(vals[inst.lhs], vals[inst.rhs]);
                    break;
                case ARVEL_COP_SUB_WRAP:
                    vals[inst.id] = builder.CreateSub(vals[inst.lhs], vals[inst.rhs]);
                    break;
                case ARVEL_COP_MUL_WRAP:
                    vals[inst.id] = builder.CreateMul(vals[inst.lhs], vals[inst.rhs]);
                    break;
                case ARVEL_COP_XOR:
                    vals[inst.id] = builder.CreateXor(vals[inst.lhs], vals[inst.rhs]);
                    break;
                case ARVEL_COP_RET_I64:
                    builder.CreateRet(vals[inst.lhs]);
                    break;
                default:
                    break;
            }
        }
    }

    return compile_in_memory_module(mod, req);
}
