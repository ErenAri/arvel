//! Evidence from the actual Clang object, before linking. Never infer a zero
//! frame or successful vectorization from a missing symbol or missing data.
use super::*;
use std::fmt::Write;
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Code {
    instructions: usize,
    packed: usize,
    stack_refs: usize,
    straight_leaf: bool,
}

fn disassemble(text: &str) -> BTreeMap<&str, Code> {
    let mut functions = BTreeMap::new();
    let mut current = None;
    for line in text.lines() {
        if let Some((_, name)) = line.split_once(" <")
            && let Some(symbol) = name.strip_suffix(">:")
        {
            current = Some(functions.entry(symbol).or_insert(Code {
                straight_leaf: true,
                ..Default::default()
            }));
            continue;
        }
        let Some(code) = current.as_deref_mut() else {
            continue;
        };
        let Some((_, instruction)) = line.split_once(':') else {
            continue;
        };
        let Some(op) = instruction.split_whitespace().next() else {
            continue;
        };
        code.instructions += 1;
        if instruction.contains("(%rsp") {
            code.stack_refs += 1;
        }
        // Exclude scalar XMM operations, vector moves and register clears.
        if matches!(
            op,
            "vmulps"
                | "vpshufb"
                | "vpsadbw"
                | "vpcmpeqb"
                | "vpmovmskb"
                | "vpsubq"
                | "vpaddq"
                | "vpmovsxdq"
                | "vpaddb"
                | "vpaddd"
                | "vpcmpeqd"
        ) {
            code.packed += 1;
        }
        // Only straight-line leaves qualify for a stack bound in this version.
        if op.starts_with('j')
            || op.starts_with("call")
            || op.starts_with("loop")
            || matches!(
                op,
                "syscall" | "int" | "notrack" | "bnd" | "data16" | "addr32"
            )
        {
            code.straight_leaf = false;
        }
    }
    functions
}

fn usage(text: &str) -> BTreeMap<&str, u64> {
    let mut values = BTreeMap::new();
    for line in text.lines() {
        let mut fields = line.rsplitn(3, '\t');
        let (Some(kind), Some(bytes), Some(location)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some((_, name)) = location.rsplit_once(':') else {
            continue;
        };
        if kind == "static"
            && let Ok(n) = bytes.parse()
        {
            values.insert(name, n);
        }
    }
    values
}

// Read only the flat fields of Clang's YAML remarks. Preserve the original
// records for audit. Unknown shapes cannot provide positive evidence.
fn field<'a>(record: &'a str, key: &str) -> Option<&'a str> {
    record.lines().find_map(|line| {
        let value = line.trim_start().strip_prefix(key)?.strip_prefix(':')?;
        Some(value.trim().trim_matches('\''))
    })
}

fn remarks(text: &str) -> (FxHashSet<&str>, BTreeMap<&str, String>) {
    let mut loops = FxHashSet::default();
    let mut spills = BTreeMap::new();
    for record in text.split("--- !") {
        let Some(symbol) = field(record, "Function") else {
            continue;
        };
        match (field(record, "Pass"), field(record, "Name")) {
            (Some("loop-vectorize"), Some("Vectorized")) if record.starts_with("Passed") => {
                loops.insert(symbol);
            }
            // Loop-level counts overlap the function summary. Do not add them.
            (Some("regalloc"), Some("SpillReloadCopies")) => {
                let counts = [
                    "- NumSpills",
                    "- NumFoldedSpills",
                    "- NumReloads",
                    "- NumFoldedReloads",
                    "- NumVRCopies",
                ]
                .map(|key| field(record, key).unwrap_or("0"));
                if counts.iter().all(|n| n.parse::<u64>().is_ok()) {
                    spills.insert(symbol, counts.join("\t"));
                }
            }
            _ => {}
        }
    }
    (loops, spills)
}

fn vector_reason(records: &str, name: &str, emitted: bool, recognized: bool) -> String {
    if !emitted {
        return "object symbol missing, possibly inlined".into();
    }
    if recognized {
        return "vectorization reported but no supported packed opcode found".into();
    }
    let mut reasons = Vec::new();
    for record in records.split("--- !") {
        if !record.starts_with("Passed")
            && field(record, "Function") == Some(name)
            && field(record, "Pass") == Some("loop-vectorize")
            && let Some(reason) = field(record, "Name")
            && !reasons.contains(&reason)
        {
            reasons.push(reason);
        }
    }
    if reasons.is_empty() {
        "no recognized vector scan or LLVM vectorized loop".into()
    } else {
        format!("LLVM loop-vectorize remarks [{}]", reasons.join(", "))
    }
}

fn movement(op: &CanonOp) -> Option<(&'static str, &str)> {
    match op {
        CanonOp::ArenaNew { .. } => Some(("allocation", "ArenaNew")),
        CanonOp::ArenaInsert { .. } => Some(("copy_and_possible_growth", "ArenaInsert")),
        CanonOp::Call { callee, .. } => match callee.as_str() {
            "pal_alloc" | "rt_alloc" | "rt_arena_new" | "rt_soa_arena_new" | "rt_buf_new"
            | "rt_u8buf_new" | "rt_f32buf_new" | "rt_f64buf_new" | "rt_i32buf_new" => {
                Some(("allocation", callee))
            }
            "pal_memcpy" => Some(("explicit_copy", callee)),
            _ => None,
        },
        _ => None,
    }
}

impl Contracts {
    pub(crate) fn inspect(
        &self,
        modules: &[(String, CanonModule)],
        objects: &[(String, PathBuf)],
        report: Option<&Path>,
    ) -> Result<(), String> {
        let mut rows = String::from(
            "schema\tmodule\tfunction\tframe_bytes\tinstructions\trsp_refs\tpacked_ops\tvector_scan\tllvm_vectorized\tspills\tfolded_spills\treloads\tfolded_reloads\tvirtual_copies\tsret_copy\tmemcpy_calls\tarena_alloc_sites\tcallees\n",
        );
        let mut sites =
            String::from("schema\tmodule\tfunction\tblock\tinstruction_index\tkind\toperation\n");
        let mut listings = Vec::new();
        if modules.len() != objects.len() {
            return Err("missing or extra compiler objects".into());
        }
        for ((pkg, module), (object_pkg, path)) in modules.iter().zip(objects) {
            if pkg != object_pkg {
                return Err("object package order mismatch".into());
            }
            let output = std::process::Command::new("objdump")
                .args(["-d", "--no-show-raw-insn"])
                .arg(path)
                .output()
                .map_err(|e| format!("resource inspection requires GNU objdump: {e}"))?;
            if !output.status.success() {
                return Err(String::from_utf8_lossy(&output.stderr).into_owned());
            }
            let listing = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
            let code = disassemble(&listing);
            let stack = std::fs::read_to_string(path.with_extension("su"))
                .map_err(|e| format!("missing Clang stack usage for {pkg}: {e}"))?;
            let frames = usage(&stack);
            let records = std::fs::read_to_string(path.with_extension("opt.yaml"))
                .map_err(|e| format!("missing Clang optimization records for {pkg}: {e}"))?;
            let (loops, spills) = remarks(&records);
            let ir =
                std::fs::read_to_string(path.with_extension("ll")).map_err(|e| e.to_string())?;
            let scans: FxHashSet<_> = ir
                .lines()
                .filter_map(|line| {
                    let remark = line.strip_prefix("  ; arvel-scan ")?;
                    let (name, reason) = remark.split_once(": ")?;
                    (reason.starts_with("vectorized ") || reason.contains("32-byte SIMD blocks"))
                        .then(|| name.split_whitespace().next())
                        .flatten()
                })
                .collect();
            for f in &module.functions {
                let name = f.name.as_str();
                let frame = frames.get(name).copied();
                let body = code.get(name).filter(|c| c.instructions > 0);
                let vector = scans.contains(name);
                let llvm_vector = loops.contains(name);
                if let Some(&limit) = self.frames.get(name) {
                    let n = frame.ok_or_else(|| {
                        format!("@max_frame: {name} has no static frame measurement")
                    })?;
                    if n > limit {
                        return Err(format!("@max_frame: {name} needs {n} bytes, limit {limit}"));
                    }
                }
                if let Some(&limit) = self.stacks.get(name) {
                    if !body.is_some_and(|c| c.straight_leaf) {
                        return Err(format!(
                            "@max_stack: {name} requires a straight-line leaf without calls or branches"
                        ));
                    }
                    // Include a full SysV red zone and the incoming return address.
                    let n = frame
                        .and_then(|v| v.checked_add(136))
                        .ok_or_else(|| format!("@max_stack: {name} has no static bound"))?;
                    if n > limit {
                        return Err(format!(
                            "@max_stack: {name} conservative bound {n} bytes, limit {limit}"
                        ));
                    }
                }
                if self.vector.iter().any(|s| s == name)
                    && !((vector || llvm_vector) && body.is_some_and(|c| c.packed > 0))
                {
                    let why = vector_reason(&records, name, body.is_some(), vector || llvm_vector);
                    return Err(format!(
                        "@require_vectorization: {name} needs vectorization evidence and packed instructions in its object symbol. {why}. Try --release --target-cpu=x86-64-v3 --explain-scans"
                    ));
                }
                if report.is_none() {
                    continue;
                }
                let module_id = &module.name;
                let mut calls = Vec::new();
                let mut allocations = 0;
                if has_sret(f) {
                    writeln!(sites, "1\t{module_id}\t{name}\tNA\tNA\timplicit_return\t__sret").unwrap();
                }
                for (block, index, inst) in f.blocks.iter().flat_map(|b| {
                    b.insts
                        .iter()
                        .enumerate()
                        .map(move |(i, inst)| (b.id, i, inst))
                }) {
                    if let Some((kind, op)) = movement(&inst.op) {
                        writeln!(sites, "1\t{module_id}\t{name}\t{block}\t{index}\t{kind}\t{op}")
                            .unwrap();
                    }
                    match &inst.op {
                        CanonOp::Call { callee, .. } => calls.push(callee.as_str()),
                        CanonOp::ArenaNew { .. } | CanonOp::ArenaInsert { .. } => allocations += 1,
                        _ => {}
                    }
                }
                let copies = calls.iter().filter(|&&c| c == "pal_memcpy").count();
                let counts = body
                    .map(|c| format!("{}\t{}\t{}", c.instructions, c.stack_refs, c.packed))
                    .unwrap_or_else(|| "NA\tNA\tNA".into());
                let n = frame.map(|v| v.to_string()).unwrap_or_else(|| "NA".into());
                let spill = spills
                    .get(name)
                    .map(String::as_str)
                    .unwrap_or("NA\tNA\tNA\tNA\tNA");
                writeln!(rows, "1\t{}\t{name}\t{n}\t{counts}\t{vector}\t{llvm_vector}\t{spill}\t{}\t{copies}\t{allocations}\t{}",
                    module.name, has_sret(f), calls.join(",")).unwrap();
            }
            if report.is_some() {
                listings.push((module.name.clone(), listing, records));
            }
        }
        if let Some(dir) = report {
            std::fs::create_dir(dir).map_err(|e| {
                format!(
                    "--resource-report requires a new directory {}: {e}",
                    dir.display()
                )
            })?;
            for (name, listing, records) in listings {
                std::fs::write(dir.join(format!("{name}.asm")), listing)
                    .map_err(|e| e.to_string())?;
                std::fs::write(dir.join(format!("{name}.opt.yaml")), records)
                    .map_err(|e| e.to_string())?;
            }
            std::fs::write(dir.join("functions.tsv"), rows).map_err(|e| e.to_string())?;
            std::fs::write(dir.join("sites.tsv"), sites).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
