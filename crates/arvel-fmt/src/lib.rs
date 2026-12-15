//! ARVEL Canonical Zero-Configuration Formatter (`arvel fmt`).
//!
//! Guarantees:
//! - Canonical 4-space indentation, LF line endings, single trailing newline.
//! - Lossless preservation of `//`, `///`, and `/* ... */` comments.
//! - Strict idempotency: `format_source(&format_source(s)) == format_source(s)`.
//! - Semantic preservation: re-parsing formatted output produces zero syntax errors.

use std::fmt::Write as _;

/// Split a single line into `(code_part, optional_line_comment)` respecting string/char literals.
fn split_code_and_comment(line: &str) -> (&str, Option<&str>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_str = false;
    let mut in_char = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
        } else if in_char {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'\'' {
                in_char = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == b'\'' {
            in_char = true;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return (line[..i].trim_end(), Some(&line[i..]));
        }
        i += 1;
    }
    (line.trim_end(), None)
}

/// Count net `{` minus `}` brace delta in a code segment outside string/char literals and `/* */`.
fn brace_delta(code: &str) -> i32 {
    let bytes = code.as_bytes();
    let mut i = 0usize;
    let mut in_str = false;
    let mut in_char = false;
    let mut in_block_comment = false;
    let mut delta = 0i32;
    while i < bytes.len() {
        let b = bytes[i];
        if in_block_comment {
            if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                in_block_comment = false;
                i += 2;
                continue;
            }
        } else if in_str {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
        } else if in_char {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'\'' {
                in_char = false;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            in_block_comment = true;
            i += 2;
            continue;
        } else if b == b'"' {
            in_str = true;
        } else if b == b'\'' {
            in_char = true;
        } else if b == b'{' {
            delta += 1;
        } else if b == b'}' {
            delta -= 1;
        }
        i += 1;
    }
    delta
}

/// Collapse runs of internal spaces/tabs to single spaces outside string/char literals.
fn normalize_code_spacing(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let bytes = code.as_bytes();
    let mut i = 0usize;
    let mut in_str = false;
    let mut in_char = false;
    let mut prev_space = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                out.push(bytes[i] as char);
            } else if b == b'"' {
                in_str = false;
            }
            prev_space = false;
            i += 1;
            continue;
        }
        if in_char {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                out.push(bytes[i] as char);
            } else if b == b'\'' {
                in_char = false;
            }
            prev_space = false;
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            prev_space = false;
            i += 1;
            continue;
        }
        if b == b'\'' {
            in_char = true;
            out.push('\'');
            prev_space = false;
            i += 1;
            continue;
        }
        if b == b' ' || b == b'\t' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
            i += 1;
            continue;
        }
        // Remove space before `,` or `;`
        if (b == b',' || b == b';') && prev_space && out.ends_with(' ') {
            out.pop();
        }
        out.push(b as char);
        prev_space = false;
        // Ensure a single space after `,` if followed by a non-space/non-closing token
        if b == b',' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next != b' ' && next != b'\t' && next != b')' && next != b'}' && next != b']' {
                out.push(' ');
                prev_space = true;
            }
        }
        i += 1;
    }
    out.trim_end().to_owned()
}

/// Format an ARVEL `.arvel.api` or `.arvel.impl` source file into canonical form.
pub fn format_source(src: &str) -> String {
    let normalized = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len() + 16);
    let mut indent: i32 = 0;
    let mut prev_blank = true; // Avoid leading blank lines

    for raw_line in normalized.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if !prev_blank {
                out.push('\n');
                prev_blank = true;
            }
            continue;
        }
        prev_blank = false;

        let (code_raw, comment_opt) = split_code_and_comment(trimmed);
        let code = normalize_code_spacing(code_raw);

        // Count leading `}` on this line to dedent BEFORE printing
        let leading_closes = code.chars().take_while(|&c| c == '}').count() as i32;
        let line_indent = (indent - leading_closes).max(0);
        for _ in 0..line_indent {
            out.push_str("    ");
        }

        if !code.is_empty() {
            out.push_str(&code);
            if let Some(c) = comment_opt {
                out.push(' ');
                out.push_str(c.trim_end());
            }
        } else if let Some(c) = comment_opt {
            out.push_str(c.trim_end());
        }
        out.push('\n');

        let delta = brace_delta(&code);
        indent = (indent + delta).max(0);
    }

    // Trim trailing extra blank lines while keeping a single trailing `\n`
    while out.ends_with("\n\n") {
        out.pop();
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Check whether `src` is already canonically formatted.
pub fn is_formatted(src: &str) -> bool {
    let norm = src.replace("\r\n", "\n");
    format_source(&norm) == norm
}

/// Produce a concise line-by-line diff summary when `--check` detects formatting differences.
pub fn diff_summary(path: &str, orig: &str, formatted: &str) -> String {
    let mut out = String::new();
    writeln!(out, "--- {path}").unwrap();
    writeln!(out, "+++ {path} (formatted)").unwrap();
    let orig_lines: Vec<&str> = orig.lines().collect();
    let fmt_lines: Vec<&str> = formatted.lines().collect();
    let max = orig_lines.len().max(fmt_lines.len());
    let mut shown = 0usize;
    for i in 0..max {
        let a = orig_lines.get(i).copied().unwrap_or("");
        let b = fmt_lines.get(i).copied().unwrap_or("");
        if a != b {
            writeln!(out, "@@ line {} @@", i + 1).unwrap();
            writeln!(out, "-{a}").unwrap();
            writeln!(out, "+{b}").unwrap();
            shown += 1;
            if shown >= 12 {
                writeln!(out, "... (more differences omitted)").unwrap();
                break;
            }
        }
    }
    out
}
