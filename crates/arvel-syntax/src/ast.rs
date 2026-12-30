//! Pointer-free SoA Parse Tree / AST: exact 13 bytes/node (+ flat u32 extra_data) per Spec 03 Section 1.2.

use crate::token::TokenList;
use arvel_base::{FileId, NodeId, TokenId};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum NodeTag {
    Error = 0,

    // File root
    ApiFile,
    ImplFile,
    ModulePath,
    ImportDecl,
    ImportItem,

    // Attributes & Top-level Decls
    Attr,
    AttrArg,
    StructDecl,
    StructField,
    EnumDecl,
    EnumVariant,
    InterfaceDecl,
    AssocTypeDecl,
    TypeAliasDecl,
    ConstDecl,
    FnSig,
    FnDecl,       // .arvel.api (sig + optional @specialize block) or .arvel.impl (sig + block)
    Param,
    GenericParam,
    WherePred,
    ImplDecl,

    // Types
    TypePath,
    TypeTuple,
    TypeArray,
    TypeFn,
    TypeRawPtr,

    // Statements & Blocks
    Block,
    LocalDeclStmt,
    ReturnStmt,
    BreakStmt,
    ContinueStmt,
    YieldStmt,
    WhileStmt,
    ForStmt,
    LoopStmt,
    AssignStmt,
    ExprStmt,
    BlockExprStmt,

    // Expressions
    LitInt,
    LitFloat,
    LitChar,
    LitString,
    LitBool,
    IdentExpr,
    SelfExpr,
    ParenExpr,
    TupleExpr,
    ArrayLit,
    ArrayRepeat,
    UnaryExpr,
    BinaryExpr,
    CastExpr,
    CallExpr,
    CallArg,
    IndexExpr,
    TryExpr,
    FieldExpr,
    TupleFieldExpr,
    StructLit,
    FieldInit,
    PathSegExpr,
    GenericArgsExpr,
    IfExpr,
    MatchExpr,
    MatchArm,
    FreezeExpr,
    FreezeBind,
    PlacePath,
    UnsafeExpr,
    TaskScopeExpr,
    SizeofExpr,
    AlignofExpr,
    ClosureExpr,

    // Patterns
    PatWildcard,
    PatLit,
    PatTuple,
    PatIdent,
    PatVariant,
    PatStruct,
    PatField,
}

/// SoA AST: exact 13 bytes per node (`tags: 1 B` + `main_tokens: 4 B` + `lhs: 4 B` + `rhs: 4 B`).
#[derive(Clone, Debug)]
pub struct Ast {
    pub file: FileId,
    pub tokens: TokenList,
    pub tags: Vec<NodeTag>,
    pub main_tokens: Vec<TokenId>,
    pub lhs: Vec<u32>,
    pub rhs: Vec<u32>,
    pub extra_data: Vec<u32>,
    pub root: NodeId,
}

impl Ast {
    pub fn with_capacity(file: FileId, tokens: TokenList, cap: usize) -> Self {
        Self {
            file,
            tokens,
            tags: Vec::with_capacity(cap),
            main_tokens: Vec::with_capacity(cap),
            lhs: Vec::with_capacity(cap),
            rhs: Vec::with_capacity(cap),
            extra_data: Vec::with_capacity(cap),
            root: NodeId::NONE,
        }
    }

    #[inline]
    pub fn push_node(&mut self, tag: NodeTag, main_token: TokenId, lhs: u32, rhs: u32) -> NodeId {
        let id = NodeId::new(self.tags.len() as u32);
        self.tags.push(tag);
        self.main_tokens.push(main_token);
        self.lhs.push(lhs);
        self.rhs.push(rhs);
        id
    }

    #[inline]
    pub fn push_extra_slice(&mut self, items: &[u32]) -> (u32, u32) {
        let start = self.extra_data.len() as u32;
        self.extra_data.extend_from_slice(items);
        (start, items.len() as u32)
    }

    #[inline]
    pub fn extra_slice(&self, start: u32, len: u32) -> &[u32] {
        let s = start as usize;
        &self.extra_data[s..s + len as usize]
    }

    #[inline]
    pub fn node_count(&self) -> usize {
        self.tags.len()
    }

    #[inline]
    pub fn tag(&self, id: NodeId) -> NodeTag {
        self.tags[id.index()]
    }

    #[inline]
    pub fn token_slice<'a>(&self, src: &'a str, tok: TokenId) -> &'a str {
        self.tokens.slice(src, tok)
    }
}

/// Bitflags packed into `extra_data` / node metadata for declaration modifiers.
pub mod flags {
    pub const VIS_PUB: u32 = 1 << 0;
    pub const VIS_PKG: u32 = 1 << 1;
    pub const VIS_PRIV: u32 = 1 << 2;
    pub const FN_UNSAFE: u32 = 1 << 3;
    pub const FN_YIELD: u32 = 1 << 4;
    pub const MODE_LET: u32 = 1 << 5;
    pub const MODE_INOUT: u32 = 1 << 6;
    pub const MODE_SINK: u32 = 1 << 7;
    pub const RET_LET: u32 = 1 << 8;
    pub const RET_INOUT: u32 = 1 << 9;
    pub const HAS_SPECIALIZE: u32 = 1 << 10;
    pub const HAS_STABLE_ABI: u32 = 1 << 11;
    pub const HAS_NO_RC: u32 = 1 << 12;
    pub const HAS_PACKED: u32 = 1 << 14;
    pub const HAS_SOA: u32 = 1 << 13;
}
