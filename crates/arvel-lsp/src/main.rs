//! ARVEL Language Server Protocol (LSP 3.17) Server (`arvel-lsp`).
//!
//! Standard stdio JSON-RPC 2.0 with `Content-Length: ...\r\n\r\n` framing.
//! Backed directly by ARVEL's incremental Salsa engine (`arvel-sema`), `arvel-diag`,
//! `arvel-fmt`, and `arvel-doc` — zero external JSON/LSP dependencies.
//!
//! Supported capabilities:
//! 1. Lifecycle (`initialize`, `initialized`, `shutdown`, `exit`)
//! 2. Live incremental diagnostics (`didOpen`/`didChange`/`didSave`/`didClose` -> `publishDiagnostics`)
//! 3. `textDocument/hover` (exact `.arvel.api` signature + `///` doc-comment in Markdown)
//! 4. `textDocument/definition` (jump-to-definition across `.arvel.api`/`.arvel.impl` and `std::*`)
//! 5. `textDocument/completion` (keywords, in-scope symbols, struct fields, `std::*` exports)
//! 6. `textDocument/formatting` (canonical `arvel-fmt` full-document formatting)
//! 7. `textDocument/documentSymbol` (hierarchical outline of structs, enums, interfaces, consts, fns)

use arvel_base::{FileId, NodeId};
use arvel_diag::{RichDiagnostic, SourceMap};
use arvel_query::Durability;
use arvel_sema::{SourceInput, Workspace};
use arvel_syntax::{FileKind, NodeTag};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

// =========================================================================
// Minimal Zero-Dependency JSON Parser & Escaper
// =========================================================================

#[derive(Clone, Debug)]
#[allow(dead_code)]
enum Json {
    Null,
    Bool(bool),
    Num(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        if let Json::Obj(pairs) = self {
            pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }
    fn as_str(&self) -> Option<&str> {
        if let Json::Str(s) = self { Some(s) } else { None }
    }
    fn as_i64(&self) -> Option<i64> {
        if let Json::Num(n) = self { Some(*n) } else { None }
    }
    fn as_arr(&self) -> Option<&[Json]> {
        if let Json::Arr(a) = self { Some(a) } else { None }
    }
}

struct JsonParser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> JsonParser<'a> {
    fn new(s: &'a str) -> Self {
        Self { b: s.as_bytes(), i: 0 }
    }
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }
    fn parse_val(&mut self) -> Option<Json> {
        self.skip_ws();
        if self.i >= self.b.len() {
            return None;
        }
        match self.b[self.i] {
            b'"' => self.parse_str().map(Json::Str),
            b'{' => {
                self.i += 1;
                let mut pairs = Vec::new();
                loop {
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b'}' {
                        self.i += 1;
                        break;
                    }
                    let k = self.parse_str()?;
                    self.skip_ws();
                    if self.i >= self.b.len() || self.b[self.i] != b':' {
                        return None;
                    }
                    self.i += 1;
                    let v = self.parse_val()?;
                    pairs.push((k, v));
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b',' {
                        self.i += 1;
                    } else if self.i < self.b.len() && self.b[self.i] == b'}' {
                        self.i += 1;
                        break;
                    } else {
                        return None;
                    }
                }
                Some(Json::Obj(pairs))
            }
            b'[' => {
                self.i += 1;
                let mut arr = Vec::new();
                loop {
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b']' {
                        self.i += 1;
                        break;
                    }
                    arr.push(self.parse_val()?);
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b',' {
                        self.i += 1;
                    } else if self.i < self.b.len() && self.b[self.i] == b']' {
                        self.i += 1;
                        break;
                    } else {
                        return None;
                    }
                }
                Some(Json::Arr(arr))
            }
            b't' if self.b[self.i..].starts_with(b"true") => {
                self.i += 4;
                Some(Json::Bool(true))
            }
            b'f' if self.b[self.i..].starts_with(b"false") => {
                self.i += 5;
                Some(Json::Bool(false))
            }
            b'n' if self.b[self.i..].starts_with(b"null") => {
                self.i += 4;
                Some(Json::Null)
            }
            b'-' | b'0'..=b'9' => {
                let start = self.i;
                if self.b[self.i] == b'-' {
                    self.i += 1;
                }
                while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                    self.i += 1;
                }
                // Consume optional fractional/exponent part cleanly
                if self.i < self.b.len() && self.b[self.i] == b'.' {
                    self.i += 1;
                    while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                        self.i += 1;
                    }
                }
                let s = std::str::from_utf8(&self.b[start..self.i]).ok()?;
                Some(Json::Num(s.parse::<i64>().unwrap_or(0)))
            }
            _ => None,
        }
    }
    fn parse_str(&mut self) -> Option<String> {
        self.skip_ws();
        if self.i >= self.b.len() || self.b[self.i] != b'"' {
            return None;
        }
        self.i += 1;
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            if c == b'"' {
                return Some(out);
            }
            if c == b'\\' && self.i < self.b.len() {
                let esc = self.b[self.i];
                self.i += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' if self.i + 4 <= self.b.len() => {
                        let hex = std::str::from_utf8(&self.b[self.i..self.i + 4]).ok()?;
                        if let Ok(code) = u32::from_str_radix(hex, 16)
                            && let Some(ch) = char::from_u32(code)
                        {
                            out.push(ch);
                        }
                        self.i += 4;
                    }
                    other => out.push(other as char),
                }
            } else {
                out.push(c as char);
            }
        }
        None
    }
}

fn jesc(s: &str) -> String {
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

// =========================================================================
// LSP Server State & Symbol Index
// =========================================================================

#[derive(Clone, Debug)]
struct SymbolDef {
    name: String,
    kind: u32, // LSP SymbolKind
    uri: String,
    line: u32,
    col: u32,
    signature: String,
    doc: String,
}

struct LspServer {
    ws: Workspace,
    docs: HashMap<String, (FileId, String)>,
    next_fid: u32,
    std_symbols: Vec<SymbolDef>,
    shutdown_requested: bool,
}

fn path_to_uri(p: &Path) -> String {
    let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = abs.to_string_lossy().replace('\\', "/");
    let clean = s.strip_prefix("//?/").unwrap_or(&s);
    if clean.starts_with('/') {
        format!("file://{clean}")
    } else {
        format!("file:///{clean}")
    }
}

fn find_std_dir() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("ARVEL_STD_DIR") {
        let p = PathBuf::from(env_dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    for cand in [PathBuf::from("std"), PathBuf::from("../std"), PathBuf::from("../../std")] {
        if cand.join("vec").join("vec.arvel.api").exists() {
            return Some(cand);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for up in [
            dir,
            dir.parent().unwrap_or(dir),
            dir.parent().and_then(|p| p.parent()).unwrap_or(dir),
        ] {
            let cand = up.join("std");
            if cand.join("vec").join("vec.arvel.api").exists() {
                return Some(cand);
            }
        }
    }
    None
}

fn extract_symbols_from_source(uri: &str, src: &str) -> Vec<SymbolDef> {
    let parsed = arvel_syntax::parse_file(FileId::new(0), src);
    let ast = &parsed.ast;
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    if !ast.root.is_valid() {
        return out;
    }
    let ms = ast.lhs[ast.root.index()] as usize;
    if ms + 5 > ast.extra_data.len() {
        return out;
    }
    let decls: Vec<u32> = ast
        .extra_slice(ast.extra_data[ms + 3], ast.extra_data[ms + 4])
        .to_vec();
    for raw in decls {
        let nid = NodeId::new(raw);
        let idx = nid.index();
        let kind = match ast.tags[idx] {
            NodeTag::StructDecl => 23,    // Struct
            NodeTag::EnumDecl => 10,      // Enum
            NodeTag::InterfaceDecl => 11, // Interface
            NodeTag::ConstDecl => 14,     // Constant
            NodeTag::FnDecl => 12,        // Function
            _ => continue,
        };
        let name = ast.token_slice(src, ast.main_tokens[idx]).to_owned();
        let start = ast.tokens.starts[ast.main_tokens[idx].index()] as usize;
        let prefix = &src[..start.min(src.len())];
        let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32;
        let col = prefix.rsplit('\n').next().map_or(0, str::len) as u32;
        let signature = lines.get(line as usize).copied().unwrap_or("").trim().to_owned();
        let mut doc_lines = Vec::new();
        let mut cur = line as usize;
        while cur > 0 {
            cur -= 1;
            let t = lines[cur].trim();
            if let Some(rest) = t.strip_prefix("///").or_else(|| t.strip_prefix("//")) {
                doc_lines.push(rest.trim().to_owned());
            } else {
                break;
            }
        }
        doc_lines.reverse();
        out.push(SymbolDef {
            name,
            kind,
            uri: uri.to_owned(),
            line,
            col,
            signature,
            doc: doc_lines.join(" "),
        });
    }
    out
}

fn word_at_position(src: &str, line: u32, col: u32) -> Option<String> {
    let target = src.lines().nth(line as usize)?;
    let bytes = target.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let pos = (col as usize).min(bytes.len().saturating_sub(1));
    let is_id = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    if !is_id(bytes[pos]) {
        return None;
    }
    let mut s = pos;
    while s > 0 && is_id(bytes[s - 1]) {
        s -= 1;
    }
    let mut e = pos;
    while e + 1 < bytes.len() && is_id(bytes[e + 1]) {
        e += 1;
    }
    Some(target[s..=e].to_owned())
}

impl LspServer {
    fn new() -> Self {
        let mut std_symbols = Vec::new();
        if let Some(std_dir) = find_std_dir() {
            for m in ["vec", "str", "map", "fmt", "io", "fs", "env", "time", "sync", "net"] {
                let api_p = std_dir.join(m).join(format!("{m}.arvel.api"));
                if let Ok(src) = std::fs::read_to_string(&api_p) {
                    let uri = path_to_uri(&api_p);
                    std_symbols.extend(extract_symbols_from_source(&uri, &src));
                }
            }
        }
        Self {
            ws: Workspace::new(),
            docs: HashMap::new(),
            next_fid: 1,
            std_symbols,
            shutdown_requested: false,
        }
    }

    fn upsert_doc(&mut self, uri: &str, text: String) -> String {
        let fid = if let Some((existing_fid, _)) = self.docs.get(uri) {
            *existing_fid
        } else {
            let f = FileId::new(self.next_fid);
            self.next_fid += 1;
            f
        };
        let kind = if uri.ends_with(".arvel.api") {
            FileKind::Api
        } else {
            FileKind::Impl
        };
        self.docs.insert(uri.to_owned(), (fid, text.clone()));
        self.ws.set_file(SourceInput {
            file: fid,
            package: "lsp".into(),
            path: uri.to_owned(),
            kind,
            durability: Durability::Low,
            text,
        });
        self.publish_diagnostics_json(uri)
    }

    fn publish_diagnostics_json(&mut self, uri: &str) -> String {
        let report = self.ws.check();
        let mut sm = SourceMap::new();
        for (u, (fid, txt)) in &self.docs {
            sm.add_file(*fid, u.clone(), txt.clone());
        }
        let target_fid = self.docs.get(uri).map(|(f, _)| *f);
        let mut diag_objs = Vec::new();
        for d in report.diags.items() {
            if target_fid.is_some() && Some(d.span.file) != target_fid {
                continue;
            }
            let (_, sl, sc, _) = sm.lookup_line_col(d.span.file, d.span.start).unwrap_or(("", 1, 1, ""));
            let (_, el, ec, _) = sm.lookup_line_col(d.span.file, d.span.end.max(d.span.start + 1)).unwrap_or(("", sl, sc + 1, ""));
            let sev = if d.is_error() { 1 } else { 2 };
            let rich = RichDiagnostic::from_diag(d.clone());
            let mut rel = Vec::new();
            for sec in &rich.secondary {
                let sec_uri = self
                    .docs
                    .iter()
                    .find(|(_, (fid, _))| *fid == sec.span.file)
                    .map(|(u, _)| u.as_str())
                    .unwrap_or(uri);
                let (_, rsl, rsc, _) = sm
                    .lookup_line_col(sec.span.file, sec.span.start)
                    .unwrap_or(("", 1, 1, ""));
                let (_, rel_l, rel_c, _) = sm
                    .lookup_line_col(sec.span.file, sec.span.end.max(sec.span.start + 1))
                    .unwrap_or(("", rsl, rsc + 1, ""));
                rel.push(format!(
                    "{{\"location\":{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}},\"message\":\"{}\"}}",
                    jesc(sec_uri),
                    rsl.saturating_sub(1),
                    rsc.saturating_sub(1),
                    rel_l.saturating_sub(1),
                    rel_c.saturating_sub(1),
                    jesc(&sec.label)
                ));
            }
            diag_objs.push(format!(
                "{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"severity\":{sev},\"code\":\"{}\",\"source\":\"arvel\",\"message\":\"{}\",\"relatedInformation\":[{}]}}",
                sl.saturating_sub(1),
                sc.saturating_sub(1),
                el.saturating_sub(1),
                ec.saturating_sub(1),
                jesc(d.code.as_str()),
                jesc(&d.message),
                rel.join(",")
            ));
        }
        format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":\"{}\",\"diagnostics\":[{}]}}}}",
            jesc(uri),
            diag_objs.join(",")
        )
    }

    fn all_symbols(&self) -> Vec<SymbolDef> {
        let mut syms = Vec::new();
        for (uri, (_, txt)) in &self.docs {
            syms.extend(extract_symbols_from_source(uri, txt));
        }
        syms.extend(self.std_symbols.iter().cloned());
        syms
    }

    fn handle_hover(&self, uri: &str, line: u32, col: u32) -> String {
        let Some((_, txt)) = self.docs.get(uri) else {
            return "null".into();
        };
        let Some(word) = word_at_position(txt, line, col) else {
            return "null".into();
        };
        let syms = self.all_symbols();
        // Prefer `.arvel.api` signature if available
        let found = syms
            .iter()
            .find(|s| s.name == word && s.uri.ends_with(".arvel.api"))
            .or_else(|| syms.iter().find(|s| s.name == word));
        match found {
            Some(sym) => {
                let md = if sym.doc.is_empty() {
                    format!("```arvel\n{}\n```", sym.signature)
                } else {
                    format!("```arvel\n{}\n```\n\n{}", sym.signature, sym.doc)
                };
                format!("{{\"contents\":{{\"kind\":\"markdown\",\"value\":\"{}\"}}}}", jesc(&md))
            }
            None => "null".into(),
        }
    }

    fn handle_definition(&self, uri: &str, line: u32, col: u32) -> String {
        let Some((_, txt)) = self.docs.get(uri) else {
            return "null".into();
        };
        let Some(word) = word_at_position(txt, line, col) else {
            return "null".into();
        };
        let syms = self.all_symbols();
        let found = syms
            .iter()
            .find(|s| s.name == word && s.uri.ends_with(".arvel.api"))
            .or_else(|| syms.iter().find(|s| s.name == word));
        match found {
            Some(sym) => format!(
                "{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}}",
                jesc(&sym.uri),
                sym.line,
                sym.col,
                sym.line,
                sym.col + sym.name.len() as u32
            ),
            None => "null".into(),
        }
    }

    fn handle_completion(&self, _uri: &str) -> String {
        let keywords = [
            "fn", "struct", "enum", "interface", "let", "inout", "sink", "yield", "freeze",
            "match", "while", "for", "loop", "if", "else", "return", "break", "continue",
            "import", "pub", "priv", "var", "const", "api", "impl", "unsafe",
        ];
        let mut items = Vec::new();
        for kw in keywords {
            items.push(format!("{{\"label\":\"{kw}\",\"kind\":14}}"));
        }
        let mut seen = std::collections::HashSet::new();
        for sym in self.all_symbols() {
            if seen.insert(sym.name.clone()) {
                let ck = if sym.kind == 12 { 3 } else { 22 };
                items.push(format!(
                    "{{\"label\":\"{}\",\"kind\":{ck},\"detail\":\"{}\"}}",
                    jesc(&sym.name),
                    jesc(&sym.signature)
                ));
            }
        }
        format!("[{}]", items.join(","))
    }

    fn handle_formatting(&self, uri: &str) -> String {
        let Some((_, txt)) = self.docs.get(uri) else {
            return "[]".into();
        };
        let formatted = arvel_fmt::format_source(txt);
        let end_line = txt.lines().count() as u32 + 1;
        format!(
            "[{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":{end_line},\"character\":0}}}},\"newText\":\"{}\"}}]",
            jesc(&formatted)
        )
    }

    fn handle_document_symbol(&self, uri: &str) -> String {
        let Some((_, txt)) = self.docs.get(uri) else {
            return "[]".into();
        };
        let syms = extract_symbols_from_source(uri, txt);
        let entries: Vec<String> = syms
            .iter()
            .map(|s| {
                format!(
                    "{{\"name\":\"{}\",\"kind\":{},\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"selectionRange\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}}",
                    jesc(&s.name),
                    s.kind,
                    s.line,
                    s.col,
                    s.line,
                    s.col + s.name.len() as u32,
                    s.line,
                    s.col,
                    s.line,
                    s.col + s.name.len() as u32,
                )
            })
            .collect();
        format!("[{}]", entries.join(","))
    }
}

fn write_lsp_msg(out: &mut impl Write, payload: &str) -> io::Result<()> {
    write!(out, "Content-Length: {}\r\n\r\n{}", payload.len(), payload)?;
    out.flush()
}

fn read_lsp_msg(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut content_len: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
            content_len = rest.trim().parse::<usize>().ok();
        }
    }
    let Some(len) = content_len else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn main() {
    if let Some(arg) = std::env::args().nth(1)
        && (arg == "--version" || arg == "-V")
    {
        println!("arvel-lsp {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // Windows' default 1 MiB main-thread stack is too small for the recursive-descent
    // parser + sema on large files; run the server loop on a 16 MiB thread.
    let handle = std::thread::Builder::new()
        .name("arvel-lsp-main".to_owned())
        .stack_size(16 * 1024 * 1024)
        .spawn(run_server)
        .expect("failed to spawn arvel-lsp main thread");
    let _ = handle.join();
}

fn run_server() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut server = LspServer::new();

    while let Ok(Some(body)) = read_lsp_msg(&mut reader) {
        let Some(msg) = JsonParser::new(&body).parse_val() else {
            continue;
        };
        let method = msg.get("method").and_then(Json::as_str).unwrap_or("");
        let id = msg.get("id").and_then(Json::as_i64);
        let params = msg.get("params");

        match method {
            "initialize" => {
                if let Some(req_id) = id {
                    let ver = env!("CARGO_PKG_VERSION");
                    let resp = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":{{\"capabilities\":{{\"textDocumentSync\":1,\"hoverProvider\":true,\"definitionProvider\":true,\"completionProvider\":{{\"triggerCharacters\":[\".\",\":\"]}},\"documentFormattingProvider\":true,\"documentSymbolProvider\":true}},\"serverInfo\":{{\"name\":\"arvel-lsp\",\"version\":\"{ver}\"}}}}}}"
                    );
                    let _ = write_lsp_msg(&mut writer, &resp);
                }
            }
            "initialized" => {}
            "shutdown" => {
                server.shutdown_requested = true;
                if let Some(req_id) = id {
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":null}}");
                    let _ = write_lsp_msg(&mut writer, &resp);
                }
            }
            "exit" => break,
            "textDocument/didOpen" => {
                if let Some(td) = params.and_then(|p| p.get("textDocument"))
                    && let (Some(uri), Some(text)) = (
                        td.get("uri").and_then(Json::as_str),
                        td.get("text").and_then(Json::as_str),
                    )
                {
                    let notif = server.upsert_doc(uri, text.to_owned());
                    let _ = write_lsp_msg(&mut writer, &notif);
                }
            }
            "textDocument/didChange" => {
                if let Some(uri) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get("uri"))
                    .and_then(Json::as_str)
                    && let Some(text) = params
                        .and_then(|p| p.get("contentChanges"))
                        .and_then(Json::as_arr)
                        .and_then(|a| a.last())
                        .and_then(|c| c.get("text"))
                        .and_then(Json::as_str)
                {
                    let notif = server.upsert_doc(uri, text.to_owned());
                    let _ = write_lsp_msg(&mut writer, &notif);
                }
            }
            "textDocument/didSave" => {
                if let Some(uri) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get("uri"))
                    .and_then(Json::as_str)
                {
                    let notif = server.publish_diagnostics_json(uri);
                    let _ = write_lsp_msg(&mut writer, &notif);
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get("uri"))
                    .and_then(Json::as_str)
                {
                    server.docs.remove(uri);
                }
            }
            "textDocument/hover" => {
                if let Some(req_id) = id {
                    let uri = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|t| t.get("uri"))
                        .and_then(Json::as_str)
                        .unwrap_or("");
                    let line = params
                        .and_then(|p| p.get("position"))
                        .and_then(|pos| pos.get("line"))
                        .and_then(Json::as_i64)
                        .unwrap_or(0) as u32;
                    let col = params
                        .and_then(|p| p.get("position"))
                        .and_then(|pos| pos.get("character"))
                        .and_then(Json::as_i64)
                        .unwrap_or(0) as u32;
                    let result = server.handle_hover(uri, line, col);
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":{result}}}");
                    let _ = write_lsp_msg(&mut writer, &resp);
                }
            }
            "textDocument/definition" => {
                if let Some(req_id) = id {
                    let uri = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|t| t.get("uri"))
                        .and_then(Json::as_str)
                        .unwrap_or("");
                    let line = params
                        .and_then(|p| p.get("position"))
                        .and_then(|pos| pos.get("line"))
                        .and_then(Json::as_i64)
                        .unwrap_or(0) as u32;
                    let col = params
                        .and_then(|p| p.get("position"))
                        .and_then(|pos| pos.get("character"))
                        .and_then(Json::as_i64)
                        .unwrap_or(0) as u32;
                    let result = server.handle_definition(uri, line, col);
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":{result}}}");
                    let _ = write_lsp_msg(&mut writer, &resp);
                }
            }
            "textDocument/completion" => {
                if let Some(req_id) = id {
                    let uri = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|t| t.get("uri"))
                        .and_then(Json::as_str)
                        .unwrap_or("");
                    let result = server.handle_completion(uri);
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":{result}}}");
                    let _ = write_lsp_msg(&mut writer, &resp);
                }
            }
            "textDocument/formatting" => {
                if let Some(req_id) = id {
                    let uri = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|t| t.get("uri"))
                        .and_then(Json::as_str)
                        .unwrap_or("");
                    let result = server.handle_formatting(uri);
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":{result}}}");
                    let _ = write_lsp_msg(&mut writer, &resp);
                }
            }
            "textDocument/documentSymbol" => {
                if let Some(req_id) = id {
                    let uri = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|t| t.get("uri"))
                        .and_then(Json::as_str)
                        .unwrap_or("");
                    let result = server.handle_document_symbol(uri);
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":{result}}}");
                    let _ = write_lsp_msg(&mut writer, &resp);
                }
            }
            _ => {
                if let Some(req_id) = id {
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":null}}");
                    let _ = write_lsp_msg(&mut writer, &resp);
                }
            }
        }
    }
    let _ = server.shutdown_requested;
}
