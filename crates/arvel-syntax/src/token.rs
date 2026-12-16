//! TokenTag (1 B) and SoA TokenList (5 B/token) per Spec 01 Section 1.2 and Spec 03 Section 1.2.

use arvel_base::TokenId;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TokenTag {
    Eof = 0,
    Invalid,

    // Identifiers & Literals
    Ident,
    Underscore,
    IntLit,
    FloatLit,
    CharLit,
    StringLit,

    // 39 Unconditionally Reserved Keywords (Spec 01 Section 1.2)
    KwApi,
    KwAs,
    KwBreak,
    KwConst,
    KwContinue,
    KwElse,
    KwEnum,
    KwFalse,
    KwFn,
    KwFor,
    KwFreeze,
    KwIf,
    KwImpl,
    KwImport,
    KwIn,
    KwInout,
    KwInterface,
    KwLet,
    KwLoop,
    KwMatch,
    KwModule,
    KwPkg,
    KwPriv,
    KwPub,
    KwReturn,
    KwSelfLower,
    KwSelfUpper,
    KwSink,
    KwStruct,
    KwTrue,
    KwType,
    KwUnsafe,
    KwVar,
    KwWhere,
    KwWhile,
    KwYield,
    KwSizeof,
    KwAlignof,
    KwTask,

    // Delimiters & Punctuation
    LParen,    // (
    RParen,    // )
    LBracket,  // [
    RBracket,  // ]
    LBrace,    // {
    RBrace,    // }
    Comma,     // ,
    Semi,      // ;
    Colon,     // :
    ColonColon,// ::
    Dot,       // .
    DotDot,    // ..
    DotDotEq,  // ..=
    Arrow,     // ->
    FatArrow,  // =>
    At,        // @
    Question,  // ?

    // Arithmetic (incl. explicit wrap/sat per INV-10)
    Plus,      // +
    Minus,     // -
    Star,      // *
    Slash,     // /
    Percent,   // %
    PlusPct,   // +%
    MinusPct,  // -%
    StarPct,   // *%
    PlusPipe,  // +|
    MinusPipe, // -|
    StarPipe,  // *|

    // Bitwise
    Amp,       // &
    Pipe,      // |
    Caret,     // ^
    Tilde,     // ~
    Shl,       // <<
    Shr,       // >>

    // Logical
    AmpAmp,    // &&
    PipePipe,  // ||
    Bang,      // !

    // Comparison
    EqEq,      // ==
    BangEq,    // !=
    Lt,        // <
    LtEq,      // <=
    Gt,        // >
    GtEq,      // >=

    // Assignment
    Eq,        // =
    PlusEq,    // +=
    MinusEq,   // -=
    StarEq,    // *=
    SlashEq,   // /=
    PercentEq, // %=
    AmpEq,     // &=
    PipeEq,    // |=
    CaretEq,   // ^=
    ShlEq,     // <<=
    ShrEq,     // >>=
}

impl TokenTag {
    #[inline]
    pub const fn is_assign_op(self) -> bool {
        matches!(
            self,
            Self::Eq
                | Self::PlusEq
                | Self::MinusEq
                | Self::StarEq
                | Self::SlashEq
                | Self::PercentEq
                | Self::AmpEq
                | Self::PipeEq
                | Self::CaretEq
                | Self::ShlEq
                | Self::ShrEq
        )
    }

    #[inline]
    pub const fn is_cmp_op(self) -> bool {
        matches!(
            self,
            Self::EqEq | Self::BangEq | Self::Lt | Self::LtEq | Self::Gt | Self::GtEq
        )
    }

    #[inline]
    pub fn from_keyword(s: &str) -> Option<Self> {
        Some(match s {
            "api" => Self::KwApi,
            "as" => Self::KwAs,
            "break" => Self::KwBreak,
            "const" => Self::KwConst,
            "continue" => Self::KwContinue,
            "else" => Self::KwElse,
            "enum" => Self::KwEnum,
            "false" => Self::KwFalse,
            "fn" => Self::KwFn,
            "for" => Self::KwFor,
            "freeze" => Self::KwFreeze,
            "if" => Self::KwIf,
            "impl" => Self::KwImpl,
            "import" => Self::KwImport,
            "in" => Self::KwIn,
            "inout" => Self::KwInout,
            "interface" => Self::KwInterface,
            "let" => Self::KwLet,
            "loop" => Self::KwLoop,
            "match" => Self::KwMatch,
            "module" => Self::KwModule,
            "pkg" => Self::KwPkg,
            "priv" => Self::KwPriv,
            "pub" => Self::KwPub,
            "return" => Self::KwReturn,
            "self" => Self::KwSelfLower,
            "Self" => Self::KwSelfUpper,
            "sink" => Self::KwSink,
            "struct" => Self::KwStruct,
            "true" => Self::KwTrue,
            "type" => Self::KwType,
            "unsafe" => Self::KwUnsafe,
            "var" => Self::KwVar,
            "where" => Self::KwWhere,
            "while" => Self::KwWhile,
            "yield" => Self::KwYield,
            "sizeof" => Self::KwSizeof,
            "alignof" => Self::KwAlignof,
            "task" => Self::KwTask,
            _ => return None,
        })
    }
}

/// SoA token table: exact 5 bytes per token (1 B tag + 4 B UTF-8 byte start).
#[derive(Clone, Debug, Default)]
pub struct TokenList {
    pub tags: Vec<TokenTag>,
    pub starts: Vec<u32>,
}

impl TokenList {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            tags: Vec::with_capacity(cap),
            starts: Vec::with_capacity(cap),
        }
    }

    #[inline]
    pub fn push(&mut self, tag: TokenTag, start: u32) -> TokenId {
        let id = TokenId::new(self.tags.len() as u32);
        self.tags.push(tag);
        self.starts.push(start);
        id
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.tags.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    /// Reconstruct token slice lazily from source bytes (never stored in TokenList).
    pub fn slice<'a>(&self, src: &'a str, id: TokenId) -> &'a str {
        let idx = id.index();
        let start = self.starts[idx] as usize;
        let bytes = src.as_bytes();
        let tag = self.tags[idx];
        let end = match tag {
            TokenTag::Eof => start,
            TokenTag::Ident | TokenTag::Underscore => {
                let mut i = start;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                i
            }
            TokenTag::IntLit | TokenTag::FloatLit => {
                let mut i = start;
                while i < bytes.len() {
                    let b = bytes[i];
                    let is_cont = b.is_ascii_alphanumeric()
                        || b == b'_'
                        || (b == b'.'
                            && tag == TokenTag::FloatLit
                            && i + 1 < bytes.len()
                            && bytes[i + 1].is_ascii_digit())
                        || ((b == b'+' || b == b'-')
                            && tag == TokenTag::FloatLit
                            && i > start
                            && (bytes[i - 1] == b'e' || bytes[i - 1] == b'E'));
                    if is_cont {
                        i += 1;
                    } else {
                        break;
                    }
                }
                i
            }
            TokenTag::StringLit => {
                if bytes.get(start) == Some(&b'r') {
                    let mut i = start + 1;
                    let mut hashes = 0usize;
                    while i < bytes.len() && bytes[i] == b'#' {
                        hashes += 1;
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i] == b'"' {
                        i += 1;
                    }
                    while i < bytes.len() {
                        if bytes[i] == b'"' {
                            let mut j = i + 1;
                            let mut h = 0usize;
                            while h < hashes && j < bytes.len() && bytes[j] == b'#' {
                                h += 1;
                                j += 1;
                            }
                            if h == hashes {
                                return &src[start..j];
                            }
                        }
                        i += 1;
                    }
                    bytes.len()
                } else {
                    let mut i = start + 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' {
                            i = (i + 2).min(bytes.len());
                        } else if bytes[i] == b'"' {
                            return &src[start..i + 1];
                        } else {
                            i += 1;
                        }
                    }
                    bytes.len()
                }
            }
            TokenTag::CharLit => {
                let mut i = start + 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == b'\'' {
                        return &src[start..i + 1];
                    } else {
                        i += 1;
                    }
                }
                bytes.len()
            }
            _ => {
                let next_start = self
                    .starts
                    .get(idx + 1)
                    .copied()
                    .map(|s| s as usize)
                    .unwrap_or(bytes.len());
                next_start.min(bytes.len())
            }
        };
        &src[start..end]
    }

    /// Lazily compute the exact `(start_byte, end_byte)` range of token `id` without
    /// storing end offsets in `TokenList` (`INV-07`: 5 B/token preserved).
    pub fn byte_range(&self, src: &str, id: TokenId) -> (u32, u32) {
        let idx = id.index();
        if idx >= self.starts.len() {
            return (0, 0);
        }
        let start = self.starts[idx] as usize;
        let bytes = src.as_bytes();
        if start >= bytes.len() {
            return (start as u32, start as u32);
        }
        let tag = self.tags[idx];
        let end = match tag {
            TokenTag::Eof => start,
            TokenTag::Ident
            | TokenTag::Underscore
            | TokenTag::IntLit
            | TokenTag::FloatLit
            | TokenTag::StringLit
            | TokenTag::CharLit => start + self.slice(src, id).len(),
            _ => {
                if bytes[start].is_ascii_alphabetic() || bytes[start] == b'_' {
                    let mut i = start;
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    i
                } else if start + 3 <= bytes.len() && &src[start..start + 3] == "..=" {
                    start + 3
                } else if start + 2 <= bytes.len()
                    && matches!(
                        &src[start..start + 2],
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
                    )
                {
                    start + 2
                } else {
                    (start + 1).min(bytes.len())
                }
            }
        };
        (start as u32, end.max(start + usize::from(tag != TokenTag::Eof)) as u32)
    }
}
