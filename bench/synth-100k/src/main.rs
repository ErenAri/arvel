//! Realistic 100K LOC Synthetic ARVEL Codebase Generator (Spec 05 Section 4).
//! Generates 20 packages (4-tier DAG), 250 `.arvel.api` + 250 `.arvel.impl` = ~100,000 LOC
//! with real structs, tagged enums, checked generics, Arena[T]/Handle[T], freeze, match, ?, and cross-module calls.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut out_dir = PathBuf::from("bench/synth-100k/out");
    let mut target_loc: usize = 100_000;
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
            _ => {}
        }
        i += 1;
    }

    if out_dir.exists() {
        let _ = fs::remove_dir_all(&out_dir);
    }
    fs::create_dir_all(&out_dir).expect("create output dir");

    // 20 packages across 4 dependency layers: L0(0..4), L1(4..10), L2(10..16), L3(16..20)
    // 250 modules total (12-13 modules per package), ~400 LOC per module pair => ~100K LOC.
    let num_packages = 20usize;
    let total_modules = 250usize;
    let lines_per_mod = (target_loc / total_modules).max(80);

    let mut total_lines = 0usize;
    let mut total_files = 0usize;

    for mod_idx in 0..total_modules {
        let pkg_idx = (mod_idx * num_packages) / total_modules;
        let pkg_name = format!("pkg_{pkg_idx:02}");
        let mod_name = format!("mod_{mod_idx:03}");
        let pkg_dir = out_dir.join(&pkg_name);
        fs::create_dir_all(&pkg_dir).expect("create pkg dir");

        let mut api = String::with_capacity(4096);
        let mut imp = String::with_capacity(12288);

        api.push_str(&format!("api module {pkg_name}::{mod_name};\n"));
        imp.push_str(&format!("impl module {pkg_name}::{mod_name};\n"));

        // Cross-package `.arvel.api` import from lower DAG tier
        if pkg_idx >= 4 {
            let dep_pkg = pkg_idx % 4;
            let dep_mod = (dep_pkg * total_modules) / num_packages;
            let dep_import = format!("import pkg_{dep_pkg:02}::mod_{dep_mod:03} as dep_core;\n");
            api.push_str(&dep_import);
            imp.push_str(&dep_import);
        }

        // Constants & nominal structs/enums with @derive & @stable_abi
        api.push_str(&format!(
            "\npub const CAP_{mod_idx}: usize = 64 + {mod_idx};\n"
        ));
        api.push_str(&format!(
            "@stable_abi\n@derive(Eq, Hash, Clone, Copy)\npub struct Node_{mod_idx} {{\n    pub id: u32,\n    pub weight: i64,\n    pub flags: u32,\n    pub next: u32,\n}}\n\n"
        ));
        api.push_str(&format!(
            "@derive(Eq, Clone)\npub struct Graph_{mod_idx} {{\n    pub nodes: Arena[Node_{mod_idx}],\n    pub edges: Arena[u64],\n    pub count: u32,\n}}\n\n"
        ));
        api.push_str(&format!(
            "@derive(Eq, Clone)\npub enum Event_{mod_idx} {{\n    Idle,\n    Tick(u32),\n    Update {{ target: u32, delta: i64 }},\n    Reset = 99,\n}}\n\n"
        ));
        api.push_str(&format!(
            "pub interface Metric_{mod_idx} {{\n    fn score(let self: Self, let bias: i64) -> i64;\n}}\n\n"
        ));
        api.push_str(&format!(
            "pub impl Metric_{mod_idx} for Node_{mod_idx} {{\n    fn score(let self: Node_{mod_idx}, let bias: i64) -> i64;\n}}\n\n"
        ));
        // Opt-in cross-module @specialize generic kernel in `.arvel.api`
        api.push_str(&format!(
            "@specialize\npub fn clamp_val_{mod_idx}[T: Metric_{mod_idx}](let item: T, let lo: i64, let hi: i64) -> i64 {{\n    let s = item.score(let lo);\n    if s < lo {{ lo }} else if s > hi {{ hi }} else {{ s }}\n}}\n\n"
        ));

        imp.push_str(&format!(
            "\nimpl Metric_{mod_idx} for Node_{mod_idx} {{\n    fn score(let self: Node_{mod_idx}, let bias: i64) -> i64 {{\n        self.weight + bias + (self.id as i64)\n    }}\n}}\n\n"
        ));

        // Generate realistic function pairs until we hit ~lines_per_mod per module
        let mut fn_idx = 0usize;
        while api.lines().count() + imp.lines().count() < lines_per_mod {
            let fname = format!("compute_{mod_idx}_{fn_idx}");
            api.push_str(&format!(
                "pub fn {fname}(inout g: Graph_{mod_idx}, let h: Handle[Node_{mod_idx}], let ev: Event_{mod_idx}) -> Option[i64];\n"
            ));
            imp.push_str(&format!(
                "fn {fname}(inout g: Graph_{mod_idx}, let h: Handle[Node_{mod_idx}], let ev: Event_{mod_idx}) -> Option[i64] {{\n"
            ));
            imp.push_str("    var acc: i64 = 0;\n");
            imp.push_str(&format!(
                "    match ev {{\n        Event_{mod_idx}::Idle => {{ acc = acc + 1; }},\n        Event_{mod_idx}::Tick(n) => {{ acc = acc + (n as i64); }},\n        Event_{mod_idx}::Update.{{ target, delta }} => {{ acc = acc + delta + (target as i64); }},\n        Event_{mod_idx}::Reset => {{ acc = 0; }},\n    }}\n"
            ));
            imp.push_str(
                "    freeze (g.nodes as ro_nodes, g.edges as ro_edges) {\n        let p = ro_nodes.pin(let h)?;\n        let n = ro_nodes[p];\n        acc = acc + n.weight + (n.id as i64);\n        let _ = ro_edges;\n    }\n",
            );
            imp.push_str("    Option::Some(acc)\n}\n\n");
            fn_idx += 1;
        }

        let api_path = pkg_dir.join(format!("{mod_name}.arvel.api"));
        let impl_path = pkg_dir.join(format!("{mod_name}.arvel.impl"));
        total_lines += api.lines().count() + imp.lines().count();
        total_files += 2;
        fs::write(&api_path, api).expect("write .arvel.api");
        fs::write(&impl_path, imp).expect("write .arvel.impl");
    }

    println!(
        "synth-100k: generated {} packages, {} files, {} LOC in {}",
        num_packages,
        total_files,
        total_lines,
        out_dir.display()
    );
}
