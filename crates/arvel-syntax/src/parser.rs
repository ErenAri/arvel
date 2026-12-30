//! Strict LL(1) flap-separable recursive-descent parser for locked Spec 01.
//! Zero backtracking, zero symbol-table feedback, 1-token lookahead everywhere.

use crate::ast::{Ast, NodeTag, flags};
use crate::lexer::lex;
use crate::token::TokenTag;
use arvel_base::{DiagBag, DiagCode, FileId, NONE, NodeId, Span, TokenId};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FileKind {
    Api,
    Impl,
}

#[derive(Clone, Debug)]
pub struct ParseResult {
    pub ast: Ast,
    pub kind: FileKind,
    pub diags: DiagBag,
}

pub fn parse_file(file: FileId, src: &str) -> ParseResult {
    let mut diags = DiagBag::new();
    let tokens = lex(file, src, &mut diags);
    let est_nodes = tokens.len() / 2 + 16;
    let ast = Ast::with_capacity(file, tokens, est_nodes);
    let mut p = Parser {
        src,
        ast,
        pos: 0,
        diags,
    };
    let (root, kind) = p.parse_source_file();
    p.ast.root = root;
    ParseResult {
        ast: p.ast,
        kind,
        diags: p.diags,
    }
}

struct Parser<'a> {
    src: &'a str,
    ast: Ast,
    pos: usize,
    diags: DiagBag,
}

impl<'a> Parser<'a> {
    #[inline]
    fn peek(&self) -> TokenTag {
        self.ast.tokens.tags[self.pos]
    }

    #[inline]
    fn cur_tok(&self) -> TokenId {
        TokenId::new(self.pos as u32)
    }

    #[inline]
    fn cur_span(&self) -> Span {
        let start = self.ast.tokens.starts[self.pos];
        let end = self
            .ast
            .tokens
            .starts
            .get(self.pos + 1)
            .copied()
            .unwrap_or(self.src.len() as u32);
        Span::new(self.ast.file, start, end.max(start))
    }

    #[inline]
    fn bump(&mut self) -> TokenId {
        let id = TokenId::new(self.pos as u32);
        if self.pos + 1 < self.ast.tokens.tags.len() {
            self.pos += 1;
        }
        id
    }

    #[inline]
    fn at(&self, tag: TokenTag) -> bool {
        self.peek() == tag
    }

    fn eat(&mut self, tag: TokenTag) -> Option<TokenId> {
        if self.at(tag) {
            Some(self.bump())
        } else {
            None
        }
    }

    fn expect(&mut self, tag: TokenTag, code: DiagCode, msg: &str) -> TokenId {
        if self.at(tag) {
            self.bump()
        } else {
            self.diags.push(code, self.cur_span(), msg);
            self.cur_tok()
        }
    }

    fn tok_str(&self, tok: TokenId) -> &'a str {
        self.ast.tokens.slice(self.src, tok)
    }

    // -------------------------------------------------------------------------
    // 2.1 Compilation Units & Static Top-of-File Imports
    // -------------------------------------------------------------------------

    fn parse_source_file(&mut self) -> (NodeId, FileKind) {
        let header_tok = self.cur_tok();
        let (kind, file_tag) = match self.peek() {
            TokenTag::KwApi => {
                self.bump();
                (FileKind::Api, NodeTag::ApiFile)
            }
            TokenTag::KwImpl => {
                self.bump();
                (FileKind::Impl, NodeTag::ImplFile)
            }
            _ => {
                self.diags.push(
                    DiagCode::ESyn003,
                    self.cur_span(),
                    "expected 'api module ...;' or 'impl module ...;' header at start of file",
                );
                (FileKind::Impl, NodeTag::ImplFile)
            }
        };

        self.expect(
            TokenTag::KwModule,
            DiagCode::ESyn003,
            "expected 'module' after 'api'/'impl'",
        );
        let mod_path = self.parse_module_path();
        self.expect(
            TokenTag::Semi,
            DiagCode::ESyn003,
            "expected ';' after module header",
        );

        let mut imports = Vec::new();
        while self.at(TokenTag::KwImport) {
            imports.push(self.parse_import_decl().0);
        }

        let mut items = Vec::new();
        while !self.at(TokenTag::Eof) {
            let before = self.pos;
            // Catch forbidden `usingnamespace` explicitly (P-07)
            if self.at(TokenTag::Ident) && self.tok_str(self.cur_tok()) == "usingnamespace" {
                self.diags.push(
                    DiagCode::ESyn004,
                    self.cur_span(),
                    "'usingnamespace' / wildcard scope injection is forbidden (P-07)",
                );
                while !self.at(TokenTag::Semi) && !self.at(TokenTag::Eof) {
                    self.bump();
                }
                self.eat(TokenTag::Semi);
                continue;
            }
            let item = match kind {
                FileKind::Api => self.parse_api_item(),
                FileKind::Impl => self.parse_impl_item(),
            };
            items.push(item.0);
            if self.pos == before {
                // Recovery: advance 1 token to guarantee termination
                self.bump();
            }
        }

        let (imp_s, imp_l) = self.ast.push_extra_slice(&imports);
        let (itm_s, itm_l) = self.ast.push_extra_slice(&items);
        let (meta_s, _) = self
            .ast
            .push_extra_slice(&[mod_path.0, imp_s, imp_l, itm_s, itm_l]);
        let root = self.ast.push_node(file_tag, header_tok, meta_s, 5);
        (root, kind)
    }

    fn parse_module_path(&mut self) -> NodeId {
        let start = self.cur_tok();
        let mut segs = Vec::new();
        let first = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected module identifier");
        segs.push(first.0);
        while self.eat(TokenTag::ColonColon).is_some() {
            let seg = self.expect(
                TokenTag::Ident,
                DiagCode::ESyn003,
                "expected identifier after '::' in module path",
            );
            segs.push(seg.0);
        }
        if self.at(TokenTag::Dot) {
            self.diags.push(
                DiagCode::ESyn003,
                self.cur_span(),
                "unexpected '.' in module path (expected ';', 'as', or '::'); cannot import '.arvel.impl'",
            );
            while !self.at(TokenTag::Semi) && !self.at(TokenTag::Eof) {
                self.bump();
            }
        }
        let (s, l) = self.ast.push_extra_slice(&segs);
        self.ast.push_node(NodeTag::ModulePath, start, s, l)
    }

    /// Strict LL(1) left-factored ImportDecl:
    /// ImportDecl ::= "import" IDENT ImportTail ";"
    /// ImportTail ::= "::" ImportSeg | "as" IDENT | ε
    /// ImportSeg  ::= "{" SepList(ImportItem)? "}" | IDENT ImportTail
    fn parse_import_decl(&mut self) -> NodeId {
        let kw = self.bump(); // 'import'
        let mut path_segs = Vec::new();
        let mut alias = NONE;
        let mut items = Vec::new();

        let first = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected module name after 'import'");
        path_segs.push(first.0);

        loop {
            match self.peek() {
                TokenTag::ColonColon => {
                    self.bump();
                    match self.peek() {
                        TokenTag::LBrace => {
                            self.bump();
                            self.parse_sep_list(TokenTag::RBrace, |p| {
                                items.push(p.parse_import_item().0);
                            });
                            self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' in import list");
                            break;
                        }
                        TokenTag::Star => {
                            self.diags.push(
                                DiagCode::ESyn004,
                                self.cur_span(),
                                "wildcard '*' is forbidden in import declarations; list imported symbols explicitly",
                            );
                            self.bump();
                            break;
                        }
                        TokenTag::Ident => {
                            path_segs.push(self.bump().0);
                        }
                        _ => {
                            self.diags.push(
                                DiagCode::ESyn003,
                                self.cur_span(),
                                "expected identifier or '{' after '::' in import",
                            );
                            break;
                        }
                    }
                }
                TokenTag::KwAs => {
                    self.bump();
                    alias = self
                        .expect(TokenTag::Ident, DiagCode::ESyn003, "expected alias after 'as'")
                        .0;
                    break;
                }
                TokenTag::Dot => {
                    self.diags.push(
                        DiagCode::ESyn003,
                        self.cur_span(),
                        "unexpected '.' in module path (expected ';', 'as', or '::')",
                    );
                    while !self.at(TokenTag::Semi) && !self.at(TokenTag::Eof) {
                        self.bump();
                    }
                    break;
                }
                _ => break,
            }
        }

        self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after import declaration");
        let (ps, pl) = self.ast.push_extra_slice(&path_segs);
        let (is, il) = self.ast.push_extra_slice(&items);
        let (meta_s, _) = self.ast.push_extra_slice(&[ps, pl, alias, is, il]);
        self.ast.push_node(NodeTag::ImportDecl, kw, meta_s, 5)
    }

    fn parse_import_item(&mut self) -> NodeId {
        if self.at(TokenTag::Star) {
            self.diags.push(
                DiagCode::ESyn004,
                self.cur_span(),
                "wildcard '*' is forbidden in import item list",
            );
            let t = self.bump();
            return self.ast.push_node(NodeTag::Error, t, 0, 0);
        }
        let name = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected imported symbol name");
        let alias = if self.eat(TokenTag::KwAs).is_some() {
            self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected alias after 'as'").0
        } else {
            NONE
        };
        self.ast.push_node(NodeTag::ImportItem, name, alias, 0)
    }

    // -------------------------------------------------------------------------
    // 2.0 Canonical Right-Factored LL(1) SepList(X)
    // -------------------------------------------------------------------------

    fn parse_sep_list(&mut self, close: TokenTag, mut parse_elem: impl FnMut(&mut Self)) {
        if self.at(close) || self.at(TokenTag::Eof) {
            return;
        }
        loop {
            let before = self.pos;
            parse_elem(self);
            if self.eat(TokenTag::Comma).is_some() {
                if self.at(close) || self.at(TokenTag::Eof) {
                    break;
                }
            } else {
                break;
            }
            if self.pos == before {
                break;
            }
        }
    }

    // -------------------------------------------------------------------------
    // 2.2 Attributes & Top-Level Declarations
    // -------------------------------------------------------------------------

    fn parse_attrs(&mut self) -> (Vec<u32>, u32) {
        let mut attrs = Vec::new();
        let mut attr_flags = 0u32;
        while self.at(TokenTag::At) {
            let at = self.bump();
            let name = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected attribute name after '@'");
            match self.tok_str(name) {
                "specialize" => attr_flags |= flags::HAS_SPECIALIZE,
                "stable_abi" => attr_flags |= flags::HAS_STABLE_ABI,
                "no_rc" => attr_flags |= flags::HAS_NO_RC,
                "packed" => {
                    if self.at(TokenTag::LParen) || attr_flags & flags::HAS_PACKED != 0 {
                        self.diags.push(DiagCode::ESyn003, self.cur_span(), "@packed takes no arguments and cannot be repeated");
                    }
                    attr_flags |= flags::HAS_PACKED | flags::HAS_STABLE_ABI;
                }
                "soa" => attr_flags |= flags::HAS_SOA,
                _ => {}
            }
            let mut args = Vec::new();
            if self.eat(TokenTag::LParen).is_some() {
                self.parse_sep_list(TokenTag::RParen, |p| {
                    let lhs = p.parse_const_expr();
                    let rhs = if p.eat(TokenTag::Eq).is_some() {
                        p.parse_const_expr().0
                    } else {
                        NONE
                    };
                    let n = p.ast.push_node(NodeTag::AttrArg, at, lhs.0, rhs);
                    args.push(n.0);
                });
                self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' after attribute args");
            }
            let (s, l) = self.ast.push_extra_slice(&args);
            let node = self.ast.push_node(NodeTag::Attr, name, s, l);
            attrs.push(node.0);
        }
        (attrs, attr_flags)
    }

    fn parse_api_item(&mut self) -> NodeId {
        let (attrs, mut item_flags) = self.parse_attrs();
        match self.peek() {
            TokenTag::KwPub => {
                self.bump();
                item_flags |= flags::VIS_PUB;
            }
            TokenTag::KwPkg => {
                self.bump();
                item_flags |= flags::VIS_PKG;
            }
            TokenTag::KwPriv => {
                self.diags.push(
                    DiagCode::EMod005,
                    self.cur_span(),
                    "'priv' top-level declarations are forbidden in '.arvel.api' files",
                );
                self.bump();
                item_flags |= flags::VIS_PRIV;
            }
            _ => {
                self.diags.push(
                    DiagCode::ESyn003,
                    self.cur_span(),
                    "expected 'pub' or 'pkg' visibility on '.arvel.api' top-level item",
                );
            }
        }
        self.parse_decl(FileKind::Api, attrs, item_flags)
    }

    fn parse_impl_item(&mut self) -> NodeId {
        let (attrs, mut item_flags) = self.parse_attrs();
        match self.peek() {
            TokenTag::KwPriv => {
                self.bump();
                item_flags |= flags::VIS_PRIV;
            }
            TokenTag::KwPub | TokenTag::KwPkg => {
                self.diags.push(
                    DiagCode::EMod004,
                    self.cur_span(),
                    "'pub'/'pkg' declarations belong in '.arvel.api', not '.arvel.impl'",
                );
                self.bump();
            }
            _ => {}
        }
        self.parse_decl(FileKind::Impl, attrs, item_flags)
    }

    fn parse_decl(&mut self, kind: FileKind, attrs: Vec<u32>, item_flags: u32) -> NodeId {
        if item_flags & flags::HAS_PACKED != 0 && (self.peek() != TokenTag::KwStruct
            || item_flags & flags::HAS_SOA != 0 || kind != FileKind::Api) {
            self.diags.push(DiagCode::ESyn003, self.cur_span(), "@packed requires an API record without @soa");
        }
        match self.peek() {
            TokenTag::KwStruct => self.parse_struct_decl(attrs, item_flags),
            TokenTag::KwEnum => self.parse_enum_decl(attrs, item_flags),
            TokenTag::KwInterface => self.parse_interface_decl(attrs, item_flags),
            TokenTag::KwType => self.parse_type_alias_decl(attrs, item_flags),
            TokenTag::KwConst => self.parse_const_decl(attrs, item_flags),
            TokenTag::KwFn | TokenTag::KwUnsafe | TokenTag::KwYield => {
                self.parse_fn_decl(kind, attrs, item_flags)
            }
            TokenTag::KwImpl => self.parse_impl_decl(kind, attrs, item_flags),
            _ => {
                self.diags.push(
                    DiagCode::ESyn003,
                    self.cur_span(),
                    "expected top-level declaration ('struct', 'enum', 'interface', 'type', 'const', 'fn', 'impl')",
                );
                let t = self.bump();
                self.ast.push_node(NodeTag::Error, t, 0, 0)
            }
        }
    }

    fn parse_generic_params(&mut self) -> Vec<u32> {
        let mut params = Vec::new();
        if self.at(TokenTag::Lt) {
            self.diags.push(
                DiagCode::ESyn002,
                self.cur_span(),
                "generic parameters must use '[...]' brackets, not '<...>' (P-05)",
            );
            while !self.at(TokenTag::Gt) && !self.at(TokenTag::Eof) {
                self.bump();
            }
            self.eat(TokenTag::Gt);
            return params;
        }
        if self.eat(TokenTag::LBracket).is_some() {
            self.parse_sep_list(TokenTag::RBracket, |p| {
                let name = p.expect(TokenTag::Ident, DiagCode::ESyn003, "expected generic parameter name");
                let mut bounds = Vec::new();
                if p.eat(TokenTag::Colon).is_some() {
                    bounds.push(p.parse_type_path().0);
                    while p.eat(TokenTag::Plus).is_some() {
                        bounds.push(p.parse_type_path().0);
                    }
                }
                let (bs, bl) = p.ast.push_extra_slice(&bounds);
                params.push(p.ast.push_node(NodeTag::GenericParam, name, bs, bl).0);
            });
            self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' after generic parameters");
        }
        params
    }

    fn parse_where_clause(&mut self) -> Vec<u32> {
        let mut preds = Vec::new();
        if self.eat(TokenTag::KwWhere).is_some() {
            loop {
                if !self.at(TokenTag::Ident) {
                    break;
                }
                let name = self.bump();
                self.expect(TokenTag::Colon, DiagCode::ESyn003, "expected ':' in where predicate");
                let mut bounds = vec![self.parse_type_path().0];
                while self.eat(TokenTag::Plus).is_some() {
                    bounds.push(self.parse_type_path().0);
                }
                let (bs, bl) = self.ast.push_extra_slice(&bounds);
                preds.push(self.ast.push_node(NodeTag::WherePred, name, bs, bl).0);
                if self.eat(TokenTag::Comma).is_none() {
                    break;
                }
                if !self.at(TokenTag::Ident) {
                    break;
                }
            }
        }
        preds
    }

    fn parse_struct_decl(&mut self, attrs: Vec<u32>, item_flags: u32) -> NodeId {
        self.bump(); // 'struct'
        let name = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected struct name");
        let generics = self.parse_generic_params();
        let _where = self.parse_where_clause();
        self.expect(TokenTag::LBrace, DiagCode::ESyn003, "expected '{' in struct declaration");
        let mut fields = Vec::new();
        self.parse_sep_list(TokenTag::RBrace, |p| {
            fields.push(p.parse_struct_field().0);
        });
        self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' after struct fields");
        let (as_, al) = self.ast.push_extra_slice(&attrs);
        let (gs, gl) = self.ast.push_extra_slice(&generics);
        let (fs, fl) = self.ast.push_extra_slice(&fields);
        let (ms, _) = self.ast.push_extra_slice(&[item_flags, as_, al, gs, gl, fs, fl]);
        self.ast.push_node(NodeTag::StructDecl, name, ms, 7)
    }

    fn parse_struct_field(&mut self) -> NodeId {
        let fvis = match self.peek() {
            TokenTag::KwPub => {
                self.bump();
                flags::VIS_PUB
            }
            TokenTag::KwPkg => {
                self.bump();
                flags::VIS_PKG
            }
            TokenTag::KwPriv => {
                self.bump();
                flags::VIS_PRIV
            }
            _ => flags::VIS_PRIV,
        };
        let name = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected field name");
        if self.eat(TokenTag::Colon).is_none() {
            self.diags.push(
                DiagCode::ESyn005,
                self.cur_span(),
                "expected ':' and explicit type annotation on struct field",
            );
            return self.ast.push_node(NodeTag::StructField, name, fvis, NodeId::ERROR.0);
        }
        // Catch second-class projection stored in struct field (E-MEM-004)
        if matches!(self.peek(), TokenTag::KwInout | TokenTag::KwLet | TokenTag::KwSink) {
            self.diags.push(
                DiagCode::EMem004,
                self.cur_span(),
                "second-class 'inout'/'let' projections cannot be stored in struct fields; store a value or 'Handle[T]' instead",
            );
            self.bump();
        }
        let ty = self.parse_type();
        self.ast.push_node(NodeTag::StructField, name, fvis, ty.0)
    }

    fn parse_enum_decl(&mut self, attrs: Vec<u32>, item_flags: u32) -> NodeId {
        self.bump(); // 'enum'
        let name = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected enum name");
        let generics = self.parse_generic_params();
        let _where = self.parse_where_clause();
        self.expect(TokenTag::LBrace, DiagCode::ESyn003, "expected '{' in enum declaration");
        let mut variants = Vec::new();
        self.parse_sep_list(TokenTag::RBrace, |p| {
            let vname = p.expect(TokenTag::Ident, DiagCode::ESyn003, "expected enum variant name");
            let mut payload = Vec::new();
            let mut kind = 0u32; // 0=unit, 1=tuple, 2=struct
            if p.eat(TokenTag::LParen).is_some() {
                kind = 1;
                p.parse_sep_list(TokenTag::RParen, |p| {
                    payload.push(p.parse_type().0);
                });
                p.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' after tuple variant");
            } else if p.eat(TokenTag::LBrace).is_some() {
                kind = 2;
                p.parse_sep_list(TokenTag::RBrace, |p| {
                    payload.push(p.parse_struct_field().0);
                });
                p.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' after struct variant");
            }
            if p.eat(TokenTag::Eq).is_some() {
                let _disc = p.parse_const_expr();
            }
            let (ps, pl) = p.ast.push_extra_slice(&payload);
            let (ms, _) = p.ast.push_extra_slice(&[kind, ps, pl]);
            variants.push(p.ast.push_node(NodeTag::EnumVariant, vname, ms, 3).0);
        });
        self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' after enum variants");
        let (as_, al) = self.ast.push_extra_slice(&attrs);
        let (gs, gl) = self.ast.push_extra_slice(&generics);
        let (vs, vl) = self.ast.push_extra_slice(&variants);
        let (ms, _) = self.ast.push_extra_slice(&[item_flags, as_, al, gs, gl, vs, vl]);
        self.ast.push_node(NodeTag::EnumDecl, name, ms, 7)
    }

    fn parse_interface_decl(&mut self, attrs: Vec<u32>, item_flags: u32) -> NodeId {
        self.bump(); // 'interface'
        let name = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected interface name");
        let generics = self.parse_generic_params();
        let mut supers = Vec::new();
        if self.eat(TokenTag::Colon).is_some() {
            supers.push(self.parse_type_path().0);
            while self.eat(TokenTag::Plus).is_some() {
                supers.push(self.parse_type_path().0);
            }
        }
        let _where = self.parse_where_clause();
        self.expect(TokenTag::LBrace, DiagCode::ESyn003, "expected '{' in interface declaration");
        let mut members = Vec::new();
        while !self.at(TokenTag::RBrace) && !self.at(TokenTag::Eof) {
            let before = self.pos;
            if self.at(TokenTag::KwType) {
                self.bump();
                let tname = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected associated type name");
                if self.eat(TokenTag::Colon).is_some() {
                    let _ = self.parse_type_path();
                    while self.eat(TokenTag::Plus).is_some() {
                        let _ = self.parse_type_path();
                    }
                }
                self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after associated type");
                members.push(self.ast.push_node(NodeTag::AssocTypeDecl, tname, 0, 0).0);
            } else {
                let (_ma, _mf) = self.parse_attrs();
                let sig = self.parse_fn_sig();
                self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after interface method signature");
                members.push(sig.0);
            }
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' after interface");
        let (as_, al) = self.ast.push_extra_slice(&attrs);
        let (gs, gl) = self.ast.push_extra_slice(&generics);
        let (ms_, ml) = self.ast.push_extra_slice(&members);
        let (meta_s, _) = self.ast.push_extra_slice(&[item_flags, as_, al, gs, gl, ms_, ml]);
        self.ast.push_node(NodeTag::InterfaceDecl, name, meta_s, 7)
    }

    fn parse_type_alias_decl(&mut self, _attrs: Vec<u32>, item_flags: u32) -> NodeId {
        self.bump(); // 'type'
        let name = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected type alias name");
        let _generics = self.parse_generic_params();
        self.expect(TokenTag::Eq, DiagCode::ESyn003, "expected '=' in type alias");
        let ty = self.parse_type();
        self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after type alias");
        self.ast.push_node(NodeTag::TypeAliasDecl, name, item_flags, ty.0)
    }

    fn parse_const_decl(&mut self, _attrs: Vec<u32>, item_flags: u32) -> NodeId {
        self.bump(); // 'const'
        let name = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected const name");
        if self.eat(TokenTag::Colon).is_none() {
            self.diags.push(
                DiagCode::ESyn005,
                self.cur_span(),
                "expected ':' and explicit type annotation on top-level 'const' declaration",
            );
            while !self.at(TokenTag::Semi) && !self.at(TokenTag::Eof) {
                self.bump();
            }
            self.eat(TokenTag::Semi);
            return self.ast.push_node(NodeTag::Error, name, 0, 0);
        }
        let ty = self.parse_type();
        self.expect(TokenTag::Eq, DiagCode::ESyn003, "expected '=' in const declaration");
        let expr = self.parse_const_expr();
        self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after const declaration");
        let (ms, _) = self.ast.push_extra_slice(&[item_flags, ty.0, expr.0]);
        self.ast.push_node(NodeTag::ConstDecl, name, ms, 3)
    }

    fn parse_fn_sig(&mut self) -> NodeId {
        let mut fn_flags = 0u32;
        if self.eat(TokenTag::KwUnsafe).is_some() {
            fn_flags |= flags::FN_UNSAFE;
        }
        if self.eat(TokenTag::KwYield).is_some() {
            fn_flags |= flags::FN_YIELD;
        }
        self.expect(TokenTag::KwFn, DiagCode::ESyn003, "expected 'fn'");
        let name = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected function name");
        let generics = self.parse_generic_params();
        self.expect(TokenTag::LParen, DiagCode::ESyn003, "expected '(' after function name");
        let mut params = Vec::new();
        self.parse_sep_list(TokenTag::RParen, |p| {
            let mode = match p.peek() {
                TokenTag::KwLet => {
                    p.bump();
                    flags::MODE_LET
                }
                TokenTag::KwInout => {
                    p.bump();
                    flags::MODE_INOUT
                }
                TokenTag::KwSink => {
                    p.bump();
                    flags::MODE_SINK
                }
                _ => flags::MODE_LET,
            };
            let pname = if p.at(TokenTag::KwSelfLower) || p.at(TokenTag::Ident) {
                p.bump()
            } else {
                p.diags.push(DiagCode::ESyn003, p.cur_span(), "expected parameter name");
                p.cur_tok()
            };
            if p.eat(TokenTag::Colon).is_none() {
                p.diags.push(
                    DiagCode::ESyn005,
                    p.cur_span(),
                    "expected ':' and explicit parameter type on top-level 'fn' signature",
                );
                params.push(p.ast.push_node(NodeTag::Param, pname, mode, NodeId::ERROR.0).0);
                return;
            }
            let pty = p.parse_type();
            params.push(p.ast.push_node(NodeTag::Param, pname, mode, pty.0).0);
        });
        self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' after parameter list");

        let ret_ty = if self.eat(TokenTag::Arrow).is_some() {
            if self.eat(TokenTag::KwLet).is_some() {
                fn_flags |= flags::RET_LET;
            } else if self.eat(TokenTag::KwInout).is_some() {
                fn_flags |= flags::RET_INOUT;
            }
            self.parse_type().0
        } else {
            NONE
        };
        let _where = self.parse_where_clause();
        let (gs, gl) = self.ast.push_extra_slice(&generics);
        let (ps, pl) = self.ast.push_extra_slice(&params);
        let (ms, _) = self.ast.push_extra_slice(&[fn_flags, gs, gl, ps, pl, ret_ty]);
        self.ast.push_node(NodeTag::FnSig, name, ms, 6)
    }

    fn parse_fn_decl(&mut self, kind: FileKind, attrs: Vec<u32>, item_flags: u32) -> NodeId {
        let sig = self.parse_fn_sig();
        let sig_name = self.ast.main_tokens[sig.index()];
        let is_generic = {
            let ms = self.ast.lhs[sig.index()] as usize;
            self.ast.extra_data[ms + 2] > 0
        };
        let body = match kind {
            FileKind::Api => {
                if self.eat(TokenTag::Semi).is_some() {
                    NONE
                } else if self.at(TokenTag::LBrace) {
                    if (item_flags & flags::HAS_SPECIALIZE) == 0 || !is_generic {
                        self.diags.push(
                            DiagCode::EMod002,
                            self.cur_span(),
                            "function bodies are forbidden in '.arvel.api' files unless annotated '@specialize' on a generic kernel",
                        );
                    }
                    self.parse_block().0
                } else {
                    self.diags.push(
                        DiagCode::ESyn003,
                        self.cur_span(),
                        "expected ';' after '.arvel.api' function signature",
                    );
                    NONE
                }
            }
            FileKind::Impl => {
                if self.at(TokenTag::LBrace) {
                    self.parse_block().0
                } else {
                    self.diags.push(
                        DiagCode::ESyn003,
                        self.cur_span(),
                        "expected '{' function body in '.arvel.impl'",
                    );
                    self.eat(TokenTag::Semi);
                    NONE
                }
            }
        };
        let (as_, al) = self.ast.push_extra_slice(&attrs);
        let (ms, _) = self.ast.push_extra_slice(&[item_flags, as_, al, sig.0, body]);
        self.ast.push_node(NodeTag::FnDecl, sig_name, ms, 5)
    }

    fn parse_impl_decl(&mut self, kind: FileKind, attrs: Vec<u32>, item_flags: u32) -> NodeId {
        let kw = self.bump(); // 'impl'
        let generics = self.parse_generic_params();
        let first_ty = self.parse_type_path();
        let (iface_ty, target_ty) = if self.eat(TokenTag::KwFor).is_some() {
            (first_ty.0, self.parse_type().0)
        } else {
            (NONE, first_ty.0)
        };
        let _where = self.parse_where_clause();
        self.expect(TokenTag::LBrace, DiagCode::ESyn003, "expected '{' in impl block");
        let mut members = Vec::new();
        while !self.at(TokenTag::RBrace) && !self.at(TokenTag::Eof) {
            let before = self.pos;
            if self.at(TokenTag::KwType) {
                members.push(self.parse_type_alias_decl(Vec::new(), 0).0);
            } else {
                let (ma, mf) = self.parse_attrs();
                members.push(self.parse_fn_decl(kind, ma, mf).0);
            }
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' after impl block");
        let (as_, al) = self.ast.push_extra_slice(&attrs);
        let (gs, gl) = self.ast.push_extra_slice(&generics);
        let (ms_, ml) = self.ast.push_extra_slice(&members);
        let (meta_s, _) = self
            .ast
            .push_extra_slice(&[item_flags, as_, al, gs, gl, iface_ty, target_ty, ms_, ml]);
        self.ast.push_node(NodeTag::ImplDecl, kw, meta_s, 9)
    }

    // -------------------------------------------------------------------------
    // 2.6 Type Grammar
    // -------------------------------------------------------------------------

    fn parse_type(&mut self) -> NodeId {
        match self.peek() {
            TokenTag::Ident | TokenTag::KwSelfUpper => self.parse_type_path(),
            TokenTag::LParen => {
                let lp = self.bump();
                let mut elems = Vec::new();
                self.parse_sep_list(TokenTag::RParen, |p| {
                    elems.push(p.parse_type().0);
                });
                self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' in tuple type");
                let (s, l) = self.ast.push_extra_slice(&elems);
                self.ast.push_node(NodeTag::TypeTuple, lp, s, l)
            }
            TokenTag::LBracket => {
                let lb = self.bump();
                let elem = self.parse_type();
                self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' in fixed-size array type '[T; N]'");
                let len = self.parse_const_expr();
                self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' in array type");
                self.ast.push_node(NodeTag::TypeArray, lb, elem.0, len.0)
            }
            TokenTag::KwFn => {
                let kw = self.bump();
                self.expect(TokenTag::LParen, DiagCode::ESyn003, "expected '(' in fn type");
                let mut params = Vec::new();
                self.parse_sep_list(TokenTag::RParen, |p| {
                    let _mode = match p.peek() {
                        TokenTag::KwLet | TokenTag::KwInout | TokenTag::KwSink => Some(p.bump()),
                        _ => None,
                    };
                    params.push(p.parse_type().0);
                });
                self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' in fn type");
                let ret = if self.eat(TokenTag::Arrow).is_some() {
                    self.parse_type().0
                } else {
                    NONE
                };
                let (ps, pl) = self.ast.push_extra_slice(&params);
                let (ms, _) = self.ast.push_extra_slice(&[ps, pl, ret]);
                self.ast.push_node(NodeTag::TypeFn, kw, ms, 3)
            }
            TokenTag::Star => {
                let st = self.bump();
                let is_mut = if self.eat(TokenTag::KwVar).is_some() {
                    1u32
                } else {
                    self.expect(TokenTag::KwConst, DiagCode::ESyn003, "expected 'const' or 'var' after '*'");
                    0u32
                };
                let inner = self.parse_type();
                self.ast.push_node(NodeTag::TypeRawPtr, st, is_mut, inner.0)
            }
            _ => {
                self.diags.push(DiagCode::ESyn003, self.cur_span(), "expected type");
                let t = self.cur_tok();
                self.ast.push_node(NodeTag::Error, t, 0, 0)
            }
        }
    }

    fn parse_type_path(&mut self) -> NodeId {
        let first = if self.at(TokenTag::Ident) || self.at(TokenTag::KwSelfUpper) {
            self.bump()
        } else {
            self.diags.push(DiagCode::ESyn003, self.cur_span(), "expected type name");
            return self.ast.push_node(NodeTag::Error, self.cur_tok(), 0, 0);
        };
        let mut segs = vec![first.0];
        while self.eat(TokenTag::ColonColon).is_some() {
            segs.push(
                self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected identifier after '::'")
                    .0,
            );
        }
        let mut args = Vec::new();
        if self.at(TokenTag::Lt) {
            self.diags.push(
                DiagCode::ESyn002,
                self.cur_span(),
                "unexpected '<' after type; generic arguments must use '[...]' brackets (P-05)",
            );
            while !self.at(TokenTag::Gt) && !self.at(TokenTag::Eof) && !self.at(TokenTag::Semi) {
                self.bump();
            }
            self.eat(TokenTag::Gt);
        } else if self.eat(TokenTag::LBracket).is_some() {
            self.parse_sep_list(TokenTag::RBracket, |p| {
                // Reject projections inside generic type arguments like Option[let T] / Option[inout T] (E-MEM-004)
                if matches!(p.peek(), TokenTag::KwLet | TokenTag::KwInout | TokenTag::KwSink) {
                    p.diags.push(
                        DiagCode::EMem004,
                        p.cur_span(),
                        "second-class projections cannot appear as generic type arguments (INV-01)",
                    );
                    p.bump();
                }
                args.push(p.parse_type().0);
            });
            self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' after generic type arguments");
        }
        let (ss, sl) = self.ast.push_extra_slice(&segs);
        let (as_, al) = self.ast.push_extra_slice(&args);
        let (ms, _) = self.ast.push_extra_slice(&[ss, sl, as_, al]);
        self.ast.push_node(NodeTag::TypePath, first, ms, 4)
    }

    // -------------------------------------------------------------------------
    // 2.7 Statements & Blocks (Separated BlockExpr vs ExprWithoutBlock)
    // -------------------------------------------------------------------------

    fn parse_block(&mut self) -> NodeId {
        let lb = self.expect(TokenTag::LBrace, DiagCode::ESyn001, "expected '{' to start block");
        let mut items = Vec::new();
        while !self.at(TokenTag::RBrace) && !self.at(TokenTag::Eof) {
            let before = self.pos;
            items.push(self.parse_block_item().0);
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' to close block");
        let (s, l) = self.ast.push_extra_slice(&items);
        self.ast.push_node(NodeTag::Block, lb, s, l)
    }

    fn is_block_expr_start(tag: TokenTag) -> bool {
        matches!(
            tag,
            TokenTag::LBrace
                | TokenTag::KwIf
                | TokenTag::KwMatch
                | TokenTag::KwFreeze
                | TokenTag::KwUnsafe
                | TokenTag::KwTask
        )
    }

    fn parse_block_item(&mut self) -> NodeId {
        match self.peek() {
            TokenTag::KwLet | TokenTag::KwVar => {
                let kw = self.bump();
                let is_var = u32::from(self.ast.tokens.tags[kw.index()] == TokenTag::KwVar);
                let pat = self.parse_pattern();
                let ty = if self.eat(TokenTag::Colon).is_some() {
                    self.parse_type().0
                } else {
                    NONE
                };
                self.expect(TokenTag::Eq, DiagCode::ESyn003, "expected '=' in local binding");
                let init = self.parse_expr();
                self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after local binding");
                let (ms, _) = self.ast.push_extra_slice(&[is_var, pat.0, ty, init.0]);
                self.ast.push_node(NodeTag::LocalDeclStmt, kw, ms, 4)
            }
            TokenTag::KwReturn => {
                let kw = self.bump();
                let val = if self.at(TokenTag::Semi) {
                    NONE
                } else {
                    self.parse_expr().0
                };
                self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after 'return'");
                self.ast.push_node(NodeTag::ReturnStmt, kw, val, 0)
            }
            TokenTag::KwBreak => {
                let kw = self.bump();
                self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after 'break'");
                self.ast.push_node(NodeTag::BreakStmt, kw, 0, 0)
            }
            TokenTag::KwContinue => {
                let kw = self.bump();
                self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after 'continue'");
                self.ast.push_node(NodeTag::ContinueStmt, kw, 0, 0)
            }
            TokenTag::KwYield => {
                let kw = self.bump();
                let mode = if self.eat(TokenTag::KwInout).is_some() {
                    flags::MODE_INOUT
                } else {
                    self.expect(TokenTag::KwLet, DiagCode::ESyn003, "expected 'let' or 'inout' after 'yield'");
                    flags::MODE_LET
                };
                let expr = self.parse_expr();
                self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after 'yield'");
                self.ast.push_node(NodeTag::YieldStmt, kw, mode, expr.0)
            }
            TokenTag::KwWhile => {
                let kw = self.bump();
                let cond = self.parse_expr();
                let body = self.parse_block();
                self.ast.push_node(NodeTag::WhileStmt, kw, cond.0, body.0)
            }
            TokenTag::KwFor => {
                let kw = self.bump();
                let pat = self.parse_pattern();
                self.expect(TokenTag::KwIn, DiagCode::ESyn003, "expected 'in' in 'for' loop");
                let iter = self.parse_expr();
                let body = self.parse_block();
                let (ms, _) = self.ast.push_extra_slice(&[pat.0, iter.0, body.0]);
                self.ast.push_node(NodeTag::ForStmt, kw, ms, 3)
            }
            TokenTag::KwLoop => {
                let kw = self.bump();
                let body = self.parse_block();
                self.ast.push_node(NodeTag::LoopStmt, kw, body.0, 0)
            }
            // Spec 01 Revision 1: BlockExpr is its own BlockItem branch with optional ';'
            // and ZERO cross-statement PostfixOp continuation!
            tag if Self::is_block_expr_start(tag) => {
                let expr = self.parse_block_expr();
                let had_semi = u32::from(self.eat(TokenTag::Semi).is_some());
                self.ast
                    .push_node(NodeTag::BlockExprStmt, self.ast.main_tokens[expr.index()], expr.0, had_semi)
            }
            _ => {
                let expr = self.parse_expr_without_block();
                if self.peek().is_assign_op() {
                    let op = self.bump();
                    let rhs = self.parse_expr();
                    self.expect(TokenTag::Semi, DiagCode::ESyn003, "expected ';' after assignment");
                    self.ast.push_node(NodeTag::AssignStmt, op, expr.0, rhs.0)
                } else if self.eat(TokenTag::Semi).is_some() {
                    self.ast
                        .push_node(NodeTag::ExprStmt, self.ast.main_tokens[expr.index()], expr.0, 1)
                } else if self.at(TokenTag::RBrace) {
                    // Block tail expression
                    self.ast
                        .push_node(NodeTag::ExprStmt, self.ast.main_tokens[expr.index()], expr.0, 0)
                } else {
                    self.diags.push(
                        DiagCode::ESyn003,
                        self.cur_span(),
                        "expected ';' or '}' after expression",
                    );
                    self.ast
                        .push_node(NodeTag::ExprStmt, self.ast.main_tokens[expr.index()], expr.0, 0)
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 2.8–2.9 Expressions (Precedence-Climbing / LL(1))
    // -------------------------------------------------------------------------

    fn parse_expr(&mut self) -> NodeId {
        self.parse_prec(1, true)
    }

    fn parse_expr_without_block(&mut self) -> NodeId {
        self.parse_prec(1, false)
    }

    fn infix_prec(tag: TokenTag) -> Option<(u8, bool)> {
        // Returns (precedence, is_non_assoc)
        Some(match tag {
            TokenTag::PipePipe => (1, false),
            TokenTag::AmpAmp => (2, false),
            TokenTag::EqEq
            | TokenTag::BangEq
            | TokenTag::Lt
            | TokenTag::LtEq
            | TokenTag::Gt
            | TokenTag::GtEq => (3, true),
            TokenTag::Pipe => (4, false),
            TokenTag::Caret => (5, false),
            TokenTag::Amp => (6, false),
            TokenTag::Shl | TokenTag::Shr => (7, false),
            TokenTag::Plus
            | TokenTag::Minus
            | TokenTag::PlusPct
            | TokenTag::MinusPct
            | TokenTag::PlusPipe
            | TokenTag::MinusPipe => (8, false),
            TokenTag::Star
            | TokenTag::Slash
            | TokenTag::Percent
            | TokenTag::StarPct
            | TokenTag::StarPipe => (9, false),
            TokenTag::KwAs => (10, false),
            _ => return None,
        })
    }

    fn parse_prec(&mut self, min_prec: u8, allow_block: bool) -> NodeId {
        let mut lhs = self.parse_unary(allow_block);
        while let Some((prec, non_assoc)) = Self::infix_prec(self.peek()) {
            if prec < min_prec {
                break;
            }
            let op = self.bump();
            if self.ast.tokens.tags[op.index()] == TokenTag::KwAs {
                let ty = self.parse_type();
                lhs = self.ast.push_node(NodeTag::CastExpr, op, lhs.0, ty.0);
                continue;
            }
            // RHS of any binary operator allows full Expr (including BlockExpr)
            let rhs = self.parse_prec(prec + 1, true);
            lhs = self.ast.push_node(NodeTag::BinaryExpr, op, lhs.0, rhs.0);
            if non_assoc
                && let Some((next_prec, _)) = Self::infix_prec(self.peek())
                && next_prec == prec
            {
                self.diags.push(
                    DiagCode::ESyn003,
                    self.cur_span(),
                    "chained comparison operators require explicit parentheses",
                );
                break;
            }
        }
        lhs
    }

    fn parse_unary(&mut self, allow_block: bool) -> NodeId {
        if matches!(self.peek(), TokenTag::Minus | TokenTag::Bang | TokenTag::Tilde) {
            let op = self.bump();
            let operand = self.parse_unary(true);
            return self.ast.push_node(NodeTag::UnaryExpr, op, operand.0, 0);
        }
        self.parse_postfix(allow_block)
    }

    fn parse_postfix(&mut self, allow_block: bool) -> NodeId {
        let mut expr = if allow_block && Self::is_block_expr_start(self.peek()) {
            self.parse_block_expr()
        } else {
            self.parse_primary_no_block()
        };

        loop {
            match self.peek() {
                TokenTag::LParen => {
                    let lp = self.bump();
                    let mut args = Vec::new();
                    self.parse_sep_list(TokenTag::RParen, |p| {
                        let (arg_tok, mode) = match p.peek() {
                            TokenTag::KwLet => (p.bump(), flags::MODE_LET),
                            TokenTag::KwInout => (p.bump(), flags::MODE_INOUT),
                            TokenTag::KwSink => (p.bump(), flags::MODE_SINK),
                            _ => (TokenId::new(p.pos as u32), 0),
                        };
                        let arg_e = p.parse_expr();
                        args.push(p.ast.push_node(NodeTag::CallArg, arg_tok, mode, arg_e.0).0);
                    });
                    self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' after call arguments");
                    let (as_, al) = self.ast.push_extra_slice(&args);
                    let (ms, _) = self.ast.push_extra_slice(&[expr.0, as_, al]);
                    expr = self.ast.push_node(NodeTag::CallExpr, lp, ms, 3);
                }
                TokenTag::LBracket => {
                    let lb = self.bump();
                    let idx = self.parse_expr();
                    self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' after index expression");
                    expr = self.ast.push_node(NodeTag::IndexExpr, lb, expr.0, idx.0);
                }
                TokenTag::Question => {
                    let q = self.bump();
                    expr = self.ast.push_node(NodeTag::TryExpr, q, expr.0, 0);
                }
                TokenTag::Dot => {
                    self.bump();
                    match self.peek() {
                        TokenTag::Ident => {
                            let f = self.bump();
                            expr = self.ast.push_node(NodeTag::FieldExpr, f, expr.0, 0);
                        }
                        TokenTag::IntLit => {
                            let idx = self.bump();
                            expr = self.ast.push_node(NodeTag::TupleFieldExpr, idx, expr.0, 0);
                        }
                        TokenTag::LBrace => {
                            let lb = self.bump();
                            let mut fields = Vec::new();
                            self.parse_sep_list(TokenTag::RBrace, |p| {
                                let fname = p.expect(TokenTag::Ident, DiagCode::ESyn003, "expected field name");
                                p.expect(TokenTag::Colon, DiagCode::ESyn003, "expected ':' in struct literal");
                                let fval = p.parse_expr();
                                fields.push(p.ast.push_node(NodeTag::FieldInit, fname, fval.0, 0).0);
                            });
                            self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' in struct literal");
                            let (fs, fl) = self.ast.push_extra_slice(&fields);
                            let (ms, _) = self.ast.push_extra_slice(&[expr.0, fs, fl]);
                            expr = self.ast.push_node(NodeTag::StructLit, lb, ms, 3);
                        }
                        _ => {
                            self.diags.push(
                                DiagCode::ESyn003,
                                self.cur_span(),
                                "expected field name, tuple index, or '{' after '.'",
                            );
                            break;
                        }
                    }
                }
                TokenTag::ColonColon => {
                    let cc = self.bump();
                    match self.peek() {
                        TokenTag::Ident => {
                            let seg = self.bump();
                            expr = self.ast.push_node(NodeTag::PathSegExpr, seg, expr.0, 0);
                        }
                        TokenTag::LBracket => {
                            self.bump();
                            let mut targs = Vec::new();
                            self.parse_sep_list(TokenTag::RBracket, |p| {
                                targs.push(p.parse_type().0);
                            });
                            self.expect(
                                TokenTag::RBracket,
                                DiagCode::ESyn003,
                                "expected ']' after explicit generic arguments '::[...]'",
                            );
                            let (ts, tl) = self.ast.push_extra_slice(&targs);
                            let (ms, _) = self.ast.push_extra_slice(&[expr.0, ts, tl]);
                            expr = self.ast.push_node(NodeTag::GenericArgsExpr, cc, ms, 3);
                        }
                        _ => {
                            self.diags.push(
                                DiagCode::ESyn003,
                                self.cur_span(),
                                "expected identifier or '[' after '::'",
                            );
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
        expr
    }

    fn parse_block_expr(&mut self) -> NodeId {
        match self.peek() {
            TokenTag::LBrace => self.parse_block(),
            TokenTag::KwIf => self.parse_if_expr(),
            TokenTag::KwMatch => self.parse_match_expr(),
            TokenTag::KwFreeze => self.parse_freeze_expr(),
            TokenTag::KwUnsafe => {
                let kw = self.bump();
                let blk = self.parse_block();
                self.ast.push_node(NodeTag::UnsafeExpr, kw, blk.0, 0)
            }
            TokenTag::KwTask => {
                let kw = self.bump();
                self.expect(TokenTag::Dot, DiagCode::ESyn003, "expected '.' after 'task'");
                let sc = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected 'scope' after 'task.'");
                if self.tok_str(sc) != "scope" {
                    self.diags.push(DiagCode::ESyn003, self.cur_span(), "expected 'task.scope'");
                }
                self.expect(TokenTag::LParen, DiagCode::ESyn003, "expected '(' after 'task.scope'");
                let handle = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected scope binding identifier");
                self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' after scope identifier");
                let blk = self.parse_block();
                self.ast.push_node(NodeTag::TaskScopeExpr, kw, handle.0, blk.0)
            }
            _ => unreachable!("parse_block_expr called on non-block token"),
        }
    }

    fn parse_if_expr(&mut self) -> NodeId {
        let kw = self.bump(); // 'if'
        let cond = self.parse_expr();
        if !self.at(TokenTag::LBrace) {
            self.diags.push(
                DiagCode::ESyn001,
                self.cur_span(),
                "expected '{' to start 'if' branch block; braceless control flow is forbidden",
            );
            return self.ast.push_node(NodeTag::Error, kw, 0, 0);
        }
        let then_blk = self.parse_block();
        let else_node = if self.eat(TokenTag::KwElse).is_some() {
            if self.at(TokenTag::KwIf) {
                self.parse_if_expr().0
            } else if self.at(TokenTag::LBrace) {
                self.parse_block().0
            } else {
                self.diags.push(
                    DiagCode::ESyn001,
                    self.cur_span(),
                    "expected '{' or 'if' after 'else'",
                );
                NONE
            }
        } else {
            NONE
        };
        let (ms, _) = self.ast.push_extra_slice(&[cond.0, then_blk.0, else_node]);
        self.ast.push_node(NodeTag::IfExpr, kw, ms, 3)
    }

    fn parse_match_expr(&mut self) -> NodeId {
        let kw = self.bump(); // 'match'
        let scrut = self.parse_expr();
        self.expect(TokenTag::LBrace, DiagCode::ESyn003, "expected '{' in 'match' expression");
        let mut arms = Vec::new();
        self.parse_sep_list(TokenTag::RBrace, |p| {
            let pat = p.parse_pattern();
            let guard = if p.eat(TokenTag::KwIf).is_some() {
                p.parse_expr().0
            } else {
                NONE
            };
            let arrow = p.expect(TokenTag::FatArrow, DiagCode::ESyn003, "expected '=>' in match arm");
            let body = p.parse_expr();
            let (ms, _) = p.ast.push_extra_slice(&[pat.0, guard, body.0]);
            arms.push(p.ast.push_node(NodeTag::MatchArm, arrow, ms, 3).0);
        });
        self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' after match arms");
        let (as_, al) = self.ast.push_extra_slice(&arms);
        let (ms, _) = self.ast.push_extra_slice(&[scrut.0, as_, al]);
        self.ast.push_node(NodeTag::MatchExpr, kw, ms, 3)
    }

    fn parse_freeze_expr(&mut self) -> NodeId {
        let kw = self.bump(); // 'freeze'
        self.expect(TokenTag::LParen, DiagCode::ESyn003, "expected '(' after 'freeze'");
        let mut binds = Vec::new();
        self.parse_sep_list(TokenTag::RParen, |p| {
            let start = p.cur_tok();
            let root = if p.at(TokenTag::KwSelfLower) || p.at(TokenTag::Ident) {
                p.bump()
            } else {
                p.diags.push(DiagCode::ESyn003, p.cur_span(), "expected arena place path in 'freeze'");
                p.cur_tok()
            };
            let mut segs = vec![root.0];
            while p.eat(TokenTag::Dot).is_some() {
                segs.push(
                    p.expect(TokenTag::Ident, DiagCode::ESyn003, "expected field identifier in freeze PlacePath")
                        .0,
                );
            }
            let (ps, pl) = p.ast.push_extra_slice(&segs);
            let place = p.ast.push_node(NodeTag::PlacePath, start, ps, pl);
            let alias = if p.eat(TokenTag::KwAs).is_some() {
                p.expect(TokenTag::Ident, DiagCode::ESyn003, "expected alias identifier after 'as'")
                    .0
            } else {
                if segs.len() > 1 {
                    p.diags.push(
                        DiagCode::ESyn006,
                        p.cur_span(),
                        "dotted PlacePath in 'freeze' requires explicit 'as <alias>' binding",
                    );
                }
                NONE
            };
            binds.push(p.ast.push_node(NodeTag::FreezeBind, start, place.0, alias).0);
        });
        self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' after freeze bindings");
        let body = self.parse_block();
        let (bs, bl) = self.ast.push_extra_slice(&binds);
        let (ms, _) = self.ast.push_extra_slice(&[bs, bl, body.0]);
        self.ast.push_node(NodeTag::FreezeExpr, kw, ms, 3)
    }

    fn parse_primary_no_block(&mut self) -> NodeId {
        match self.peek() {
            TokenTag::IntLit => {
                let t = self.bump();
                self.ast.push_node(NodeTag::LitInt, t, 0, 0)
            }
            TokenTag::FloatLit => {
                let t = self.bump();
                self.ast.push_node(NodeTag::LitFloat, t, 0, 0)
            }
            TokenTag::CharLit => {
                let t = self.bump();
                self.ast.push_node(NodeTag::LitChar, t, 0, 0)
            }
            TokenTag::StringLit => {
                let t = self.bump();
                self.ast.push_node(NodeTag::LitString, t, 0, 0)
            }
            TokenTag::KwTrue | TokenTag::KwFalse => {
                let t = self.bump();
                let val = u32::from(self.ast.tokens.tags[t.index()] == TokenTag::KwTrue);
                self.ast.push_node(NodeTag::LitBool, t, val, 0)
            }
            TokenTag::Ident => {
                let t = self.bump();
                self.ast.push_node(NodeTag::IdentExpr, t, 0, 0)
            }
            TokenTag::KwSelfLower => {
                let t = self.bump();
                self.ast.push_node(NodeTag::SelfExpr, t, 0, 0)
            }
            TokenTag::LParen => {
                let lp = self.bump();
                if self.eat(TokenTag::RParen).is_some() {
                    return self.ast.push_node(NodeTag::TupleExpr, lp, 0, 0);
                }
                let first = self.parse_expr();
                if self.eat(TokenTag::Comma).is_some() {
                    let mut elems = vec![first.0];
                    self.parse_sep_list(TokenTag::RParen, |p| {
                        elems.push(p.parse_expr().0);
                    });
                    self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' after tuple");
                    let (s, l) = self.ast.push_extra_slice(&elems);
                    self.ast.push_node(NodeTag::TupleExpr, lp, s, l)
                } else {
                    self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' after parenthesized expression");
                    self.ast.push_node(NodeTag::ParenExpr, lp, first.0, 0)
                }
            }
            TokenTag::LBracket => {
                let lb = self.bump();
                if self.eat(TokenTag::RBracket).is_some() {
                    return self.ast.push_node(NodeTag::ArrayLit, lb, 0, 0);
                }
                let first = self.parse_expr();
                if self.eat(TokenTag::Semi).is_some() {
                    let count = self.parse_const_expr();
                    self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' after array repeat");
                    self.ast.push_node(NodeTag::ArrayRepeat, lb, first.0, count.0)
                } else {
                    let mut elems = vec![first.0];
                    if self.eat(TokenTag::Comma).is_some() {
                        self.parse_sep_list(TokenTag::RBracket, |p| {
                            elems.push(p.parse_expr().0);
                        });
                    }
                    self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' after array literal");
                    let (s, l) = self.ast.push_extra_slice(&elems);
                    self.ast.push_node(NodeTag::ArrayLit, lb, s, l)
                }
            }
            TokenTag::KwSizeof => {
                let kw = self.bump();
                self.expect(TokenTag::LBracket, DiagCode::ESyn003, "expected '[' after 'sizeof'");
                let ty = self.parse_type();
                self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' after sizeof type");
                self.ast.push_node(NodeTag::SizeofExpr, kw, ty.0, 0)
            }
            TokenTag::KwAlignof => {
                let kw = self.bump();
                self.expect(TokenTag::LBracket, DiagCode::ESyn003, "expected '[' after 'alignof'");
                let ty = self.parse_type();
                self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' after alignof type");
                self.ast.push_node(NodeTag::AlignofExpr, kw, ty.0, 0)
            }
            TokenTag::KwFn => {
                let kw = self.bump();
                self.expect(TokenTag::LParen, DiagCode::ESyn003, "expected '(' in closure expression");
                let mut params = Vec::new();
                self.parse_sep_list(TokenTag::RParen, |p| {
                    let mode = match p.peek() {
                        TokenTag::KwLet => {
                            p.bump();
                            flags::MODE_LET
                        }
                        TokenTag::KwInout => {
                            p.bump();
                            flags::MODE_INOUT
                        }
                        TokenTag::KwSink => {
                            p.bump();
                            flags::MODE_SINK
                        }
                        _ => flags::MODE_LET,
                    };
                    let pname = p.expect(TokenTag::Ident, DiagCode::ESyn003, "expected closure param name");
                    let pty = if p.eat(TokenTag::Colon).is_some() {
                        p.parse_type().0
                    } else {
                        NONE
                    };
                    params.push(p.ast.push_node(NodeTag::Param, pname, mode, pty).0);
                });
                self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' after closure params");
                let ret = if self.eat(TokenTag::Arrow).is_some() {
                    self.parse_type().0
                } else {
                    NONE
                };
                let body = self.parse_block();
                let (ps, pl) = self.ast.push_extra_slice(&params);
                let (ms, _) = self.ast.push_extra_slice(&[ps, pl, ret, body.0]);
                self.ast.push_node(NodeTag::ClosureExpr, kw, ms, 4)
            }
            _ => {
                self.diags.push(DiagCode::ESyn003, self.cur_span(), "expected expression");
                let t = self.cur_tok();
                self.ast.push_node(NodeTag::Error, t, 0, 0)
            }
        }
    }

    // -------------------------------------------------------------------------
    // 2.10 Patterns
    // -------------------------------------------------------------------------

    fn parse_pattern(&mut self) -> NodeId {
        match self.peek() {
            TokenTag::Underscore => {
                let t = self.bump();
                self.ast.push_node(NodeTag::PatWildcard, t, 0, 0)
            }
            TokenTag::IntLit
            | TokenTag::FloatLit
            | TokenTag::CharLit
            | TokenTag::StringLit
            | TokenTag::KwTrue
            | TokenTag::KwFalse => {
                let t = self.bump();
                self.ast.push_node(NodeTag::PatLit, t, 0, 0)
            }
            TokenTag::LParen => {
                let lp = self.bump();
                let mut pats = Vec::new();
                self.parse_sep_list(TokenTag::RParen, |p| {
                    pats.push(p.parse_pattern().0);
                });
                self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' in tuple pattern");
                let (s, l) = self.ast.push_extra_slice(&pats);
                self.ast.push_node(NodeTag::PatTuple, lp, s, l)
            }
            TokenTag::Ident => {
                let first = self.bump();
                let mut segs = vec![first.0];
                let mut is_path = false;
                while self.eat(TokenTag::ColonColon).is_some() {
                    is_path = true;
                    segs.push(
                        self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected variant name after '::'")
                            .0,
                    );
                }
                if self.eat(TokenTag::LParen).is_some() {
                    let mut sub = Vec::new();
                    self.parse_sep_list(TokenTag::RParen, |p| {
                        sub.push(p.parse_pattern().0);
                    });
                    self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' in variant pattern");
                    let (ss, sl) = self.ast.push_extra_slice(&segs);
                    let (ps, pl) = self.ast.push_extra_slice(&sub);
                    let (ms, _) = self.ast.push_extra_slice(&[ss, sl, ps, pl]);
                    self.ast.push_node(NodeTag::PatVariant, first, ms, 4)
                } else if self.eat(TokenTag::Dot).is_some() {
                    self.expect(TokenTag::LBrace, DiagCode::ESyn003, "expected '{' after '.' in struct pattern");
                    let mut fields = Vec::new();
                    self.parse_sep_list(TokenTag::RBrace, |p| {
                        let fname = p.expect(TokenTag::Ident, DiagCode::ESyn003, "expected field pattern name");
                        let sub = if p.eat(TokenTag::Colon).is_some() {
                            p.parse_pattern().0
                        } else {
                            NONE
                        };
                        fields.push(p.ast.push_node(NodeTag::PatField, fname, sub, 0).0);
                    });
                    self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' in struct pattern");
                    let (ss, sl) = self.ast.push_extra_slice(&segs);
                    let (fs, fl) = self.ast.push_extra_slice(&fields);
                    let (ms, _) = self.ast.push_extra_slice(&[ss, sl, fs, fl]);
                    self.ast.push_node(NodeTag::PatStruct, first, ms, 4)
                } else if is_path {
                    let (ss, sl) = self.ast.push_extra_slice(&segs);
                    let (ms, _) = self.ast.push_extra_slice(&[ss, sl, 0, 0]);
                    self.ast.push_node(NodeTag::PatVariant, first, ms, 4)
                } else {
                    self.ast.push_node(NodeTag::PatIdent, first, 0, 0)
                }
            }
            _ => {
                self.diags.push(DiagCode::ESyn003, self.cur_span(), "expected pattern");
                let t = self.cur_tok();
                self.ast.push_node(NodeTag::Error, t, 0, 0)
            }
        }
    }

    // -------------------------------------------------------------------------
    // 2.11 Pure Acyclic ConstExpr Sub-Grammar (No Function Calls — INV-06)
    // -------------------------------------------------------------------------

    fn parse_const_expr(&mut self) -> NodeId {
        self.parse_const_prec(1)
    }

    fn parse_const_prec(&mut self, min_prec: u8) -> NodeId {
        let mut lhs = self.parse_const_unary();
        while let Some((prec, non_assoc)) = Self::infix_prec(self.peek()) {
            if prec < min_prec {
                break;
            }
            let op = self.bump();
            if self.ast.tokens.tags[op.index()] == TokenTag::KwAs {
                let ty = self.parse_type();
                lhs = self.ast.push_node(NodeTag::CastExpr, op, lhs.0, ty.0);
                continue;
            }
            let rhs = self.parse_const_prec(prec + 1);
            lhs = self.ast.push_node(NodeTag::BinaryExpr, op, lhs.0, rhs.0);
            if non_assoc {
                break;
            }
        }
        lhs
    }

    fn parse_const_unary(&mut self) -> NodeId {
        if matches!(self.peek(), TokenTag::Minus | TokenTag::Bang | TokenTag::Tilde) {
            let op = self.bump();
            let inner = self.parse_const_unary();
            return self.ast.push_node(NodeTag::UnaryExpr, op, inner.0, 0);
        }
        self.parse_const_primary()
    }

    fn parse_const_primary(&mut self) -> NodeId {
        match self.peek() {
            TokenTag::IntLit => {
                let t = self.bump();
                self.ast.push_node(NodeTag::LitInt, t, 0, 0)
            }
            TokenTag::FloatLit => {
                let t = self.bump();
                self.ast.push_node(NodeTag::LitFloat, t, 0, 0)
            }
            TokenTag::CharLit => {
                let t = self.bump();
                self.ast.push_node(NodeTag::LitChar, t, 0, 0)
            }
            TokenTag::StringLit => {
                let t = self.bump();
                self.ast.push_node(NodeTag::LitString, t, 0, 0)
            }
            TokenTag::KwTrue | TokenTag::KwFalse => {
                let t = self.bump();
                let val = u32::from(self.ast.tokens.tags[t.index()] == TokenTag::KwTrue);
                self.ast.push_node(NodeTag::LitBool, t, val, 0)
            }
            TokenTag::Ident => {
                let first = self.bump();
                let mut expr = self.ast.push_node(NodeTag::IdentExpr, first, 0, 0);
                while self.eat(TokenTag::ColonColon).is_some() {
                    let seg = self.expect(TokenTag::Ident, DiagCode::ESyn003, "expected ident after '::'");
                    expr = self.ast.push_node(NodeTag::PathSegExpr, seg, expr.0, 0);
                }
                if self.at(TokenTag::LParen) {
                    // Explicit INV-06 / RL-1 rejection at parse time!
                    self.diags.push(
                        DiagCode::EConst001,
                        self.cur_span(),
                        "function calls are forbidden in 'const' expressions; 'Value'/'Layout' units cannot depend on function 'Body' units",
                    );
                    self.bump();
                    self.parse_sep_list(TokenTag::RParen, |p| {
                        let _ = p.parse_const_expr();
                    });
                    self.eat(TokenTag::RParen);
                    return self.ast.push_node(NodeTag::Error, first, 0, 0);
                }
                if self.eat(TokenTag::Dot).is_some() {
                    let lb = self.expect(TokenTag::LBrace, DiagCode::ESyn003, "expected '{' in const struct literal");
                    let mut fields = Vec::new();
                    self.parse_sep_list(TokenTag::RBrace, |p| {
                        let fname = p.expect(TokenTag::Ident, DiagCode::ESyn003, "expected field name");
                        p.expect(TokenTag::Colon, DiagCode::ESyn003, "expected ':'");
                        let fval = p.parse_const_expr();
                        fields.push(p.ast.push_node(NodeTag::FieldInit, fname, fval.0, 0).0);
                    });
                    self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' in const struct literal");
                    let (fs, fl) = self.ast.push_extra_slice(&fields);
                    let (ms, _) = self.ast.push_extra_slice(&[expr.0, fs, fl]);
                    expr = self.ast.push_node(NodeTag::StructLit, lb, ms, 3);
                }
                expr
            }
            TokenTag::LParen => {
                let lp = self.bump();
                let mut elems = Vec::new();
                self.parse_sep_list(TokenTag::RParen, |p| {
                    elems.push(p.parse_const_expr().0);
                });
                self.expect(TokenTag::RParen, DiagCode::ESyn003, "expected ')' in const expr");
                if elems.len() == 1 {
                    self.ast.push_node(NodeTag::ParenExpr, lp, elems[0], 0)
                } else {
                    let (s, l) = self.ast.push_extra_slice(&elems);
                    self.ast.push_node(NodeTag::TupleExpr, lp, s, l)
                }
            }
            TokenTag::LBracket => {
                let lb = self.bump();
                if self.eat(TokenTag::RBracket).is_some() {
                    return self.ast.push_node(NodeTag::ArrayLit, lb, 0, 0);
                }
                let first = self.parse_const_expr();
                if self.eat(TokenTag::Semi).is_some() {
                    let count = self.parse_const_expr();
                    self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' in const array repeat");
                    self.ast.push_node(NodeTag::ArrayRepeat, lb, first.0, count.0)
                } else {
                    let mut elems = vec![first.0];
                    if self.eat(TokenTag::Comma).is_some() {
                        self.parse_sep_list(TokenTag::RBracket, |p| {
                            elems.push(p.parse_const_expr().0);
                        });
                    }
                    self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']' in const array literal");
                    let (s, l) = self.ast.push_extra_slice(&elems);
                    self.ast.push_node(NodeTag::ArrayLit, lb, s, l)
                }
            }
            TokenTag::KwSizeof => {
                let kw = self.bump();
                self.expect(TokenTag::LBracket, DiagCode::ESyn003, "expected '[' after 'sizeof'");
                let ty = self.parse_type();
                self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']'");
                self.ast.push_node(NodeTag::SizeofExpr, kw, ty.0, 0)
            }
            TokenTag::KwAlignof => {
                let kw = self.bump();
                self.expect(TokenTag::LBracket, DiagCode::ESyn003, "expected '[' after 'alignof'");
                let ty = self.parse_type();
                self.expect(TokenTag::RBracket, DiagCode::ESyn003, "expected ']'");
                self.ast.push_node(NodeTag::AlignofExpr, kw, ty.0, 0)
            }
            TokenTag::KwIf => {
                let kw = self.bump();
                let cond = self.parse_const_expr();
                self.expect(TokenTag::LBrace, DiagCode::ESyn001, "expected '{' in const if");
                let t = self.parse_const_expr();
                self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' in const if");
                self.expect(TokenTag::KwElse, DiagCode::ESyn003, "expected 'else' in const if");
                self.expect(TokenTag::LBrace, DiagCode::ESyn001, "expected '{' in const else");
                let e = self.parse_const_expr();
                self.expect(TokenTag::RBrace, DiagCode::ESyn003, "expected '}' in const else");
                let (ms, _) = self.ast.push_extra_slice(&[cond.0, t.0, e.0]);
                self.ast.push_node(NodeTag::IfExpr, kw, ms, 3)
            }
            _ => {
                self.diags.push(DiagCode::ESyn003, self.cur_span(), "expected constant expression");
                let t = self.cur_tok();
                self.ast.push_node(NodeTag::Error, t, 0, 0)
            }
        }
    }
}
