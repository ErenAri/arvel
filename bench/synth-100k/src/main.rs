//! Realistic 100K LOC Multi-Language Synthetic Benchmark Generator (Spec 05 Section 4).
//!
//! Generates semantically equivalent ~100,000 LOC codebases in:
//!   - ARVEL (`out/arvel/`: 20 packages, 250 `.arvel.api` + 250 `.arvel.impl` = 500 files)
//!   - Rust  (`out/rust/`: Cargo workspace/crate with 20 packages / 250 modules)
//!   - C++20 (`out/cpp/`: 20 translation units `.hpp`/`.cpp` + `main.cpp`)
//!   - Go    (`out/go/`: 20 packages + `main.go`)
//!
//! All 4 programs execute the EXACT same cross-module deterministic 64-bit checksum kernel
//! (2,000 rounds x 250 modules x 8 inner iterations = 4,000,000 loop iterations) and print
//! an identical `0x%016llx` checksum proving semantic parity across all 4 languages.

use std::env;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

const NUM_PACKAGES: usize = 20;
const TOTAL_MODULES: usize = 250;
const CHECKSUM_ROUNDS: usize = 2000;
const MASK_48: i64 = 281_474_976_710_655; // 0x0000_FFFF_FFFF_FFFF (overflow-free in signed i64)

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut out_dir = PathBuf::from("bench/synth-100k/out");
    let mut target_loc: usize = 100_000;
    let mut lang_filter = String::from("all");

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    out_dir = PathBuf::from(v);
                }
            }
            "--loc" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    target_loc = v.parse().unwrap_or(100_000);
                }
            }
            "--lang" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    lang_filter = v.clone();
                }
            }
            _ => {}
        }
        i += 1;
    }

    let lines_per_mod = (target_loc / TOTAL_MODULES).max(80);
    if lang_filter == "all" || lang_filter == "arvel" {
        let dir = out_dir.join("arvel");
        let (files, loc) = gen_arvel(&dir, lines_per_mod);
        println!("synth-100k [arvel]: packages={NUM_PACKAGES} files={files} loc={loc} dir={}", dir.display());
    }
    if lang_filter == "all" || lang_filter == "rust" {
        let dir = out_dir.join("rust");
        let (files, loc) = gen_rust(&dir, lines_per_mod);
        println!("synth-100k [rust ]: packages={NUM_PACKAGES} files={files} loc={loc} dir={}", dir.display());
    }
    if lang_filter == "all" || lang_filter == "cpp" {
        let dir = out_dir.join("cpp");
        let (files, loc) = gen_cpp(&dir, lines_per_mod);
        println!("synth-100k [cpp20]: packages={NUM_PACKAGES} files={files} loc={loc} dir={}", dir.display());
    }
    if lang_filter == "all" || lang_filter == "go" {
        let dir = out_dir.join("go");
        let (files, loc) = gen_go(&dir, lines_per_mod);
        println!("synth-100k [go   ]: packages={NUM_PACKAGES} files={files} loc={loc} dir={}", dir.display());
    }
}

fn reset_dir(dir: &Path) {
    if dir.exists() {
        let _ = fs::remove_dir_all(dir);
    }
    fs::create_dir_all(dir).expect("create dir");
}

fn gen_arvel(out_dir: &Path, lines_per_mod: usize) -> (usize, usize) {
    reset_dir(out_dir);
    let mut total_lines = 0usize;
    let mut total_files = 0usize;

    for mod_idx in 0..TOTAL_MODULES {
        let pkg_idx = (mod_idx * NUM_PACKAGES) / TOTAL_MODULES;
        let pkg_name = format!("pkg_{pkg_idx:02}");
        let mod_name = format!("mod_{mod_idx:03}");
        let pkg_dir = out_dir.join(&pkg_name);
        fs::create_dir_all(&pkg_dir).unwrap();

        let mut api = String::with_capacity(4096);
        let mut imp = String::with_capacity(12288);

        writeln!(api, "api module {pkg_name}::{mod_name};").unwrap();
        writeln!(imp, "impl module {pkg_name}::{mod_name};").unwrap();

        if pkg_idx >= 4 {
            let dep_pkg = pkg_idx % 4;
            let dep_mod = (dep_pkg * TOTAL_MODULES) / NUM_PACKAGES;
            let dep_import = format!("import pkg_{dep_pkg:02}::mod_{dep_mod:03} as dep_core;\n");
            api.push_str(&dep_import);
            imp.push_str(&dep_import);
        }

        writeln!(api, "\npub const CAP_{mod_idx}: usize = 64 + {mod_idx};").unwrap();
        writeln!(
            api,
            "@stable_abi\n@derive(Eq, Hash, Clone, Copy)\npub struct Node_{mod_idx} {{\n    pub id: u32,\n    pub weight: i64,\n    pub flags: u32,\n    pub next: u32,\n}}\n"
        ).unwrap();
        writeln!(
            api,
            "@derive(Eq, Clone)\npub struct Graph_{mod_idx} {{\n    pub nodes: Arena[Node_{mod_idx}],\n    pub edges: Arena[u64],\n    pub count: u32,\n}}\n"
        ).unwrap();
        writeln!(
            api,
            "@derive(Eq, Clone)\npub enum Event_{mod_idx} {{\n    Idle,\n    Tick(u32),\n    Update {{ target: u32, delta: i64 }},\n    Reset = 99,\n}}\n"
        ).unwrap();
        writeln!(
            api,
            "pub interface Metric_{mod_idx} {{\n    fn score(let self: Self, let bias: i64) -> i64;\n}}\n"
        ).unwrap();
        writeln!(
            api,
            "pub impl Metric_{mod_idx} for Node_{mod_idx} {{\n    fn score(let self: Node_{mod_idx}, let bias: i64) -> i64;\n}}\n"
        ).unwrap();
        writeln!(
            api,
            "@specialize\npub fn clamp_val_{mod_idx}[T: Metric_{mod_idx}](let item: T, let lo: i64, let hi: i64) -> i64 {{\n    let s = item.score(let lo);\n    if s < lo {{ lo }} else if s > hi {{ hi }} else {{ s }}\n}}\n"
        ).unwrap();

        // Deterministic cross-module checksum kernel
        writeln!(api, "pub fn kernel_{mod_idx}(let x: i64) -> i64;").unwrap();
        writeln!(
            imp,
            "\nimpl Metric_{mod_idx} for Node_{mod_idx} {{\n    fn score(let self: Node_{mod_idx}, let bias: i64) -> i64 {{\n        self.weight + bias + (self.id as i64)\n    }}\n}}\n"
        ).unwrap();
        writeln!(
            imp,
            "fn kernel_{mod_idx}(let x: i64) -> i64 {{\n    var acc: i64 = x + {};\n    var i: i64 = 0;\n    while i < 8 {{\n        acc = (acc * 3 + i + {mod_idx}) ^ (acc >> 3);\n        acc = acc & {MASK_48};\n        i = i + 1;\n    }}\n    acc\n}}\n",
            mod_idx + 1
        ).unwrap();

        let mut fn_idx = 0usize;
        while api.lines().count() + imp.lines().count() < lines_per_mod {
            let fname = format!("compute_{mod_idx}_{fn_idx}");
            writeln!(
                api,
                "pub fn {fname}(inout g: Graph_{mod_idx}, let h: Handle[Node_{mod_idx}], let ev: Event_{mod_idx}) -> Option[i64];"
            ).unwrap();
            writeln!(
                imp,
                "fn {fname}(inout g: Graph_{mod_idx}, let h: Handle[Node_{mod_idx}], let ev: Event_{mod_idx}) -> Option[i64] {{"
            ).unwrap();
            imp.push_str("    var acc: i64 = 0;\n");
            writeln!(
                imp,
                "    match ev {{\n        Event_{mod_idx}::Idle => {{ acc = acc + 1; }},\n        Event_{mod_idx}::Tick(n) => {{ acc = acc + (n as i64); }},\n        Event_{mod_idx}::Update.{{ target, delta }} => {{ acc = acc + delta + (target as i64); }},\n        Event_{mod_idx}::Reset => {{ acc = 0; }},\n    }}"
            ).unwrap();
            imp.push_str(
                "    freeze (g.nodes as ro_nodes, g.edges as ro_edges) {\n        let p = ro_nodes.pin(let h)?;\n        let n = ro_nodes[p];\n        acc = acc + n.weight + (n.id as i64);\n        let _ = ro_edges;\n    }\n    Option::Some(acc)\n}\n\n",
            );
            fn_idx += 1;
        }

        // Last module defines `main` computing the full 250-module checksum!
        if mod_idx == TOTAL_MODULES - 1 {
            writeln!(api, "pub fn main() -> i64;").unwrap();
            writeln!(imp, "fn main() -> i64 {{").unwrap();
            writeln!(imp, "    var acc: i64 = 1234567;").unwrap();
            writeln!(imp, "    var r: i64 = 0;").unwrap();
            writeln!(imp, "    while r < {CHECKSUM_ROUNDS} {{").unwrap();
            for m in 0..TOTAL_MODULES {
                writeln!(imp, "        acc = kernel_{m}(let acc);").unwrap();
            }
            writeln!(imp, "        r = r + 1;").unwrap();
            writeln!(imp, "    }}").unwrap();
            writeln!(imp, "    acc\n}}").unwrap();
        }

        total_lines += api.lines().count() + imp.lines().count();
        total_files += 2;
        fs::write(pkg_dir.join(format!("{mod_name}.arvel.api")), api).unwrap();
        fs::write(pkg_dir.join(format!("{mod_name}.arvel.impl")), imp).unwrap();
    }
    (total_files, total_lines)
}

fn gen_rust(out_dir: &Path, lines_per_mod: usize) -> (usize, usize) {
    reset_dir(out_dir);
    let src_dir = out_dir.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(
        out_dir.join("Cargo.toml"),
        "[workspace]\n\n[package]\nname = \"synth_rust\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();

    let mut total_lines = 0usize;
    let mut total_files = 1usize; // main.rs
    let mut main_rs = String::with_capacity(8192);
    for m in 0..TOTAL_MODULES {
        writeln!(main_rs, "mod mod_{m:03};").unwrap();
    }
    writeln!(main_rs, "\nfn main() {{").unwrap();
    writeln!(main_rs, "    let mut acc: i64 = 1234567;").unwrap();
    writeln!(main_rs, "    for _ in 0..{CHECKSUM_ROUNDS} {{").unwrap();
    for m in 0..TOTAL_MODULES {
        writeln!(main_rs, "        acc = mod_{m:03}::kernel_{m}(acc);").unwrap();
    }
    writeln!(main_rs, "    }}").unwrap();
    writeln!(main_rs, "    println!(\"0x{{:016x}}\", acc as u64);\n}}").unwrap();
    total_lines += main_rs.lines().count();
    fs::write(src_dir.join("main.rs"), main_rs).unwrap();

    for mod_idx in 0..TOTAL_MODULES {
        let mut s = String::with_capacity(12288);
        writeln!(s, "#![allow(dead_code)]").unwrap();
        writeln!(s, "pub const CAP_{mod_idx}: usize = 64 + {mod_idx};").unwrap();
        writeln!(
            s,
            "#[repr(C)]\n#[derive(PartialEq, Eq, Hash, Clone, Copy)]\npub struct Node_{mod_idx} {{\n    pub id: u32,\n    pub weight: i64,\n    pub flags: u32,\n    pub next: u32,\n}}\n"
        ).unwrap();
        writeln!(
            s,
            "#[derive(PartialEq, Eq, Clone)]\npub enum Event_{mod_idx} {{\n    Idle,\n    Tick(u32),\n    Update {{ target: u32, delta: i64 }},\n    Reset,\n}}\n"
        ).unwrap();
        writeln!(
            s,
            "pub trait Metric_{mod_idx} {{ fn score(&self, bias: i64) -> i64; }}\nimpl Metric_{mod_idx} for Node_{mod_idx} {{\n    fn score(&self, bias: i64) -> i64 {{ self.weight + bias + (self.id as i64) }}\n}}\n"
        ).unwrap();
        writeln!(
            s,
            "#[inline(never)]\npub fn kernel_{mod_idx}(x: i64) -> i64 {{\n    let mut acc: i64 = x + {};\n    let mut i: i64 = 0;\n    while i < 8 {{\n        acc = (acc * 3 + i + {mod_idx}) ^ (acc >> 3);\n        acc &= {MASK_48};\n        i += 1;\n    }}\n    acc\n}}\n",
            mod_idx + 1
        ).unwrap();

        let mut fn_idx = 0usize;
        while s.lines().count() < lines_per_mod {
            writeln!(
                s,
                "pub fn compute_{mod_idx}_{fn_idx}(nodes: &[Node_{mod_idx}], idx: usize, ev: &Event_{mod_idx}) -> Option<i64> {{\n    let mut acc: i64 = 0;\n    match ev {{\n        Event_{mod_idx}::Idle => acc += 1,\n        Event_{mod_idx}::Tick(n) => acc += *n as i64,\n        Event_{mod_idx}::Update {{ target, delta }} => acc += delta + (*target as i64),\n        Event_{mod_idx}::Reset => acc = 0,\n    }}\n    let n = nodes.get(idx)?;\n    acc += n.weight + (n.id as i64);\n    Some(acc)\n}}\n"
            ).unwrap();
            fn_idx += 1;
        }
        total_lines += s.lines().count();
        total_files += 1;
        fs::write(src_dir.join(format!("mod_{mod_idx:03}.rs")), s).unwrap();
    }
    (total_files, total_lines)
}

fn gen_cpp(out_dir: &Path, lines_per_mod: usize) -> (usize, usize) {
    reset_dir(out_dir);
    let mut total_lines = 0usize;
    let mut total_files = 0usize;

    // 20 translation units (matching ARVEL's 20 packages/CGUs)
    let mut main_cpp = String::with_capacity(8192);
    main_cpp.push_str("#include <cstdint>\n#include <cstdio>\n");
    for p in 0..NUM_PACKAGES {
        writeln!(main_cpp, "#include \"pkg_{p:02}.hpp\"").unwrap();
    }
    main_cpp.push_str("\nint main() {\n    int64_t acc = 1234567;\n");
    writeln!(main_cpp, "    for (int r = 0; r < {CHECKSUM_ROUNDS}; r++) {{").unwrap();
    for m in 0..TOTAL_MODULES {
        writeln!(main_cpp, "        acc = kernel_{m}(acc);").unwrap();
    }
    main_cpp.push_str("    }\n    std::printf(\"0x%016llx\\n\", (unsigned long long)acc);\n    return 0;\n}\n");
    total_lines += main_cpp.lines().count();
    total_files += 1;
    fs::write(out_dir.join("main.cpp"), main_cpp).unwrap();

    for p in 0..NUM_PACKAGES {
        let mut hpp = String::with_capacity(8192);
        let mut cpp = String::with_capacity(65536);
        writeln!(hpp, "#pragma once\n#include <cstdint>\n#include <optional>\n#include <vector>").unwrap();
        writeln!(cpp, "#include \"pkg_{p:02}.hpp\"").unwrap();

        for mod_idx in 0..TOTAL_MODULES {
            if (mod_idx * NUM_PACKAGES) / TOTAL_MODULES != p {
                continue;
            }
            writeln!(
                hpp,
                "struct Node_{mod_idx} {{ uint32_t id; int64_t weight; uint32_t flags; uint32_t next; }};"
            ).unwrap();
            writeln!(hpp, "int64_t kernel_{mod_idx}(int64_t x);").unwrap();
            writeln!(
                cpp,
                "int64_t kernel_{mod_idx}(int64_t x) {{\n    int64_t acc = x + {};\n    for (int64_t i = 0; i < 8; i++) {{\n        acc = (acc * 3 + i + {mod_idx}) ^ (acc >> 3);\n        acc &= {MASK_48}LL;\n    }}\n    return acc;\n}}",
                mod_idx + 1
            ).unwrap();

            let mut fn_idx = 0usize;
            let mod_start_lines = hpp.lines().count() + cpp.lines().count();
            while (hpp.lines().count() + cpp.lines().count()) - mod_start_lines < lines_per_mod {
                writeln!(
                    hpp,
                    "std::optional<int64_t> compute_{mod_idx}_{fn_idx}(const std::vector<Node_{mod_idx}>& nodes, size_t idx, int tag, int64_t delta);"
                ).unwrap();
                writeln!(
                    cpp,
                    "std::optional<int64_t> compute_{mod_idx}_{fn_idx}(const std::vector<Node_{mod_idx}>& nodes, size_t idx, int tag, int64_t delta) {{\n    int64_t acc = 0;\n    switch (tag) {{\n        case 0: acc += 1; break;\n        case 1: acc += delta; break;\n        case 2: acc += delta + (int64_t)idx; break;\n        default: acc = 0; break;\n    }}\n    if (idx >= nodes.size()) return std::nullopt;\n    acc += nodes[idx].weight + (int64_t)nodes[idx].id;\n    return acc;\n}}"
                ).unwrap();
                fn_idx += 1;
            }
        }
        total_lines += hpp.lines().count() + cpp.lines().count();
        total_files += 2;
        fs::write(out_dir.join(format!("pkg_{p:02}.hpp")), hpp).unwrap();
        fs::write(out_dir.join(format!("pkg_{p:02}.cpp")), cpp).unwrap();
    }
    (total_files, total_lines)
}

fn gen_go(out_dir: &Path, lines_per_mod: usize) -> (usize, usize) {
    reset_dir(out_dir);
    fs::write(out_dir.join("go.mod"), "module synth_go\n\ngo 1.24\n").unwrap();

    let mut total_lines = 0usize;
    let mut total_files = 1usize;

    let mut main_go = String::with_capacity(8192);
    main_go.push_str("package main\n\nimport (\n\t\"fmt\"\n");
    for p in 0..NUM_PACKAGES {
        writeln!(main_go, "\t\"synth_go/pkg_{p:02}\"").unwrap();
    }
    main_go.push_str(")\n\nfunc main() {\n\tvar acc int64 = 1234567\n");
    writeln!(main_go, "\tfor r := 0; r < {CHECKSUM_ROUNDS}; r++ {{").unwrap();
    for m in 0..TOTAL_MODULES {
        let p = (m * NUM_PACKAGES) / TOTAL_MODULES;
        writeln!(main_go, "\t\tacc = pkg_{p:02}.Kernel_{m}(acc)").unwrap();
    }
    main_go.push_str("\t}\n\tfmt.Printf(\"0x%016x\\n\", uint64(acc))\n}\n");
    total_lines += main_go.lines().count();
    fs::write(out_dir.join("main.go"), main_go).unwrap();

    for p in 0..NUM_PACKAGES {
        let pkg_dir = out_dir.join(format!("pkg_{p:02}"));
        fs::create_dir_all(&pkg_dir).unwrap();
        for mod_idx in 0..TOTAL_MODULES {
            if (mod_idx * NUM_PACKAGES) / TOTAL_MODULES != p {
                continue;
            }
            let mut g = String::with_capacity(12288);
            writeln!(g, "package pkg_{p:02}\n").unwrap();
            writeln!(
                g,
                "type Node_{mod_idx} struct {{\n\tID uint32\n\tWeight int64\n\tFlags uint32\n\tNext uint32\n}}\n"
            ).unwrap();
            writeln!(
                g,
                "func Kernel_{mod_idx}(x int64) int64 {{\n\tacc := x + {}\n\tfor i := int64(0); i < 8; i++ {{\n\t\tacc = (acc*3 + i + {mod_idx}) ^ (acc >> 3)\n\t\tacc &= {MASK_48}\n\t}}\n\treturn acc\n}}\n",
                mod_idx + 1
            ).unwrap();

            let mut fn_idx = 0usize;
            while g.lines().count() < lines_per_mod {
                writeln!(
                    g,
                    "func Compute_{mod_idx}_{fn_idx}(nodes []Node_{mod_idx}, idx int, tag int, delta int64) (int64, bool) {{\n\tvar acc int64 = 0\n\tswitch tag {{\n\tcase 0:\n\t\tacc += 1\n\tcase 1:\n\t\tacc += delta\n\tcase 2:\n\t\tacc += delta + int64(idx)\n\tdefault:\n\t\tacc = 0\n\t}}\n\tif idx < 0 || idx >= len(nodes) {{\n\t\treturn 0, false\n\t}}\n\tacc += nodes[idx].Weight + int64(nodes[idx].ID)\n\treturn acc, true\n}}\n"
                ).unwrap();
                fn_idx += 1;
            }
            total_lines += g.lines().count();
            total_files += 1;
            fs::write(pkg_dir.join(format!("mod_{mod_idx:03}.go")), g).unwrap();
        }
    }
    (total_files, total_lines)
}
