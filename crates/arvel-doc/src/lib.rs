//! ARVEL API Documentation Generator (`arvel doc`).
//!
//! Strictly obeys `RL-1` (Leaf Compilation): parses ONLY `.arvel.api` interface files and `///`
//! doc comments — NEVER reads `.arvel.impl` function bodies!
//! Emits self-contained static HTML (zero external CDN dependencies) + `search-index.json`.

use arvel_base::{FileId, NodeId};
use arvel_syntax::NodeTag;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct DocItem {
    pub module: String,
    pub kind: &'static str,
    pub name: String,
    pub signature: String,
    pub doc: String,
    pub details: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ModuleDoc {
    pub module_name: String,
    pub file_path: String,
    pub module_doc: String,
    pub items: Vec<DocItem>,
}

#[derive(Clone, Debug)]
pub struct DocBuildReport {
    pub out_dir: PathBuf,
    pub modules_documented: usize,
    pub items_documented: usize,
    pub files_read_impl: usize, // Always 0 (`RL-1` invariant!)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// Collect contiguous `///` or `//` doc comments immediately preceding 0-based `decl_line`.
fn extract_doc_comment(lines: &[&str], decl_line: usize) -> String {
    let mut collected = Vec::new();
    let mut cur = decl_line;
    while cur > 0 {
        cur -= 1;
        let t = lines[cur].trim();
        if let Some(rest) = t.strip_prefix("///") {
            collected.push(rest.trim().to_owned());
        } else if let Some(rest) = t.strip_prefix("//") {
            collected.push(rest.trim().to_owned());
        } else if t.starts_with('@') {
            // Skip attribute line like `@specialize`
            continue;
        } else {
            break;
        }
    }
    collected.reverse();
    collected.join(" ")
}

fn line_index_of_offset(src: &str, byte_off: u32) -> usize {
    let end = (byte_off as usize).min(src.len());
    src.as_bytes()[..end].iter().filter(|&&b| b == b'\n').count()
}

/// Extract structured API documentation from a single `.arvel.api` file.
pub fn extract_api_doc(path: &Path, src: &str) -> Result<ModuleDoc, String> {
    let fname = path.to_string_lossy();
    if fname.ends_with(".arvel.impl") {
        return Err("RL-1 violation: arvel-doc must never read `.arvel.impl` files".into());
    }
    let parsed = arvel_syntax::parse_file(FileId::new(0), src);
    let ast = &parsed.ast;
    let lines: Vec<&str> = src.lines().collect();

    // Extract module name from `api module a::b;`
    let mut module_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("module")
        .trim_end_matches(".arvel")
        .to_owned();
    let mut module_doc = String::new();
    for (idx, line) in lines.iter().enumerate() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("api module ") {
            module_name = rest.trim_end_matches(';').trim().to_owned();
            module_doc = extract_doc_comment(&lines, idx);
            break;
        }
    }

    let mut items = Vec::new();
    if ast.root.is_valid() {
        let meta_s = ast.lhs[ast.root.index()] as usize;
        if meta_s + 5 <= ast.extra_data.len() {
            let decls: Vec<u32> = ast
                .extra_slice(ast.extra_data[meta_s + 3], ast.extra_data[meta_s + 4])
                .to_vec();
            for raw in decls {
                let nid = NodeId::new(raw);
                let idx = nid.index();
                let name = ast.token_slice(src, ast.main_tokens[idx]).to_owned();
                let tok_start = ast.tokens.starts[ast.main_tokens[idx].index()];
                let line_idx = line_index_of_offset(src, tok_start);
                let doc = extract_doc_comment(&lines, line_idx);
                let sig_line = lines.get(line_idx).copied().unwrap_or("").trim().to_owned();

                match ast.tags[idx] {
                    NodeTag::StructDecl => {
                        let ms = ast.lhs[idx] as usize;
                        let fslice = ast.extra_slice(ast.extra_data[ms + 5], ast.extra_data[ms + 6]);
                        let mut details = Vec::new();
                        for &fraw in fslice {
                            let fnid = NodeId::new(fraw);
                            let fline = line_index_of_offset(
                                src,
                                ast.tokens.starts[ast.main_tokens[fnid.index()].index()],
                            );
                            details.push(lines.get(fline).copied().unwrap_or("").trim().to_owned());
                        }
                        items.push(DocItem {
                            module: module_name.clone(),
                            kind: "struct",
                            name,
                            signature: sig_line,
                            doc,
                            details,
                        });
                    }
                    NodeTag::EnumDecl => {
                        let ms = ast.lhs[idx] as usize;
                        let vslice = ast.extra_slice(ast.extra_data[ms + 5], ast.extra_data[ms + 6]);
                        let mut details = Vec::new();
                        for &vraw in vslice {
                            let vnid = NodeId::new(vraw);
                            let vline = line_index_of_offset(
                                src,
                                ast.tokens.starts[ast.main_tokens[vnid.index()].index()],
                            );
                            details.push(lines.get(vline).copied().unwrap_or("").trim().to_owned());
                        }
                        items.push(DocItem {
                            module: module_name.clone(),
                            kind: "enum",
                            name,
                            signature: sig_line,
                            doc,
                            details,
                        });
                    }
                    NodeTag::InterfaceDecl => {
                        items.push(DocItem {
                            module: module_name.clone(),
                            kind: "interface",
                            name,
                            signature: sig_line,
                            doc,
                            details: Vec::new(),
                        });
                    }
                    NodeTag::ConstDecl => {
                        items.push(DocItem {
                            module: module_name.clone(),
                            kind: "const",
                            name,
                            signature: sig_line,
                            doc,
                            details: Vec::new(),
                        });
                    }
                    NodeTag::FnDecl => {
                        items.push(DocItem {
                            module: module_name.clone(),
                            kind: "fn",
                            name,
                            signature: sig_line,
                            doc,
                            details: Vec::new(),
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    Ok(ModuleDoc {
        module_name,
        file_path: path.to_string_lossy().replace('\\', "/"),
        module_doc,
        items,
    })
}

fn collect_api_only(root: &Path, out: &mut Vec<PathBuf>) {
    if root.is_file() {
        if root.to_string_lossy().ends_with(".arvel.api") {
            out.push(root.to_path_buf());
        }
        return;
    }
    let Ok(rd) = fs::read_dir(root) else { return };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if matches!(name, "target" | ".git") {
                continue;
            }
            collect_api_only(&p, out);
        } else if p.to_string_lossy().ends_with(".arvel.api") {
            out.push(p);
        }
    }
}

fn module_slug(name: &str) -> String {
    name.replace("::", "_")
}

fn highlight_conventions(sig: &str) -> String {
    let esc = html_escape(sig);
    esc.replace("let ", "<span class=\"badge badge-let\">let</span> ")
        .replace("inout ", "<span class=\"badge badge-inout\">inout</span> ")
        .replace("sink ", "<span class=\"badge badge-sink\">sink</span> ")
        .replace("yield ", "<span class=\"badge badge-yield\">yield</span> ")
}

const DOC_CSS: &str = r#"
:root { --bg:#0d1117; --fg:#e6edf3; --card:#161b22; --border:#30363d; --accent:#58a6ff; --muted:#8b949e; }
body { font-family: system-ui, -apple-system, sans-serif; background:var(--bg); color:var(--fg); max-width:960px; margin:0 auto; padding:2rem; line-height:1.55; }
a { color:var(--accent); text-decoration:none; } a:hover { text-decoration:underline; }
h1,h2,h3 { border-bottom:1px solid var(--border); padding-bottom:0.3rem; }
.card { background:var(--card); border:1px solid var(--border); border-radius:8px; padding:1rem; margin:0.75rem 0; }
.sig { font-family: ui-monospace, SFMono-Regular, Consolas, monospace; font-size:0.95rem; overflow-x:auto; }
.kind { display:inline-block; font-size:0.75rem; font-weight:700; text-transform:uppercase; padding:2px 6px; border-radius:4px; background:#21262d; color:#79c0ff; margin-right:8px; }
.badge { display:inline-block; padding:1px 5px; border-radius:4px; font-weight:600; font-size:0.85em; }
.badge-let { background:#1f3a5f; color:#79c0ff; }
.badge-inout { background:#5a3e1b; color:#f2cc60; }
.badge-sink { background:#5a1e24; color:#ff7b72; }
.badge-yield { background:#1e4620; color:#7ee787; }
.muted { color:var(--muted); font-size:0.9rem; }
#search { width:100%; padding:0.6rem; border-radius:6px; border:1px solid var(--border); background:var(--card); color:var(--fg); font-size:1rem; margin-bottom:1rem; }
"#;

/// Generate self-contained static HTML documentation + `search-index.json` from `.arvel.api` files.
pub fn generate_docs(input_root: &Path, out_dir: &Path) -> Result<DocBuildReport, String> {
    let mut api_files = Vec::new();
    collect_api_only(input_root, &mut api_files);
    fs::create_dir_all(out_dir).map_err(|e| format!("mkdir {}: {e}", out_dir.display()))?;

    let mut modules = Vec::new();
    for f in &api_files {
        let src = fs::read_to_string(f).map_err(|e| format!("read {}: {e}", f.display()))?;
        modules.push(extract_api_doc(f, &src)?);
    }
    modules.sort_by(|a, b| a.module_name.cmp(&b.module_name));

    let mut total_items = 0usize;
    let mut search_entries = Vec::new();

    for m in &modules {
        let slug = module_slug(&m.module_name);
        let href = format!("{slug}.html");
        let mut html = String::new();
        writeln!(html, "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">").unwrap();
        writeln!(html, "<title>{} — ARVEL API Docs</title><style>{DOC_CSS}</style></head><body>", html_escape(&m.module_name)).unwrap();
        writeln!(html, "<p><a href=\"index.html\">&larr; All Modules</a></p>").unwrap();
        writeln!(html, "<h1>module <code>{}</code></h1>", html_escape(&m.module_name)).unwrap();
        if !m.module_doc.is_empty() {
            writeln!(html, "<p>{}</p>", html_escape(&m.module_doc)).unwrap();
        }
        writeln!(html, "<p class=\"muted\">Source interface: <code>{}</code> (RL-1: `.arvel.api` only)</p>", html_escape(&m.file_path)).unwrap();

        for item in &m.items {
            total_items += 1;
            let anchor = format!("{}-{}", item.kind, item.name);
            writeln!(html, "<div class=\"card\" id=\"{}\">", html_escape(&anchor)).unwrap();
            writeln!(
                html,
                "<div class=\"sig\"><span class=\"kind\">{}</span>{}</div>",
                item.kind,
                highlight_conventions(&item.signature)
            )
            .unwrap();
            if !item.doc.is_empty() {
                writeln!(html, "<p>{}</p>", html_escape(&item.doc)).unwrap();
            }
            if !item.details.is_empty() {
                writeln!(html, "<ul>").unwrap();
                for d in &item.details {
                    writeln!(html, "<li><code>{}</code></li>", html_escape(d)).unwrap();
                }
                writeln!(html, "</ul>").unwrap();
            }
            writeln!(html, "</div>").unwrap();

            search_entries.push(format!(
                "{{\"module\":\"{}\",\"kind\":\"{}\",\"name\":\"{}\",\"signature\":\"{}\",\"doc\":\"{}\",\"href\":\"{}#{}\"}}",
                json_escape(&item.module),
                item.kind,
                json_escape(&item.name),
                json_escape(&item.signature),
                json_escape(&item.doc),
                json_escape(&href),
                json_escape(&anchor),
            ));
        }
        writeln!(html, "</body></html>").unwrap();
        fs::write(out_dir.join(&href), html).map_err(|e| format!("write {href}: {e}"))?;
    }

    // Write `search-index.json`
    let search_json = format!("[\n  {}\n]\n", search_entries.join(",\n  "));
    fs::write(out_dir.join("search-index.json"), &search_json)
        .map_err(|e| format!("write search-index.json: {e}"))?;

    // Write `index.html` with inline search powered by embedded JSON
    let mut index = String::new();
    writeln!(index, "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">").unwrap();
    writeln!(index, "<title>ARVEL API Documentation</title><style>{DOC_CSS}</style></head><body>").unwrap();
    writeln!(index, "<h1>ARVEL API Documentation</h1>").unwrap();
    writeln!(index, "<p class=\"muted\">Generated strictly from <code>.arvel.api</code> interfaces (RL-1 leaf compilation). {} modules, {} documented items.</p>", modules.len(), total_items).unwrap();
    writeln!(index, "<input id=\"search\" type=\"search\" placeholder=\"Search symbols, modules, structs, functions...\" oninput=\"filterDocs(this.value)\">").unwrap();
    writeln!(index, "<div id=\"results\"></div><h2>Modules</h2>").unwrap();
    for m in &modules {
        let slug = module_slug(&m.module_name);
        writeln!(
            index,
            "<div class=\"card\"><a href=\"{slug}.html\"><strong>{}</strong></a> <span class=\"muted\">({} items)</span><p>{}</p></div>",
            html_escape(&m.module_name),
            m.items.len(),
            html_escape(&m.module_doc)
        )
        .unwrap();
    }
    writeln!(
        index,
        "<script>const IDX={search_json};function filterDocs(q){{const r=document.getElementById('results');q=q.trim().toLowerCase();if(!q){{r.innerHTML='';return;}}const m=IDX.filter(x=>(x.name+' '+x.module+' '+x.doc).toLowerCase().includes(q)).slice(0,25);r.innerHTML=m.map(x=>'<div class=\"card\"><span class=\"kind\">'+x.kind+'</span><a href=\"'+x.href+'\">'+x.module+'::'+x.name+'</a></div>').join('');}}</script></body></html>"
    )
    .unwrap();
    fs::write(out_dir.join("index.html"), index).map_err(|e| format!("write index.html: {e}"))?;

    Ok(DocBuildReport {
        out_dir: out_dir.to_path_buf(),
        modules_documented: modules.len(),
        items_documented: total_items,
        files_read_impl: 0,
    })
}
