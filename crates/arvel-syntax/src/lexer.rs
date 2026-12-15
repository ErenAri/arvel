//! Pure maximal-munch DFA lexer with zero parser/symbol-table feedback (INV-04).

use crate::token::{TokenList, TokenTag};
use arvel_base::{DiagBag, DiagCode, FileId, Span};

pub fn lex(file: FileId, src: &str, diags: &mut DiagBag) -> TokenList {
    let bytes = src.as_bytes();
    let mut tokens = TokenList::with_capacity(bytes.len() / 5 + 16);
    let mut i = 0usize;

    // Reject UTF-8 BOM per Spec 01 Section 1.1
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        diags.push(
            DiagCode::ESyn003,
            Span::new(file, 0, 3),
            "UTF-8 BOM is forbidden in ARVEL source files",
        );
        i = 3;
    }

    while i < bytes.len() {
        let b = bytes[i];
        // Whitespace
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
            continue;
        }
        // Comments
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                let start = i as u32;
                i += 2;
                let mut depth = 1u32;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                if depth > 0 {
                    diags.push(
                        DiagCode::ESyn003,
                        Span::new(file, start, i as u32),
                        "unterminated nested block comment",
                    );
                }
                continue;
            }
        }

        let start = i as u32;

        // Raw string literal: r#"..."#
        if b == b'r' && i + 1 < bytes.len() && (bytes[i + 1] == b'#' || bytes[i + 1] == b'"') {
            let mut j = i + 1;
            let mut hashes = 0usize;
            while j < bytes.len() && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'"' {
                j += 1;
                let mut closed = false;
                while j < bytes.len() {
                    if bytes[j] == b'"' {
                        let mut k = j + 1;
                        let mut h = 0usize;
                        while h < hashes && k < bytes.len() && bytes[k] == b'#' {
                            h += 1;
                            k += 1;
                        }
                        if h == hashes {
                            i = k;
                            closed = true;
                            break;
                        }
                    }
                    j += 1;
                }
                if !closed {
                    diags.push(
                        DiagCode::ESyn003,
                        Span::new(file, start, bytes.len() as u32),
                        "unterminated raw string literal",
                    );
                    i = bytes.len();
                }
                tokens.push(TokenTag::StringLit, start);
                continue;
            }
        }

        // Identifiers, `_`, and 39 reserved keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let text = &src[start as usize..i];
            let tag = if text == "_" {
                TokenTag::Underscore
            } else if let Some(kw) = TokenTag::from_keyword(text) {
                kw
            } else {
                TokenTag::Ident
            };
            tokens.push(tag, start);
            continue;
        }

        // Numeric literals (INT_LIT / FLOAT_LIT)
        if b.is_ascii_digit() {
            let mut is_float = false;
            if b == b'0' && i + 1 < bytes.len() && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O') {
                i += 2;
                while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
            } else {
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                // Spec 01 Section 1.2: '.' enters FLOAT_LIT iff immediately followed by ASCII digit!
                if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    is_float = true;
                    i += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
                        i += 1;
                        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
                            i += 1;
                        }
                        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                    }
                }
            }
            // Optional type suffix (i8..i64, u8..u64, isize, usize, f32, f64)
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            tokens.push(if is_float { TokenTag::FloatLit } else { TokenTag::IntLit }, start);
            continue;
        }

        // String literal
        if b == b'"' {
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                } else if bytes[i] == b'\n' {
                    break;
                } else {
                    i += 1;
                }
            }
            if !closed {
                diags.push(
                    DiagCode::ESyn003,
                    Span::new(file, start, i as u32),
                    "unterminated string literal",
                );
            }
            tokens.push(TokenTag::StringLit, start);
            continue;
        }

        // Char literal
        if b == b'\'' {
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == b'\'' {
                    i += 1;
                    closed = true;
                    break;
                } else if bytes[i] == b'\n' {
                    break;
                } else {
                    i += 1;
                }
            }
            if !closed {
                diags.push(
                    DiagCode::ESyn003,
                    Span::new(file, start, i as u32),
                    "unterminated char literal",
                );
            }
            tokens.push(TokenTag::CharLit, start);
            continue;
        }

        // Maximal-munch punctuation & operators
        let next = bytes.get(i + 1).copied();
        let next2 = bytes.get(i + 2).copied();
        let (tag, len) = match (b, next, next2) {
            (b'.', Some(b'.'), Some(b'=')) => (TokenTag::DotDotEq, 3),
            (b'<', Some(b'<'), Some(b'=')) => (TokenTag::ShlEq, 3),
            (b'>', Some(b'>'), Some(b'=')) => (TokenTag::ShrEq, 3),

            (b':', Some(b':'), _) => (TokenTag::ColonColon, 2),
            (b'.', Some(b'.'), _) => (TokenTag::DotDot, 2),
            (b'-', Some(b'>'), _) => (TokenTag::Arrow, 2),
            (b'=', Some(b'>'), _) => (TokenTag::FatArrow, 2),
            (b'+', Some(b'%'), _) => (TokenTag::PlusPct, 2),
            (b'-', Some(b'%'), _) => (TokenTag::MinusPct, 2),
            (b'*', Some(b'%'), _) => (TokenTag::StarPct, 2),
            (b'+', Some(b'|'), _) => (TokenTag::PlusPipe, 2),
            (b'-', Some(b'|'), _) => (TokenTag::MinusPipe, 2),
            (b'*', Some(b'|'), _) => (TokenTag::StarPipe, 2),
            (b'<', Some(b'<'), _) => (TokenTag::Shl, 2),
            (b'>', Some(b'>'), _) => (TokenTag::Shr, 2),
            (b'&', Some(b'&'), _) => (TokenTag::AmpAmp, 2),
            (b'|', Some(b'|'), _) => (TokenTag::PipePipe, 2),
            (b'=', Some(b'='), _) => (TokenTag::EqEq, 2),
            (b'!', Some(b'='), _) => (TokenTag::BangEq, 2),
            (b'<', Some(b'='), _) => (TokenTag::LtEq, 2),
            (b'>', Some(b'='), _) => (TokenTag::GtEq, 2),
            (b'+', Some(b'='), _) => (TokenTag::PlusEq, 2),
            (b'-', Some(b'='), _) => (TokenTag::MinusEq, 2),
            (b'*', Some(b'='), _) => (TokenTag::StarEq, 2),
            (b'/', Some(b'='), _) => (TokenTag::SlashEq, 2),
            (b'%', Some(b'='), _) => (TokenTag::PercentEq, 2),
            (b'&', Some(b'='), _) => (TokenTag::AmpEq, 2),
            (b'|', Some(b'='), _) => (TokenTag::PipeEq, 2),
            (b'^', Some(b'='), _) => (TokenTag::CaretEq, 2),

            (b'(', _, _) => (TokenTag::LParen, 1),
            (b')', _, _) => (TokenTag::RParen, 1),
            (b'[', _, _) => (TokenTag::LBracket, 1),
            (b']', _, _) => (TokenTag::RBracket, 1),
            (b'{', _, _) => (TokenTag::LBrace, 1),
            (b'}', _, _) => (TokenTag::RBrace, 1),
            (b',', _, _) => (TokenTag::Comma, 1),
            (b';', _, _) => (TokenTag::Semi, 1),
            (b':', _, _) => (TokenTag::Colon, 1),
            (b'.', _, _) => (TokenTag::Dot, 1),
            (b'@', _, _) => (TokenTag::At, 1),
            (b'?', _, _) => (TokenTag::Question, 1),
            (b'+', _, _) => (TokenTag::Plus, 1),
            (b'-', _, _) => (TokenTag::Minus, 1),
            (b'*', _, _) => (TokenTag::Star, 1),
            (b'/', _, _) => (TokenTag::Slash, 1),
            (b'%', _, _) => (TokenTag::Percent, 1),
            (b'&', _, _) => (TokenTag::Amp, 1),
            (b'|', _, _) => (TokenTag::Pipe, 1),
            (b'^', _, _) => (TokenTag::Caret, 1),
            (b'~', _, _) => (TokenTag::Tilde, 1),
            (b'!', _, _) => (TokenTag::Bang, 1),
            (b'<', _, _) => (TokenTag::Lt, 1),
            (b'>', _, _) => (TokenTag::Gt, 1),
            (b'=', _, _) => (TokenTag::Eq, 1),
            _ => {
                diags.push(
                    DiagCode::ESyn003,
                    Span::new(file, start, start + 1),
                    format!("unexpected character '{}'", b as char),
                );
                (TokenTag::Invalid, 1)
            }
        };
        tokens.push(tag, start);
        i += len;
    }

    tokens.push(TokenTag::Eof, bytes.len() as u32);
    tokens
}
