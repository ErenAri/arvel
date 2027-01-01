//! Deterministic Structure-Aware Differential Fuzzer (Spec 04 Gate #2, V0.5 Step 4).
//!
//! Generates >= 1,000 valid, non-trivial ARVEL `.arvel.api` + `.arvel.impl` programs
//! exercising wrapping/saturating/checked arithmetic, masked shifts, strict IEEE-754 FMA/NaN,
//! `match`, loops with `break`/`continue`, `Arena[T]` + `freeze` + `PinnedHandle`,
//! `@specialize` generics, and deterministic runtime traps (`101`/`102`/`103`).
//!
//! Compiles and executes EVERY program through the full source-to-binary pipeline under BOTH
//! Tier-1 (Dev) and Tier-2 (Release `-O3`) and asserts 0 divergences.

use arvel_abi::{CanonBlock, CanonFn, CanonInst, CanonModule, CanonOp, CanonTy, lower_air_to_canon};
use arvel_air::lower_fn_body_to_air;
use arvel_base::{FileId, NodeId};
use arvel_link::{LinkProfile, LinkRequest, host_linker};
use arvel_llvm_bridge::{
    CodegenConfig, CodegenTier, compile_canon_module_to_obj, compile_runtime_obj,
};
use arvel_query::Durability;
use arvel_sema::{SourceInput, Workspace};
use arvel_syntax::{Ast, FileKind, NodeTag};
use rayon::prelude::*;
use std::env;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, max: u64) -> u64 {
        self.next() % max
    }

    fn i64_small(&mut self) -> i64 {
        (self.range(2001) as i64) - 1000
    }
}

fn find_runtime_c() -> PathBuf {
    for cand in [
        PathBuf::from("runtime/arvel_rt.c"),
        PathBuf::from("../../runtime/arvel_rt.c"),
    ] {
        if cand.exists() {
            return cand;
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("runtime/arvel_rt.c")
}

/// Generate a valid, non-trivial ARVEL module `(api_src, impl_src)` with entry `fuzz_prog_{id}() -> i64`.
fn gen_program(id: usize, rng: &mut Rng) -> (String, String) {
    let mut api = String::with_capacity(512);
    let mut imp = String::with_capacity(2048);

    writeln!(api, "api module fuzz::p_{id};").unwrap();
    writeln!(
        api,
        "@specialize\npub fn spec_mix_{id}[T](let a: i64, let b: i64) -> i64 {{\n    ((a *% 3 +% b) ^ (a >> 2))\n}}"
    )
    .unwrap();
    writeln!(api, "pub fn fuzz_prog_{id}() -> i64;").unwrap();

    writeln!(imp, "impl module fuzz::p_{id};").unwrap();
    writeln!(imp, "fn fuzz_prog_{id}() -> i64 {{").unwrap();

    let init_a = rng.i64_small();
    let init_b = rng.i64_small();
    writeln!(imp, "    var a: i64 = {init_a};").unwrap();
    writeln!(imp, "    var b: i64 = {init_b};").unwrap();
    writeln!(imp, "    var acc: i64 = {};", rng.i64_small()).unwrap();

    // 1. Random wrapping, saturating, checked (bounded), bitwise, and masked shift ops
    let num_ops = 4 + rng.range(5);
    for _ in 0..num_ops {
        let k = rng.i64_small();
        match rng.range(9) {
            0 => writeln!(imp, "    acc = acc +% (a *% {k});").unwrap(),
            1 => writeln!(imp, "    acc = acc -% (b +% {k});").unwrap(),
            2 => writeln!(imp, "    acc = (acc +| {k}) -| (a & 255);").unwrap(),
            3 => writeln!(imp, "    acc = ((acc & 65535) *| 3) ^ (b << {});", rng.range(12)).unwrap(),
            4 => {
                let d = (rng.range(97) as i64) + 1;
                writeln!(imp, "    acc = acc +% ((a & 16383) / {d}) +% ((b & 16383) % {d});").unwrap();
            }
            5 => writeln!(imp, "    acc = spec_mix_{id}(let acc, let b);").unwrap(),
            6 => {
                // Strict IEEE-754 FMA + canonical NaN
                let f1 = 0x3ff0_0000_0000_0000_i64 + (rng.range(1000) as i64);
                let f2 = 0x4000_0000_0000_0000_i64 + (rng.range(1000) as i64);
                let f3 = if rng.range(4) == 0 { 0i64 } else { 0x3ff8_0000_0000_0000_i64 };
                writeln!(imp, "    let fma_r = rt_fma_bits(let {f1}, let {f2}, let {f3});").unwrap();
                writeln!(imp, "    let nan_r = rt_fdiv_bits(let 0, let 0);").unwrap();
                writeln!(imp, "    acc = acc ^ fma_r ^ nan_r;").unwrap();
            }
            7 => {
                // `match` expression on bounded selector
                let sel_mod = 4;
                writeln!(imp, "    let sel = (acc & 3);").unwrap();
                writeln!(
                    imp,
                    "    let mv = match sel {{\n        0 => a +% {k},\n        1 => b -% {k},\n        2 => (a ^ b) +% {sel_mod},\n        _ => acc >> 1,\n    }};"
                )
                .unwrap();
                writeln!(imp, "    acc = acc +% mv;").unwrap();
            }
            _ => {
                // `while` loop with `continue` / `break`
                let limit = 3 + rng.range(8);
                writeln!(imp, "    var i: i64 = 0;").unwrap();
                writeln!(imp, "    while i < {limit} {{").unwrap();
                writeln!(imp, "        i = i + 1;").unwrap();
                writeln!(imp, "        if i == 2 {{ continue; }}").unwrap();
                writeln!(imp, "        acc = (acc *% 5 +% i) ^ (acc >> 3);").unwrap();
                writeln!(imp, "        if i == 7 {{ break; }}").unwrap();
                writeln!(imp, "    }}").unwrap();
            }
        }
        // Keep `a` and `b` evolving
        writeln!(imp, "    a = a +% 17; b = b ^ (acc & 1023);").unwrap();
    }

    // 2. Generational Arena + freeze + PinnedHandle exercise on 50% of programs
    if rng.range(2) == 0 {
        let v1 = rng.i64_small();
        let v2 = rng.i64_small();
        writeln!(imp, "    let ar = rt_arena_new(let 32, let 8, let 5);").unwrap();
        writeln!(imp, "    let h1 = rt_arena_insert4(let ar, let {v1}, let acc, let 0, let 0);").unwrap();
        writeln!(imp, "    let h2 = rt_arena_insert4(let ar, let {v2}, let a, let 0, let 0);").unwrap();
        writeln!(imp, "    rt_arena_remove(let ar, let h1);").unwrap();
        writeln!(imp, "    let alive1 = rt_arena_contains(let ar, let h1);").unwrap();
        writeln!(imp, "    freeze (ar as ro_ar) {{").unwrap();
        writeln!(imp, "        let p2 = rt_arena_pin(let ro_ar, let h2);").unwrap();
        writeln!(imp, "        if p2 >= 0 {{").unwrap();
        writeln!(imp, "            acc = acc +% rt_arena_get_pinned(let ro_ar, let p2, let 0) +% alive1;").unwrap();
        writeln!(imp, "        }}").unwrap();
        writeln!(imp, "    }}").unwrap();
        writeln!(imp, "    rt_arena_drop(let ar);").unwrap();
    }

    writeln!(imp, "    acc\n}}").unwrap();
    (api, imp)
}

/// Cycle through arithmetic, stale generation, pin and access-width traps.
fn gen_trap_program(id: usize, kind: usize) -> (String, String, i32) {
    let api = format!("api module fuzz_trap::t_{id};\npub fn main() -> i64;\n");
    if kind % 12 >= 3 {
        let width = [8, 9, 15, 16, 23, 31, 32][(id / 12 + kind) % 7];
        let end = width / 8;
        let op = match kind % 12 {
            3 => "rt_arena_get_pinned(let ar, let -1, let 0)".to_owned(),
            4 => "rt_arena_get_pinned_ptr(let ar, let 4294967296)".to_owned(),
            5 => "rt_arena_remove(let ar, let h); rt_arena_get_pinned(let ar, let pin, let 0)".to_owned(),
            6 => format!("rt_arena_get_pinned(let ar, let pin, let {end})"),
            7 => format!("rt_arena_get(let ar, let h, let {end})"),
            8 => "rt_arena_set(let ar, let h, let 4294967296, let 0)".to_owned(),
            9 => "rt_arena_get(let ar, let h, let -1)".to_owned(),
            10 => "rt_arena_remove(let ar, let h); rt_arena_insert4(let ar, let 7, let 0, let 0, let 0); rt_arena_get(let ar, let h, let 0)".to_owned(),
            _ => "rt_arena_set(let ar, let h, let -1, let 0)".to_owned(),
        };
        let imp = format!("impl module fuzz_trap::t_{id};
fn main() -> i64 {{
    let ar = rt_arena_new(let {width}, let 2, let 1);
    rt_arena_insert4(let ar, let 1, let 0, let 0, let 0);
    let h = rt_arena_insert4(let ar, let 42, let 0, let 0, let 0);
    let pin = rt_arena_pin(let ar, let h);
    {op}
}}\n");
        return (api, imp, 103);
    }
    let (body, expected_exit) = match kind % 12 {
        0 => (
            "    var x: i64 = 9223372036854775807;\n    var y: i64 = 1;\n    x + y\n",
            101,
        ),
        1 => ("    var x: i64 = 12345;\n    var z: i64 = 0;\n    x / z\n", 102),
        _ => (
            "    let ar = rt_arena_new(let 32, let 4, let 9);\n    let h = rt_arena_insert4(let ar, let 42, let 0, let 0, let 0);\n    rt_arena_remove(let ar, let h);\n    rt_arena_get(let ar, let h, let 0)\n",
            103,
        ),
    };
    let imp = format!("impl module fuzz_trap::t_{id};\nfn main() -> i64 {{\n{body}}}\n");
    (api, imp, expected_exit)
}

fn top_items(ast: &Ast) -> Vec<NodeId> {
    if !ast.root.is_valid() {
        return Vec::new();
    }
    let ms = ast.lhs[ast.root.index()] as usize;
    if ms + 5 > ast.extra_data.len() {
        return Vec::new();
    }
    ast.extra_slice(ast.extra_data[ms + 3], ast.extra_data[ms + 4])
        .iter()
        .map(|&n| NodeId::new(n))
        .collect()
}

fn lower_sources_to_canon(batch_name: &str, pairs: &[(String, String)], main_call_ids: &[usize]) -> Result<CanonModule, String> {
    let mut ws = Workspace::new();
    let mut functions = Vec::new();
    let mut fid_ctr = 0u32;

    for (api_src, imp_src) in pairs {
        let afid = FileId::new(fid_ctr);
        fid_ctr += 1;
        let ifid = FileId::new(fid_ctr);
        fid_ctr += 1;
        ws.set_file(SourceInput {
            file: afid,
            package: "fuzz".into(),
            path: format!("f_{afid:?}.arvel.api"),
            kind: FileKind::Api,
            durability: Durability::Medium,
            text: api_src.clone(),
        });
        ws.set_file(SourceInput {
            file: ifid,
            package: "fuzz".into(),
            path: format!("f_{ifid:?}.arvel.impl"),
            kind: FileKind::Impl,
            durability: Durability::Low,
            text: imp_src.clone(),
        });
    }

    let rep = ws.check();
    if rep.diags.has_errors() {
        return Err(format!("sema errors in {batch_name}: {:?}", rep.diags.items()));
    }

    for (idx, (api_src, imp_src)) in pairs.iter().enumerate() {
        for (src, foff) in [(api_src, 0u32), (imp_src, 1u32)] {
            let parsed = arvel_syntax::parse_file(FileId::new((idx as u32) * 2 + foff), src);
            let ast = &parsed.ast;
            for nid in top_items(ast) {
                if ast.tags[nid.index()] == NodeTag::FnDecl {
                    let ms = ast.lhs[nid.index()] as usize;
                    let sig = NodeId::new(ast.extra_data[ms + 3]);
                    let body = NodeId::new(ast.extra_data[ms + 4]);
                    if !body.is_valid() {
                        continue;
                    }
                    let fname = ast.token_slice(src, ast.main_tokens[nid.index()]).to_owned();
                    let sms = ast.lhs[sig.index()] as usize;
                    let argc = ast.extra_data[sms + 4] as usize;
                    let air = lower_fn_body_to_air(ast, src, &fname, sig, body);
                    let params = (0..argc).map(|i| (format!("p{i}"), CanonTy::I64)).collect();
                    let mut cfn = lower_air_to_canon(&air, params, CanonTy::I64);
                    if fname == "main" {
                        cfn.name = "arvel_user_main".into();
                    }
                    functions.push(cfn);
                }
            }
        }
    }

    // Build C `main()` calling every `fuzz_prog_{id}` and printing its 64-bit hex output!
    let mut main_insts = Vec::new();
    let mut next_v = 0u32;
    if main_call_ids.is_empty() {
        // Trap test: calls `arvel_user_main`
        let r = next_v;
        next_v += 1;
        main_insts.push(CanonInst {
            id: r,
            ty: CanonTy::I64,
            op: CanonOp::Call { callee: "arvel_user_main".into(), args: vec![] },
        });
    } else {
        for &pid in main_call_ids {
            let r = next_v;
            next_v += 1;
            main_insts.push(CanonInst {
                id: r,
                ty: CanonTy::I64,
                op: CanonOp::Call { callee: format!("fuzz_prog_{pid}"), args: vec![] },
            });
            let p = next_v;
            next_v += 1;
            main_insts.push(CanonInst {
                id: p,
                ty: CanonTy::Void,
                op: CanonOp::Call { callee: "arvel_print_u64_hex".into(), args: vec![r] },
            });
        }
    }
    let zero = next_v;
    next_v += 1;
    main_insts.push(CanonInst { id: zero, ty: CanonTy::I32, op: CanonOp::ConstI64(0) });
    main_insts.push(CanonInst { id: next_v, ty: CanonTy::Void, op: CanonOp::Ret { val: Some(zero) } });
    functions.push(CanonFn {
        name: "main".into(),
        params: vec![],
        ret_ty: CanonTy::I32,
        blocks: vec![CanonBlock { id: 0, insts: main_insts }],
        is_exported: true,
    });

    Ok(CanonModule {
        name: batch_name.to_owned(),
        functions,
        extern_decls: vec![],
    })
}

fn compile_and_run(
    name: &str,
    cmod: &CanonModule,
    tier: CodegenTier,
    rt_obj: &Path,
    out_dir: &Path,
) -> Result<(i32, String, String), String> {
    let cfg = match tier {
        CodegenTier::Tier1Dev => CodegenConfig::dev(),
        CodegenTier::Tier2Release => CodegenConfig::release(),
    };
    let cg = compile_canon_module_to_obj(cmod, out_dir, &cfg)?;
    let ext = if cfg!(target_os = "windows") { "exe" } else { "out" };
    let exe = out_dir.join(format!("{name}.{ext}"));
    host_linker().link(&LinkRequest {
        objects: vec![cg.obj_path, rt_obj.to_path_buf()],
        output_exe: exe.clone(),
        profile: if tier == CodegenTier::Tier2Release {
            LinkProfile::Release
        } else {
            LinkProfile::Dev
        },
        split_dwarf: false,
        dynamic_components: vec![],
        kind: arvel_link::LinkKind::Executable,
        exported_symbols: vec![],
    })?;
    let out = Command::new(&exe)
        .output()
        .map_err(|e| format!("exec failed: {e}"))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        String::from_utf8_lossy(&out.stderr).trim().to_owned(),
    ))
}

fn save_inputs(dir: &std::path::Path, pairs: &[(String, String)]) -> std::io::Result<()> {
    std::fs::create_dir(dir)?;
    for (index, (api, imp)) in pairs.iter().enumerate() {
        std::fs::write(dir.join(format!("case{index}.arvel.api")), api)?;
        std::fs::write(dir.join(format!("case{index}.arvel.impl")), imp)?;
    }
    Ok(())
}

#[test]
fn failing_sources_round_trip_without_overwriting() {
    let dir = env::temp_dir().join(format!("arvel-fuzz-input-test-{}", std::process::id()));
    let (api, imp, _) = gen_trap_program(6, 6);
    let inputs = [(api, imp)];
    save_inputs(&dir, &inputs).unwrap();
    assert!(save_inputs(&dir, &[]).is_err());
    assert_eq!(std::fs::read_to_string(dir.join("case0.arvel.api")).unwrap(), inputs[0].0);
    assert_eq!(std::fs::read_to_string(dir.join("case0.arvel.impl")).unwrap(), inputs[0].1);
    std::fs::remove_dir_all(dir).unwrap();
}

fn preserve_failure(name: &str, seed: u64, pairs: &[(String, String)]) {
    let root = env::var_os("ARVEL_FUZZ_FAILURES").map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join("arvel_fuzz_failures"));
    let dir = root.join(format!("{seed}-{name}-{}", std::process::id()));
    match std::fs::create_dir_all(root).and_then(|_| save_inputs(&dir, pairs)) {
        Ok(()) => eprintln!("saved failing inputs in {}", dir.display()),
        Err(e) => eprintln!("cannot save failing inputs in {}: {e}", dir.display()),
    }
}

// Keep the original inputs and replay smaller batches only on runtime failure.
// Retry from the start after each deletion, since inputs can interact.
fn reduce_batch(count: usize, mut reproduces: impl FnMut(&[usize]) -> bool) -> Vec<usize> {
    let mut kept: Vec<_> = (0..count).collect();
    let mut i = 0;
    while kept.len() > 1 && i < kept.len() {
        let mut trial = kept.clone();
        trial.remove(i);
        if reproduces(&trial) {
            kept = trial;
            i = 0;
        } else {
            i += 1;
        }
    }
    kept
}

#[test]
fn reduction_keeps_interacting_inputs_and_does_not_invent_a_reproducer() {
    assert_eq!(reduce_batch(7, |ids| ids.contains(&1) && ids.contains(&5)), [1, 5]);
    assert_eq!(reduce_batch(3, |_| false), [0, 1, 2]);
    assert_eq!(reduce_batch(4, |ids| ids.contains(&0)), [0]);
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut count: usize = 1000;
    let mut trap_count: usize = 30;
    let mut seed: u64 = 0xA8CE_1050_2026_0001;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--count" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    count = v.parse().unwrap_or(1000);
                }
            }
            "--traps" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    trap_count = v.parse().unwrap_or(30);
                }
            }
            "--seed" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    seed = v.parse().unwrap_or(seed);
                }
            }
            _ => {}
        }
        i += 1;
    }

    let t0 = Instant::now();
    let work_dir = env::temp_dir().join(format!("arvel_diff_fuzz_{}_{}", std::process::id(), seed));
    std::fs::create_dir(&work_dir).expect("create isolated differential workspace");

    let rt_c = find_runtime_c();
    let rt_ext = if cfg!(target_os = "windows") { "obj" } else { "o" };
    let rt_t1 = work_dir.join(format!("rt_t1.{rt_ext}"));
    let rt_t2 = work_dir.join(format!("rt_t2.{rt_ext}"));
    compile_runtime_obj(&rt_c, &rt_t1, CodegenTier::Tier1Dev).expect("rt t1");
    compile_runtime_obj(&rt_c, &rt_t2, CodegenTier::Tier2Release).expect("rt t2");

    // 1. Generate `count` distinct valid ARVEL programs deterministically from `seed`
    let mut rng = Rng(seed);
    let mut all_progs: Vec<(usize, String, String)> = Vec::with_capacity(count);
    for id in 0..count {
        let (a, im) = gen_program(id, &mut rng);
        all_progs.push((id, a, im));
    }

    // Batch 25 distinct programs per linked test binary so 1,000 programs compile+execute in parallel cleanly
    let batch_size = 25usize;
    let batches: Vec<&[(usize, String, String)]> = all_progs.chunks(batch_size).collect();
    let divergences = AtomicUsize::new(0);
    let verified = AtomicUsize::new(0);

    batches.par_iter().enumerate().for_each(|(bidx, chunk)| {
        let pairs: Vec<(String, String)> = chunk.iter().map(|(_, a, im)| (a.clone(), im.clone())).collect();
        let ids: Vec<usize> = chunk.iter().map(|(id, _, _)| *id).collect();
        let bname = format!("fuzz_batch_{bidx}");
        let cmod = match lower_sources_to_canon(&bname, &pairs, &ids) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("DIVERGENCE/FRONT_ERR in {bname}: {e}");
                preserve_failure(&bname, seed, &pairs);
                divergences.fetch_add(1, Ordering::Relaxed);
                return;
            }
        };
        let d1 = work_dir.join(format!("{bname}_t1"));
        let d2 = work_dir.join(format!("{bname}_t2"));
        let r1 = compile_and_run(&bname, &cmod, CodegenTier::Tier1Dev, &rt_t1, &d1);
        let r2 = compile_and_run(&bname, &cmod, CodegenTier::Tier2Release, &rt_t2, &d2);
        match (r1, r2) {
            (Ok((c1, o1, e1)), Ok((c2, o2, e2))) => {
                if c1 != 0 || c2 != 0 || o1 != o2 {
                    eprintln!("DIVERGENCE in {bname}: T1=({c1},{e1}) T2=({c2},{e2})");
                    preserve_failure(&bname, seed, &pairs);
                    let mismatch = |ids: &[usize], left: &str, right: &str| {
                        ids.iter().zip(left.lines()).zip(right.lines())
                            .find_map(|((&id, a), b)| (a != b).then_some(id))
                    };
                    let original = (c1, c2, o1 != o2, mismatch(&ids, &o1, &o2));
                    let kept = reduce_batch(pairs.len(), |indices| {
                        let subset: Vec<_> = indices.iter().map(|&i| pairs[i].clone()).collect();
                        let calls: Vec<_> = indices.iter().map(|&i| ids[i]).collect();
                        let Ok(unit) = lower_sources_to_canon(&bname, &subset, &calls) else {
                            return false;
                        };
                        let left = compile_and_run(&bname, &unit, CodegenTier::Tier1Dev, &rt_t1, &d1);
                        let right = compile_and_run(&bname, &unit, CodegenTier::Tier2Release, &rt_t2, &d2);
                        match (left, right) {
                            (Ok((a, x, _)), Ok((b, y, _))) => {
                                (a, b, x != y, mismatch(&calls, &x, &y)) == original
                            }
                            _ => false,
                        }
                    });
                    if kept.len() < pairs.len() {
                        let reduced: Vec<_> = kept.iter().map(|&i| pairs[i].clone()).collect();
                        preserve_failure(&format!("{bname}-reduced"), seed, &reduced);
                    }
                    divergences.fetch_add(1, Ordering::Relaxed);
                } else {
                    verified.fetch_add(chunk.len(), Ordering::Relaxed);
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("COMPILE/RUN ERROR in {bname}: {e}");
                preserve_failure(&bname, seed, &pairs);
                divergences.fetch_add(1, Ordering::Relaxed);
            }
        }
    });

    // 2. Verify `trap_count` deterministic trapping programs across BOTH tiers
    (0..trap_count).into_par_iter().for_each(|tid| {
        let (a, im, exp_code) = gen_trap_program(tid, tid);
        let tname = format!("fuzz_trap_{tid}");
        let pairs = [(a, im)];
        let cmod = match lower_sources_to_canon(&tname, &pairs, &[]) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("TRAP FRONT_ERR {tname}: {e}");
                preserve_failure(&tname, seed, &pairs);
                divergences.fetch_add(1, Ordering::Relaxed);
                return;
            }
        };
        let d1 = work_dir.join(format!("{tname}_t1"));
        let d2 = work_dir.join(format!("{tname}_t2"));
        let r1 = compile_and_run(&tname, &cmod, CodegenTier::Tier1Dev, &rt_t1, &d1);
        let r2 = compile_and_run(&tname, &cmod, CodegenTier::Tier2Release, &rt_t2, &d2);
        match (r1, r2) {
            (Ok((c1, _, e1)), Ok((c2, _, e2))) => {
                if c1 != exp_code || c2 != exp_code || e1 != e2 {
                    eprintln!("TRAP DIVERGENCE {tname}: exp={exp_code} T1=({c1},{e1}) T2=({c2},{e2})");
                    preserve_failure(&tname, seed, &pairs);
                    divergences.fetch_add(1, Ordering::Relaxed);
                } else {
                    verified.fetch_add(1, Ordering::Relaxed);
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("TRAP BUILD ERR {tname}: {e}");
                preserve_failure(&tname, seed, &pairs);
                divergences.fetch_add(1, Ordering::Relaxed);
            }
        }
    });

    let total_verified = verified.load(Ordering::Relaxed);
    let total_div = divergences.load(Ordering::Relaxed);
    let elapsed_s = t0.elapsed().as_secs_f64();
    println!(
        "arvel-fuzz: seed=0x{seed:016x} programs_generated={} traps_generated={} total_verified={} divergences={} elapsed_s={:.2}",
        count, trap_count, total_verified, total_div, elapsed_s
    );
    if let Err(e) = std::fs::remove_dir_all(&work_dir) {
        eprintln!("could not clean {}: {e}", work_dir.display());
    }
    if total_div > 0 || total_verified != count + trap_count {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
