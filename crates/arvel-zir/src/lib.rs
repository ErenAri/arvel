//! Untyped per-file flat POD IR (ZIR): 9 B/inst + 64 B POD ZirHeader with zero-copy readv/writev
//! and comment/whitespace-invariant semantic BLAKE3 hashing (Spec 03 Section 1.4).

use arvel_base::{FileId, NodeId, ZirInstId};
use arvel_syntax::{Ast, FileKind, NodeTag, TokenTag};
use rayon::prelude::*;
use std::io::{self, IoSlice, IoSliceMut, Read, Write};
use std::mem::size_of;

pub const ZIR_MAGIC: [u8; 4] = *b"ARVZ";
pub const ZIR_FORMAT_VERSION: u32 = 1;

/// Exact 64-byte POD header for zero-copy readv/writev disk caching.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct ZirHeader {
    pub magic: [u8; 4],
    pub format_version: u32,
    pub source_blake3: [u8; 32],
    pub inst_count: u32,
    pub extra_len: u32,
    pub strings_len: u32,
    pub src_map_len: u32,
    pub body_blake3_lo: u64,
}

const _: () = assert!(size_of::<ZirHeader>() == 64);

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ZirTag {
    Nop = 0,
    ModuleHeader,
    Import,
    StructDecl,
    EnumDecl,
    InterfaceDecl,
    TypeAliasDecl,
    ConstDecl,
    FnDecl,
    ImplDecl,
    Block,
    LocalDecl,
    Return,
    Break,
    Continue,
    Yield,
    While,
    For,
    Loop,
    Assign,
    Expr,
    Call,
    Index,
    Try,
    Field,
    StructLit,
    GenericArgs,
    If,
    Match,
    Freeze,
    Unsafe,
    TaskScope,
    LitInt,
    LitFloat,
    LitBool,
    LitStr,
    Ident,
    Binary,
    Unary,
    Cast,
    Closure,
}

const _: () = assert!(size_of::<ZirTag>() == 1);
const _: () = assert!(size_of::<ZirTag>() + size_of::<u64>() == 9);

/// Per-declaration semantic slice & BLAKE3 digest for fine-grained backdating.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZirDeclDigest {
    pub name: String,
    pub node_id: NodeId,
    pub is_fn_body: bool,
    pub semantic_blake3: [u8; 32],
}

/// Flat POD per-file ZIR: exact 9 bytes/inst (`tags: 1 B` + `data: 8 B`).
#[derive(Clone, Debug)]
pub struct Zir {
    pub file: FileId,
    pub kind: FileKind,
    pub header: ZirHeader,
    pub tags: Vec<ZirTag>,
    pub data: Vec<u64>,
    pub extra: Vec<u32>,
    pub strings: Vec<u8>,
    pub src_map: Vec<u32>,
    pub semantic_blake3: [u8; 32],
    pub decl_digests: Vec<ZirDeclDigest>,
}

impl Zir {
    #[inline]
    pub fn push_inst(&mut self, tag: ZirTag, lhs: u32, rhs: u32, tok_start: u32) -> ZirInstId {
        let id = ZirInstId::new(self.tags.len() as u32);
        self.tags.push(tag);
        self.data.push((lhs as u64) | ((rhs as u64) << 32));
        self.src_map.push(tok_start);
        id
    }

    pub fn push_str(&mut self, s: &str) -> (u32, u32) {
        let start = self.strings.len() as u32;
        self.strings.extend_from_slice(s.as_bytes());
        (start, s.len() as u32)
    }

    #[inline]
    pub fn get_str(&self, start: u32, len: u32) -> &str {
        let s = start as usize;
        std::str::from_utf8(&self.strings[s..s + len as usize]).unwrap_or("")
    }

    /// Zero-copy scatter-gather serialization (`writev`).
    pub fn write_vectored_to<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        let hdr_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                (&self.header as *const ZirHeader).cast::<u8>(),
                size_of::<ZirHeader>(),
            )
        };
        let tag_bytes: &[u8] =
            unsafe { std::slice::from_raw_parts(self.tags.as_ptr().cast::<u8>(), self.tags.len()) };
        let data_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                self.data.as_ptr().cast::<u8>(),
                self.data.len() * size_of::<u64>(),
            )
        };
        let extra_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                self.extra.as_ptr().cast::<u8>(),
                self.extra.len() * size_of::<u32>(),
            )
        };
        let src_map_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                self.src_map.as_ptr().cast::<u8>(),
                self.src_map.len() * size_of::<u32>(),
            )
        };

        let slices = [
            IoSlice::new(hdr_bytes),
            IoSlice::new(tag_bytes),
            IoSlice::new(data_bytes),
            IoSlice::new(extra_bytes),
            IoSlice::new(&self.strings),
            IoSlice::new(src_map_bytes),
        ];

        // Write all slices cleanly (handling short vectored writes)
        let mut idx = 0;
        let mut off = 0;
        while idx < slices.len() {
            let mut rem: Vec<IoSlice<'_>> = Vec::with_capacity(slices.len() - idx);
            rem.push(IoSlice::new(&slices[idx][off..]));
            for s in &slices[idx + 1..] {
                if !s.is_empty() {
                    rem.push(*s);
                }
            }
            let n = writer.write_vectored(&rem)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "short writev"));
            }
            let mut left = n;
            while left > 0 && idx < slices.len() {
                let avail = slices[idx].len() - off;
                if left < avail {
                    off += left;
                    left = 0;
                } else {
                    left -= avail;
                    idx += 1;
                    off = 0;
                }
            }
        }
        Ok(())
    }

    /// Zero-copy scatter-gather deserialization (`readv`).
    pub fn read_vectored_from<R: Read>(file: FileId, kind: FileKind, reader: &mut R) -> io::Result<Self> {
        let mut hdr_buf = [0u8; size_of::<ZirHeader>()];
        reader.read_exact(&mut hdr_buf)?;
        let header: ZirHeader = unsafe { std::ptr::read_unaligned(hdr_buf.as_ptr().cast()) };
        if header.magic != ZIR_MAGIC || header.format_version != ZIR_FORMAT_VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid ZIR header"));
        }

        let mut tags = vec![ZirTag::Nop; header.inst_count as usize];
        let mut data = vec![0u64; header.inst_count as usize];
        let mut extra = vec![0u32; header.extra_len as usize];
        let mut strings = vec![0u8; header.strings_len as usize];
        let mut src_map = vec![0u32; header.src_map_len as usize];

        let tag_bytes = unsafe {
            std::slice::from_raw_parts_mut(tags.as_mut_ptr().cast::<u8>(), tags.len())
        };
        let data_bytes = unsafe {
            std::slice::from_raw_parts_mut(
                data.as_mut_ptr().cast::<u8>(),
                data.len() * size_of::<u64>(),
            )
        };
        let extra_bytes = unsafe {
            std::slice::from_raw_parts_mut(
                extra.as_mut_ptr().cast::<u8>(),
                extra.len() * size_of::<u32>(),
            )
        };
        let src_map_bytes = unsafe {
            std::slice::from_raw_parts_mut(
                src_map.as_mut_ptr().cast::<u8>(),
                src_map.len() * size_of::<u32>(),
            )
        };

        let mut bufs = [
            IoSliceMut::new(tag_bytes),
            IoSliceMut::new(data_bytes),
            IoSliceMut::new(extra_bytes),
            IoSliceMut::new(&mut strings),
            IoSliceMut::new(src_map_bytes),
        ];

        // Fill all buffers via read_vectored
        let mut idx = 0;
        let mut off = 0;
        while idx < bufs.len() {
            let cur_len = bufs[idx].len();
            if off >= cur_len {
                idx += 1;
                off = 0;
                continue;
            }
            let n = reader.read_vectored(&mut [IoSliceMut::new(&mut bufs[idx][off..])])?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated ZIR"));
            }
            off += n;
        }

        let semantic_blake3 = compute_semantic_blake3(&tags, &data, &extra, &strings);
        Ok(Self {
            file,
            kind,
            header,
            tags,
            data,
            extra,
            strings,
            src_map,
            semantic_blake3,
            decl_digests: Vec::new(),
        })
    }
}

fn compute_semantic_blake3(
    tags: &[ZirTag],
    data: &[u64],
    extra: &[u32],
    strings: &[u8],
) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(b"ARVZ_SEM");
    let tag_bytes =
        unsafe { std::slice::from_raw_parts(tags.as_ptr().cast::<u8>(), tags.len()) };
    h.update(&(tag_bytes.len() as u32).to_le_bytes());
    h.update(tag_bytes);
    for &d in data {
        h.update(&d.to_le_bytes());
    }
    for &e in extra {
        h.update(&e.to_le_bytes());
    }
    h.update(&(strings.len() as u32).to_le_bytes());
    h.update(strings);
    *h.finalize().as_bytes()
}

fn map_node_tag(t: NodeTag) -> ZirTag {
    match t {
        NodeTag::ApiFile | NodeTag::ImplFile | NodeTag::ModulePath => ZirTag::ModuleHeader,
        NodeTag::ImportDecl | NodeTag::ImportItem => ZirTag::Import,
        NodeTag::StructDecl | NodeTag::StructField => ZirTag::StructDecl,
        NodeTag::EnumDecl | NodeTag::EnumVariant => ZirTag::EnumDecl,
        NodeTag::InterfaceDecl | NodeTag::AssocTypeDecl => ZirTag::InterfaceDecl,
        NodeTag::TypeAliasDecl => ZirTag::TypeAliasDecl,
        NodeTag::ConstDecl => ZirTag::ConstDecl,
        NodeTag::FnDecl | NodeTag::FnSig | NodeTag::Param => ZirTag::FnDecl,
        NodeTag::ImplDecl => ZirTag::ImplDecl,
        NodeTag::Block => ZirTag::Block,
        NodeTag::LocalDeclStmt => ZirTag::LocalDecl,
        NodeTag::ReturnStmt => ZirTag::Return,
        NodeTag::BreakStmt => ZirTag::Break,
        NodeTag::ContinueStmt => ZirTag::Continue,
        NodeTag::YieldStmt => ZirTag::Yield,
        NodeTag::WhileStmt => ZirTag::While,
        NodeTag::ForStmt => ZirTag::For,
        NodeTag::LoopStmt => ZirTag::Loop,
        NodeTag::AssignStmt => ZirTag::Assign,
        NodeTag::CallExpr | NodeTag::CallArg => ZirTag::Call,
        NodeTag::IndexExpr => ZirTag::Index,
        NodeTag::TryExpr => ZirTag::Try,
        NodeTag::FieldExpr | NodeTag::TupleFieldExpr => ZirTag::Field,
        NodeTag::StructLit | NodeTag::FieldInit => ZirTag::StructLit,
        NodeTag::GenericArgsExpr => ZirTag::GenericArgs,
        NodeTag::IfExpr => ZirTag::If,
        NodeTag::MatchExpr | NodeTag::MatchArm => ZirTag::Match,
        NodeTag::FreezeExpr | NodeTag::FreezeBind | NodeTag::PlacePath => ZirTag::Freeze,
        NodeTag::UnsafeExpr => ZirTag::Unsafe,
        NodeTag::TaskScopeExpr => ZirTag::TaskScope,
        NodeTag::LitInt => ZirTag::LitInt,
        NodeTag::LitFloat => ZirTag::LitFloat,
        NodeTag::LitBool => ZirTag::LitBool,
        NodeTag::LitString | NodeTag::LitChar => ZirTag::LitStr,
        NodeTag::IdentExpr | NodeTag::SelfExpr => ZirTag::Ident,
        NodeTag::BinaryExpr => ZirTag::Binary,
        NodeTag::UnaryExpr => ZirTag::Unary,
        NodeTag::CastExpr => ZirTag::Cast,
        NodeTag::ClosureExpr => ZirTag::Closure,
        _ => ZirTag::Expr,
    }
}

/// Lower a single parsed AST into flat POD ZIR (zero cross-module queries).
pub fn lower_ast_to_zir(ast: &Ast, kind: FileKind, src: &str) -> Zir {
    let source_blake3 = *blake3::hash(src.as_bytes()).as_bytes();
    let mut zir = Zir {
        file: ast.file,
        kind,
        header: ZirHeader {
            magic: ZIR_MAGIC,
            format_version: ZIR_FORMAT_VERSION,
            source_blake3,
            inst_count: 0,
            extra_len: 0,
            strings_len: 0,
            src_map_len: 0,
            body_blake3_lo: 0,
        },
        tags: Vec::with_capacity(ast.node_count()),
        data: Vec::with_capacity(ast.node_count()),
        extra: Vec::with_capacity(ast.extra_data.len()),
        strings: Vec::with_capacity(src.len() / 4),
        src_map: Vec::with_capacity(ast.node_count()),
        semantic_blake3: [0u8; 32],
        decl_digests: Vec::new(),
    };

    for idx in 0..ast.node_count() {
        let tag = ast.tags[idx];
        let tok = ast.main_tokens[idx];
        let tok_start = ast.tokens.starts[tok.index()];
        let ztag = map_node_tag(tag);

        // Intern token text semantically (never raw byte offsets) so whitespace/comment edits backdate!
        let (lhs, rhs) = match tag {
            NodeTag::IdentExpr
            | NodeTag::LitInt
            | NodeTag::LitFloat
            | NodeTag::LitString
            | NodeTag::LitChar
            | NodeTag::FieldExpr
            | NodeTag::PathSegExpr
            | NodeTag::StructDecl
            | NodeTag::EnumDecl
            | NodeTag::InterfaceDecl
            | NodeTag::TypeAliasDecl
            | NodeTag::ConstDecl
            | NodeTag::FnDecl
            | NodeTag::FnSig
            | NodeTag::Param
            | NodeTag::StructField
            | NodeTag::PatIdent
            | NodeTag::PatField
            | NodeTag::Attr => {
                let s = ast.token_slice(src, tok);
                zir.push_str(s)
            }
            NodeTag::BinaryExpr | NodeTag::UnaryExpr | NodeTag::AssignStmt => {
                let op_tag = ast.tokens.tags[tok.index()] as u32;
                (op_tag, ast.lhs[idx] ^ ast.rhs[idx].rotate_left(16))
            }
            _ => (ast.lhs[idx], ast.rhs[idx]),
        };

        zir.push_inst(ztag, lhs, rhs, tok_start);
    }

    // Compute per-top-level declaration semantic digests for fine-grained Body backdating
    if ast.root.is_valid() {
        let meta_s = ast.lhs[ast.root.index()] as usize;
        if meta_s + 5 <= ast.extra_data.len() {
            let itm_s = ast.extra_data[meta_s + 3];
            let itm_l = ast.extra_data[meta_s + 4];
            let items = ast.extra_slice(itm_s, itm_l);
            // Each item owns a contiguous token range: from the smallest main token in its
            // AST slice up to (but excluding) the next item's first token. Hashing that token
            // stream (kind + lexeme) is position-independent: growing or shrinking one body
            // shifts absolute NodeId/extra indices for later items but leaves their digests
            // untouched, so exactly one `Body` unit is re-checked per body edit.
            let mut first_toks: Vec<usize> = Vec::with_capacity(items.len());
            for (pos, &nid_raw) in items.iter().enumerate() {
                let start_i = if pos == 0 { 0 } else { items[pos - 1] as usize + 1 };
                let end_i = (nid_raw as usize + 1).min(ast.node_count());
                let mut min_tok = ast.main_tokens[nid_raw as usize].index();
                for mt in &ast.main_tokens[start_i.min(end_i)..end_i] {
                    min_tok = min_tok.min(mt.index());
                }
                first_toks.push(min_tok);
            }
            let tok_count = ast.tokens.tags.len();
            for (pos, &nid_raw) in items.iter().enumerate() {
                let nid = NodeId::new(nid_raw);
                let name = ast.token_slice(src, ast.main_tokens[nid.index()]).to_owned();
                let is_fn_body = ast.tags[nid.index()] == NodeTag::FnDecl;
                let tok_start = if pos == 0 { 0 } else { first_toks[pos] };
                let tok_end = first_toks.get(pos + 1).copied().unwrap_or(tok_count).max(tok_start);
                let mut h = blake3::Hasher::new();
                h.update(b"DECL2");
                h.update(name.as_bytes());
                for t in tok_start..tok_end {
                    let tid = arvel_base::TokenId::new(t as u32);
                    let ttag = ast.tokens.tags[t];
                    h.update(&[ttag as u8]);
                    // Keywords/punctuation are fully identified by their tag; their raw slice
                    // would include trailing whitespace/comments, so only hash lexemes of
                    // identifiers and literals (comment/whitespace-invariant backdating).
                    if matches!(
                        ttag,
                        TokenTag::Ident
                            | TokenTag::Underscore
                            | TokenTag::IntLit
                            | TokenTag::FloatLit
                            | TokenTag::StringLit
                            | TokenTag::CharLit
                    ) {
                        let lex = ast.token_slice(src, tid);
                        h.update(&(lex.len() as u32).to_le_bytes());
                        h.update(lex.as_bytes());
                    }
                }
                zir.decl_digests.push(ZirDeclDigest {
                    name,
                    node_id: nid,
                    is_fn_body,
                    semantic_blake3: *h.finalize().as_bytes(),
                });
            }
        }
    }

    zir.semantic_blake3 =
        compute_semantic_blake3(&zir.tags, &zir.data, &zir.extra, &zir.strings);
    zir.header.inst_count = zir.tags.len() as u32;
    zir.header.extra_len = zir.extra.len() as u32;
    zir.header.strings_len = zir.strings.len() as u32;
    zir.header.src_map_len = zir.src_map.len() as u32;
    zir.header.body_blake3_lo =
        u64::from_le_bytes(zir.semantic_blake3[0..8].try_into().unwrap());
    zir
}

/// Parallel batch lex + parse + ZIR lowering across all files.
pub fn lower_files_parallel(files: &[(FileId, String)]) -> Vec<(arvel_syntax::ParseResult, Zir)> {
    files
        .par_iter()
        .map(|(fid, src)| {
            let parsed = arvel_syntax::parse_file(*fid, src);
            let zir = lower_ast_to_zir(&parsed.ast, parsed.kind, src);
            (parsed, zir)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn zir_comment_and_whitespace_edit_backdates_identically() {
        let s1 = "impl module m;\nfn add(let a: i32, let b: i32) -> i32 { a + b }\n";
        let s2 = "impl module m;\n// a brand new comment!\nfn add(let a: i32, let b: i32) -> i32 {\n    /* nested /* comment */ */\n    a + b\n}\n";
        let p1 = arvel_syntax::parse_file(FileId::new(0), s1);
        let p2 = arvel_syntax::parse_file(FileId::new(0), s2);
        let z1 = lower_ast_to_zir(&p1.ast, p1.kind, s1);
        let z2 = lower_ast_to_zir(&p2.ast, p2.kind, s2);
        assert_ne!(z1.header.source_blake3, z2.header.source_blake3);
        assert_eq!(z1.semantic_blake3, z2.semantic_blake3);
    }

    #[test]
    fn zir_zero_copy_readv_writev_roundtrip() {
        let src = "api module a::b;\npub struct P { pub x: i32, pub y: i32 }\n";
        let p = arvel_syntax::parse_file(FileId::new(1), src);
        let z = lower_ast_to_zir(&p.ast, p.kind, src);
        let mut buf = Vec::new();
        z.write_vectored_to(&mut buf).unwrap();
        let mut cur = Cursor::new(buf);
        let z2 = Zir::read_vectored_from(FileId::new(1), FileKind::Api, &mut cur).unwrap();
        assert_eq!(z.header, z2.header);
        assert_eq!(z.tags, z2.tags);
        assert_eq!(z.data, z2.data);
        assert_eq!(z.strings, z2.strings);
        assert_eq!(z.semantic_blake3, z2.semantic_blake3);
    }
}
