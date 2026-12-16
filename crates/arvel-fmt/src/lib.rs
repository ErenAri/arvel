//! ARVEL Canonical Zero-Configuration Token-Stream Formatter (`arvel fmt`).
//!
//! Guarantees:
//! - True token-stream canonical spacing around arrows (`->`, `=>`), braces (`{`, `}`, `.{`),
//!   colons, commas, semicolons, binary & assignment operators (including wrapping `+%`/`-%`/`*%`
//!   and saturating `+|`/`-|`/`*|`), while keeping unary `-x`/`!x`, paths `::`, generics `::[T]`,
//!   struct literals `Point.{ x: 1, y: 2 }`, and field access `p.x` tight.
//! - Canonical 4-space indentation, LF line endings, single trailing newline.
//! - Lossless preservation of `//`, `///`, and nested `/* ... */` comments and string/char literals.
//! - Strict idempotency: `format_source(&format_source(s)) == format_source(s)`.
//! - Semantic preservation: re-parsing formatted output produces zero syntax errors.

use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind {
    Newline,
    LineComment,
    BlockComment,
    Word,    // identifier or keyword
    Number,  // integer or float literal
    StrLit,  // normal or raw string literal
    CharLit, // char literal
    Punct,   // operator or delimiter
}

#[derive(Debug, Clone)]
struct Tok<'a> {
    kind: TokKind,
    text: &'a str,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Lossless tokenizer preserving comments (including nested `/* ... */`), literals,
/// newlines, and multi-character ARVEL operators.
fn tokenize(src: &str) -> Vec<Tok<'_>> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::with_capacity(len / 4 + 16);

    while i < len {
        let b = bytes[i];
        // Horizontal whitespace: skip
        if b == b' ' || b == b'\t' {
            i += 1;
            continue;
        }
        // Newline
        if b == b'\n' {
            out.push(Tok {
                kind: TokKind::Newline,
                text: "\n",
            });
            i += 1;
            continue;
        }
        // Line comment (`//` or `///`)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(Tok {
                kind: TokKind::LineComment,
                text: src[start..i].trim_end(),
            });
            continue;
        }
        // Nested block comment (`/* ... */`)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut depth = 1u32;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(Tok {
                kind: TokKind::BlockComment,
                text: &src[start..i],
            });
            continue;
        }
        // Raw string literal: r#"..."# or r"..."
        if b == b'r' && i + 1 < len && (bytes[i + 1] == b'#' || bytes[i + 1] == b'"') {
            let start = i;
            let mut j = i + 1;
            let mut hashes = 0usize;
            while j < len && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < len && bytes[j] == b'"' {
                j += 1;
                while j < len {
                    if bytes[j] == b'"' {
                        let mut k = j + 1;
                        let mut h = 0usize;
                        while h < hashes && k < len && bytes[k] == b'#' {
                            h += 1;
                            k += 1;
                        }
                        if h == hashes {
                            j = k;
                            break;
                        }
                    }
                    j += 1;
                }
                out.push(Tok {
                    kind: TokKind::StrLit,
                    text: &src[start..j],
                });
                i = j;
                continue;
            }
        }
        // Standard string literal
        if b == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            out.push(Tok {
                kind: TokKind::StrLit,
                text: &src[start..i],
            });
            continue;
        }
        // Char literal
        if b == b'\'' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == b'\'' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            out.push(Tok {
                kind: TokKind::CharLit,
                text: &src[start..i],
            });
            continue;
        }
        // Number literal (hex/bin/oct/dec/float)
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len {
                let c = bytes[i];
                let is_cont = c.is_ascii_alphanumeric()
                    || c == b'_'
                    || (c == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit())
                    || ((c == b'+' || c == b'-')
                        && i > start
                        && (bytes[i - 1] == b'e' || bytes[i - 1] == b'E'));
                if is_cont {
                    i += 1;
                } else {
                    break;
                }
            }
            out.push(Tok {
                kind: TokKind::Number,
                text: &src[start..i],
            });
            continue;
        }
        // Identifier or keyword
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_cont(bytes[i]) {
                i += 1;
            }
            out.push(Tok {
                kind: TokKind::Word,
                text: &src[start..i],
            });
            continue;
        }
        // 3-char punctuation
        if i + 2 < len && &src[i..i + 3] == "..=" {
            out.push(Tok {
                kind: TokKind::Punct,
                text: "..=",
            });
            i += 3;
            continue;
        }
        // 2-char punctuation / operators
        if i + 1 < len {
            let two = &src[i..i + 2];
            if matches!(
                two,
                "->" | "=>"
                    | "::"
                    | ".."
                    | ".{"
                    | "+%"
                    | "-%"
                    | "*%"
                    | "+|"
                    | "-|"
                    | "*|"
                    | "=="
                    | "!="
                    | "<="
                    | ">="
                    | "&&"
                    | "||"
                    | "<<"
                    | ">>"
                    | "+="
                    | "-="
                    | "*="
                    | "/="
                    | "%="
                    | "&="
                    | "|="
                    | "^="
            ) {
                out.push(Tok {
                    kind: TokKind::Punct,
                    text: two,
                });
                i += 2;
                continue;
            }
        }
        // 1-char punctuation (advance by full UTF-8 char just in case)
        let ch_len = src[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push(Tok {
            kind: TokKind::Punct,
            text: &src[i..i + ch_len],
        });
        i += ch_len;
    }

    out
}

fn is_binary_or_assign_op(p: &str) -> bool {
    matches!(
        p,
        "+" | "-"
            | "*"
            | "/"
            | "%"
            | "+%"
            | "-%"
            | "*%"
            | "+|"
            | "-|"
            | "*|"
            | "=="
            | "!="
            | "<"
            | "<="
            | ">"
            | ">="
            | "&&"
            | "||"
            | "&"
            | "|"
            | "^"
            | "<<"
            | ">>"
            | "="
            | "+="
            | "-="
            | "*="
            | "/="
            | "%="
            | "&="
            | "|="
            | "^="
            | "->"
            | "=>"
    )
}

fn is_unary_context_prev(prev: Option<&Tok<'_>>) -> bool {
    match prev {
        None => true,
        Some(t) => match t.kind {
            TokKind::Punct => {
                matches!(t.text, "(" | "[" | "{" | ".{" | "," | ";" | ":")
                    || is_binary_or_assign_op(t.text)
                    || matches!(t.text, ".." | "..=" | "!" | "~")
            }
            TokKind::Word => matches!(
                t.text,
                "return"
                    | "if"
                    | "else"
                    | "while"
                    | "for"
                    | "match"
                    | "in"
                    | "let"
                    | "var"
                    | "inout"
                    | "sink"
                    | "yield"
                    | "as"
                    | "const"
            ),
            _ => false,
        },
    }
}

fn is_space_before_lparen_kw(w: &str) -> bool {
    matches!(
        w,
        "if" | "while" | "for" | "match" | "freeze" | "return" | "else" | "in" | "as"
    )
}

fn is_atom(k: &TokKind) -> bool {
    matches!(
        k,
        TokKind::Word | TokKind::Number | TokKind::StrLit | TokKind::CharLit
    )
}

/// Decide whether a single space should be emitted between `prev` and `cur` on the same line,
/// given whether `prev` was classified as a unary prefix operator.
fn needs_space(prev: &Tok<'_>, prev_was_unary: bool, cur: &Tok<'_>, cur_is_unary: bool) -> bool {
    // Comments always get separated cleanly
    if cur.kind == TokKind::LineComment {
        return true;
    }
    if cur.kind == TokKind::BlockComment {
        return !(prev.kind == TokKind::Punct && matches!(prev.text, "(" | "[" | "{"));
    }
    if prev.kind == TokKind::BlockComment {
        return !(cur.kind == TokKind::Punct && matches!(cur.text, "," | ";" | ")" | "]" | "}"));
    }

    // Previous token was a unary prefix operator (`-x`, `!flag`, `~bits`): keep tight!
    if prev_was_unary {
        return false;
    }

    // Tight operators & prefixes
    if prev.kind == TokKind::Punct && matches!(prev.text, "::" | "." | ".." | "..=" | "@") {
        return false;
    }
    if cur.kind == TokKind::Punct && matches!(cur.text, "::" | "." | ".." | "..=" | ".{" | "?") {
        return false;
    }

    // Opening delimiters: no space after `(` or `[`
    if prev.kind == TokKind::Punct && matches!(prev.text, "(" | "[") {
        return false;
    }
    // Closing delimiters / separators: no space before `,`, `;`, `:`, `)`, `]`
    if cur.kind == TokKind::Punct && matches!(cur.text, "," | ";" | ":" | ")" | "]") {
        return false;
    }

    // Empty `{}` or `.{}` stays tight
    if prev.kind == TokKind::Punct
        && matches!(prev.text, "{" | ".{")
        && cur.kind == TokKind::Punct
        && cur.text == "}"
    {
        return false;
    }

    // Non-empty inline `{ ... }` or `.{ ... }`: space after `{`/`.{` and before `}`
    if prev.kind == TokKind::Punct && matches!(prev.text, "{" | ".{") {
        return true;
    }
    if cur.kind == TokKind::Punct && cur.text == "}" {
        return true;
    }

    // Space before `{` unless after opening delimiter
    if cur.kind == TokKind::Punct && cur.text == "{" {
        return true;
    }

    // Space after `,`, `;`, `:`
    if prev.kind == TokKind::Punct && matches!(prev.text, "," | ";" | ":") {
        return true;
    }

    // Space around `}` when followed by code (e.g. `} else`)
    if prev.kind == TokKind::Punct && prev.text == "}" {
        return true;
    }

    // `(` spacing: tight after identifier/fn/type (`foo(x)`, `fn()`), spaced after control kw or op
    if cur.kind == TokKind::Punct && cur.text == "(" {
        return match prev.kind {
            TokKind::Word => is_space_before_lparen_kw(prev.text),
            TokKind::Punct => is_binary_or_assign_op(prev.text) || matches!(prev.text, "," | ";" | ":"),
            _ => false,
        };
    }

    // `[` spacing: tight after identifier/type/closing-delim (`Vec[T]`, `arr[i]`), spaced after op/kw
    if cur.kind == TokKind::Punct && cur.text == "[" {
        return match prev.kind {
            TokKind::Word => is_space_before_lparen_kw(prev.text),
            TokKind::Punct => is_binary_or_assign_op(prev.text) || matches!(prev.text, "," | ";" | ":"),
            _ => false,
        };
    }

    // Current is unary operator (`-`, `!`, `~`): space before it unless after `(`/`[` (already handled)
    if cur_is_unary {
        return true;
    }

    // Binary / assignment / arrow operators: always space on both sides
    if cur.kind == TokKind::Punct && is_binary_or_assign_op(cur.text) {
        return true;
    }
    if prev.kind == TokKind::Punct && is_binary_or_assign_op(prev.text) {
        return true;
    }

    // Two adjacent atoms (words/numbers/strings/chars) or closing `)`/`]` followed by atom
    if is_atom(&cur.kind)
        && (is_atom(&prev.kind) || (prev.kind == TokKind::Punct && matches!(prev.text, ")" | "]")))
    {
        return true;
    }

    // `@` attribute followed by ident was handled above; atom followed by `@` gets space
    if cur.kind == TokKind::Punct && cur.text == "@" {
        return true;
    }

    false
}

/// Format a single logical line of non-newline tokens into canonical spaced text.
fn format_line_tokens(toks: &[Tok<'_>]) -> String {
    let mut out = String::new();
    let mut prev_code: Option<&Tok<'_>> = None;
    let mut prev_tok: Option<&Tok<'_>> = None;
    let mut prev_was_unary = false;

    for tok in toks {
        let cur_is_unary = tok.kind == TokKind::Punct
            && matches!(tok.text, "-" | "!" | "~" | "+")
            && is_unary_context_prev(prev_code);

        if let Some(p) = prev_tok
            && needs_space(p, prev_was_unary, tok, cur_is_unary)
        {
            out.push(' ');
        }
        out.push_str(tok.text);

        prev_tok = Some(tok);
        if !matches!(tok.kind, TokKind::LineComment | TokKind::BlockComment) {
            prev_code = Some(tok);
            prev_was_unary = cur_is_unary;
        } else {
            prev_was_unary = false;
        }
    }

    out
}

/// Format an ARVEL `.arvel.api` or `.arvel.impl` source file into canonical form.
pub fn format_source(src: &str) -> String {
    let normalized = src.replace("\r\n", "\n").replace('\r', "\n");
    let tokens = tokenize(&normalized);

    let mut out = String::with_capacity(normalized.len() + 32);
    let mut indent: i32 = 0;
    let mut prev_blank = true; // Avoid leading blank lines

    // Group tokens into lines separated by `TokKind::Newline`
    let mut idx = 0usize;
    while idx < tokens.len() {
        let line_start = idx;
        while idx < tokens.len() && tokens[idx].kind != TokKind::Newline {
            idx += 1;
        }
        let line_toks = &tokens[line_start..idx];
        if idx < tokens.len() && tokens[idx].kind == TokKind::Newline {
            idx += 1;
        }

        if line_toks.is_empty() {
            if !prev_blank {
                out.push('\n');
                prev_blank = true;
            }
            continue;
        }
        prev_blank = false;

        // Count leading closing delimiters (`}`, `)`, `]`) on this line to dedent BEFORE printing
        let leading_closes = line_toks
            .iter()
            .take_while(|t| t.kind == TokKind::Punct && matches!(t.text, "}" | ")" | "]"))
            .count() as i32;
        let continuation_bump = if line_toks
            .first()
            .is_some_and(|t| t.kind == TokKind::Punct && matches!(t.text, "&&" | "||"))
        {
            1
        } else {
            0
        };
        let line_indent = (indent - leading_closes + continuation_bump).max(0);
        for _ in 0..line_indent {
            out.push_str("    ");
        }

        let formatted_line = format_line_tokens(line_toks);
        out.push_str(&formatted_line);
        out.push('\n');

        // Net delimiter delta (`{`, `.{`, `(`, `[` open; `}`, `)`, `]` close)
        let mut delta = 0i32;
        for t in line_toks {
            if t.kind == TokKind::Punct {
                if matches!(t.text, "{" | ".{" | "(" | "[") {
                    delta += 1;
                } else if matches!(t.text, "}" | ")" | "]") {
                    delta -= 1;
                }
            }
        }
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
