//! Rust/Elm-Grade Multi-Line Source-Span Diagnostics (`V3-BATCH-1`).
//!
//! Strictly preserves `INV-07` (`TokenList` 5 B/token, `Ast` 13 B/node):
//! 1-based `(line, col)` and source snippets are computed LAZILY ONLY when rendering an error.
//! Supports ANSI color (`--color=auto|always|never`), secondary spans, actionable `help:` hints,
//! and machine-readable `--error-format=json` (LSP-ready for `V3-BATCH-3`).

use arvel_base::{DiagCode, Diagnostic, FileId, Severity, Span};
use rustc_hash::FxHashMap;
use std::fmt::Write;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColorMode {
    Auto,
    Always,
    Never,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ErrorFormat {
    Human,
    Json,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondarySpan {
    pub span: Span,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RichDiagnostic {
    pub diag: Diagnostic,
    pub primary_label: Option<String>,
    pub secondary: Vec<SecondarySpan>,
    pub note: Option<String>,
    pub help: Option<String>,
}

impl RichDiagnostic {
    pub fn from_diag(diag: Diagnostic) -> Self {
        let help = default_help_for(diag.code).map(str::to_owned);
        let secondary = diag
            .related
            .iter()
            .map(|r| SecondarySpan {
                span: r.span,
                label: r.label.clone(),
            })
            .collect();
        Self {
            diag,
            primary_label: None,
            secondary,
            note: None,
            help,
        }
    }

    pub fn with_primary_label(mut self, label: impl Into<String>) -> Self {
        self.primary_label = Some(label.into());
        self
    }

    pub fn with_secondary(mut self, span: Span, label: impl Into<String>) -> Self {
        self.secondary.push(SecondarySpan {
            span,
            label: label.into(),
        });
        self
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }
}

/// Lazy source file registry for diagnostic rendering (zero cost on the hot happy path).
#[derive(Clone, Debug, Default)]
pub struct SourceMap {
    files: FxHashMap<FileId, (String, String)>,
}

impl SourceMap {
    pub fn new() -> Self {
        Self {
            files: FxHashMap::default(),
        }
    }

    pub fn add_file(&mut self, id: FileId, path: impl Into<String>, text: impl Into<String>) {
        self.files.insert(id, (path.into(), text.into()));
    }

    /// Lazily compute 1-based `(line, col)` and the full line slice for `byte_offset`.
    pub fn lookup_line_col(&self, file: FileId, byte_offset: u32) -> Option<(&str, usize, usize, &str)> {
        let (path, text) = self.files.get(&file)?;
        let off = (byte_offset as usize).min(text.len());
        let mut line_no = 1usize;
        let mut line_start = 0usize;
        for (i, b) in text.as_bytes().iter().enumerate() {
            if i == off {
                break;
            }
            if *b == b'\n' {
                line_no += 1;
                line_start = i + 1;
            }
        }
        let line_end = text[line_start..]
            .find('\n')
            .map(|rel| line_start + rel)
            .unwrap_or(text.len());
        let line_str = text[line_start..line_end].trim_end_matches('\r');
        let col = off.saturating_sub(line_start) + 1;
        Some((path.as_str(), line_no, col, line_str))
    }
}

/// Actionable built-in `help:` hints for every canonical ARVEL diagnostic family.
pub const fn default_help_for(code: DiagCode) -> Option<&'static str> {
    match code {
        DiagCode::ESyn001 => Some("wrap the body in braces `{ ... }`; ARVEL forbids braceless control flow (`INV-04`)"),
        DiagCode::ESyn002 => Some("use square brackets `[T]` for generic parameters and type arguments (`P-05`)"),
        DiagCode::ESyn003 => Some("check syntax around this token; module paths use `::` separators"),
        DiagCode::ESyn004 => Some("import symbols explicitly via `import pkg::mod::{Sym};`; wildcard imports are forbidden (`P-07`)"),
        DiagCode::ESyn005 => Some("add an explicit type annotation on top-level declarations (`INV-06`)"),
        DiagCode::ESyn006 => Some("bind dotted freeze paths with `freeze (place as alias) { ... }`"),
        DiagCode::EMod001 => Some("import the public interface from the `.arvel.api` module instead of `.arvel.impl` (`P-10`)"),
        DiagCode::EMod002 => Some("move non-`@specialize` function bodies to the matching `.arvel.impl` file (`INV-05`)"),
        DiagCode::EMod003 => Some("implement interfaces only in the package defining the interface or the target type (`P-09`)"),
        DiagCode::EMod004 => Some("declare `pub`/`pkg` types, constants, and interfaces in `.arvel.api`"),
        DiagCode::EMod005 => Some("move `priv` helpers into the module's `.arvel.impl` file"),
        DiagCode::EMod006 => Some("`@specialize` bodies in `.arvel.api` may only reference `.arvel.api` symbols"),
        DiagCode::EMod007 => Some("add a matching declaration in `.arvel.api` or mark this helper `priv fn`"),
        DiagCode::ERes001 => Some("rename one of the conflicting imports with `as Alias`"),
        DiagCode::EConst001 => Some("`const` expressions must be pure and cannot call runtime functions (`INV-06`)"),
        DiagCode::EConst002 => Some("break the cyclic `const` dependency or check for constant overflow"),
        DiagCode::EDrv001 => Some("remove `@derive(Copy)` or replace non-Copy fields with Copy types"),
        DiagCode::EDrv002 => Some("supported `@derive` interfaces are `Eq`, `Hash`, `Debug`, `Clone`, and `Copy`"),
        DiagCode::ETyp001 => Some("return an owned value or `Handle[T]` instead of letting a local region type escape"),
        DiagCode::ETyp002 => Some("add a local type annotation (`let x: Type = ...;`) to resolve inference"),
        DiagCode::ETyp003 => Some("ensure types and `freeze` arena brands match"),
        DiagCode::ETyp004 => Some("break the recursive type using `Arena[T]`/`Handle[T]` or `Shared[T]`"),
        DiagCode::EMem001 => Some("value was moved via `sink`; pass `let` to borrow or clone before moving"),
        DiagCode::EMem002 => Some("reinitialize the `inout` parameter before returning"),
        DiagCode::EMem003 => Some("pass disjoint fields (e.g., `inout s.a, inout s.b`) or use `Arena.with2_mut(h1, h2)`"),
        DiagCode::EMem004 => Some("store a `Handle[T]` or owned value instead of a second-class `yield` projection"),
        DiagCode::EMem005 => Some("second-class `yield` projections cannot outlive their source lexical scope"),
        DiagCode::EMem006 => Some("transfer ownership via `sink`, share read-only via `freeze`, or opt into `Shared[T]`"),
        DiagCode::EMem007 => Some("bind projections only to inner lexical scopes"),
        DiagCode::EMem008 => Some("perform arena mutations outside the `freeze (arena as ro) { ... }` block"),
        DiagCode::EMem009 => Some("use MVS values or `Arena[T]`/`Handle[T]` inside `@no_rc` functions"),
        DiagCode::EMem010 => Some("replace one back-edge with `Weak[T]` or use `Arena[T]`/`Handle[T]`"),
        DiagCode::WMem001 => Some("consider `Weak[T]` or `Arena[T]`/`Handle[T]` to avoid strong reference cycles"),
    }
}

fn use_ansi(mode: ColorMode) -> bool {
    match mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => false, // deterministic non-TTY default
    }
}

/// Render a `RichDiagnostic` in Rust/Elm-grade multi-line human format.
pub fn render_human(rd: &RichDiagnostic, sm: &SourceMap, color: ColorMode) -> String {
    let ansi = use_ansi(color);
    let (red, blue, cyan, bold, reset) = if ansi {
        ("\x1b[1;31m", "\x1b[1;34m", "\x1b[1;36m", "\x1b[1m", "\x1b[0m")
    } else {
        ("", "", "", "", "")
    };
    let sev = match rd.diag.code.severity() {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    let mut out = String::new();
    writeln!(
        out,
        "{red}{sev}[{}]{reset}{bold}: {}{reset}",
        rd.diag.code, rd.diag.message
    )
    .unwrap();

    if let Some((path, line, col, src_line)) = sm.lookup_line_col(rd.diag.span.file, rd.diag.span.start) {
        let gwidth = line.to_string().len().max(1);
        let pad = " ".repeat(gwidth);
        writeln!(out, "{pad}{blue}-->{reset} {path}:{line}:{col}").unwrap();
        writeln!(out, "{pad} {blue}|{reset}").unwrap();
        writeln!(out, "{blue}{line:>gwidth$} |{reset} {src_line}").unwrap();

        let span_len = rd.diag.span.end.saturating_sub(rd.diag.span.start).max(1) as usize;
        let caret_pad = " ".repeat(col.saturating_sub(1));
        let carets = "^".repeat(span_len.min(src_line.len().saturating_sub(col.saturating_sub(1)).max(1)));
        if let Some(ref plabel) = rd.primary_label {
            writeln!(out, "{pad} {blue}|{reset} {caret_pad}{red}{carets} {plabel}{reset}").unwrap();
        } else {
            writeln!(out, "{pad} {blue}|{reset} {caret_pad}{red}{carets}{reset}").unwrap();
        }

        // Render secondary spans
        for sec in &rd.secondary {
            if let Some((spath, sline, scol, ssrc)) = sm.lookup_line_col(sec.span.file, sec.span.start) {
                let slen = sec.span.end.saturating_sub(sec.span.start).max(1) as usize;
                let spad = " ".repeat(scol.saturating_sub(1));
                let dashes = "-".repeat(slen.min(ssrc.len().saturating_sub(scol.saturating_sub(1)).max(1)));
                if spath == path && sline == line {
                    writeln!(out, "{pad} {blue}|{reset} {spad}{blue}{dashes} {}{reset}", sec.label).unwrap();
                } else {
                    writeln!(out, "{pad} {blue}:::{reset} {spath}:{sline}:{scol}").unwrap();
                    writeln!(out, "{blue}{sline:>gwidth$} |{reset} {ssrc}").unwrap();
                    writeln!(out, "{pad} {blue}|{reset} {spad}{blue}{dashes} {}{reset}", sec.label).unwrap();
                }
            }
        }
        writeln!(out, "{pad} {blue}|{reset}").unwrap();
    }

    if let Some(ref note) = rd.note {
        writeln!(out, " = {bold}note{reset}: {note}").unwrap();
    }
    if let Some(ref help) = rd.help {
        writeln!(out, " = {cyan}help{reset}: {help}").unwrap();
    }
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

/// Render a `RichDiagnostic` as a single machine-readable JSON object (LSP-ready).
pub fn render_json(rd: &RichDiagnostic, sm: &SourceMap) -> String {
    let sev = match rd.diag.code.severity() {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    let (file, line, col) = sm
        .lookup_line_col(rd.diag.span.file, rd.diag.span.start)
        .map(|(p, l, c, _)| (p, l, c))
        .unwrap_or(("<unknown>", 0, 0));

    let mut sec_json = String::from("[");
    for (idx, sec) in rd.secondary.iter().enumerate() {
        if idx > 0 {
            sec_json.push(',');
        }
        let (sf, sl, sc) = sm
            .lookup_line_col(sec.span.file, sec.span.start)
            .map(|(p, l, c, _)| (p, l, c))
            .unwrap_or(("<unknown>", 0, 0));
        write!(
            sec_json,
            "{{\"file\":\"{}\",\"line\":{},\"col\":{},\"start\":{},\"end\":{},\"label\":\"{}\"}}",
            json_escape(sf),
            sl,
            sc,
            sec.span.start,
            sec.span.end,
            json_escape(&sec.label)
        )
        .unwrap();
    }
    sec_json.push(']');

    let help_field = match &rd.help {
        Some(h) => format!("\"{}\"", json_escape(h)),
        None => "null".to_owned(),
    };
    let note_field = match &rd.note {
        Some(n) => format!("\"{}\"", json_escape(n)),
        None => "null".to_owned(),
    };

    format!(
        "{{\"severity\":\"{}\",\"code\":\"{}\",\"message\":\"{}\",\"file\":\"{}\",\"line\":{},\"col\":{},\"span_start\":{},\"span_end\":{},\"secondary\":{},\"note\":{},\"help\":{}}}",
        sev,
        rd.diag.code,
        json_escape(&rd.diag.message),
        json_escape(file),
        line,
        col,
        rd.diag.span.start,
        rd.diag.span.end,
        sec_json,
        note_field,
        help_field
    )
}

pub fn render(rd: &RichDiagnostic, sm: &SourceMap, fmt: ErrorFormat, color: ColorMode) -> String {
    match fmt {
        ErrorFormat::Human => render_human(rd, sm, color),
        ErrorFormat::Json => render_json(rd, sm),
    }
}
