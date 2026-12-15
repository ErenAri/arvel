# Specification 01: Grammar, Lexical Structure, and Module System

> **Status:** V0 Specification (`GATE-1`)
> **Invariant Compliance:** Implements `INV-04`, `INV-05`, `INV-06`, `INV-07`, `INV-08`, `INV-09` (cross-module `.arvel.api` `@specialize` rule), `INV-14`, `INV-15`; interoperates with `INV-01`, `INV-02`, `INV-03`, `INV-10`, `INV-13`.
> **Prohibition Audit:** Zero violations of `P-01`–`P-15` (specifically enforces `P-05`, `P-06`, `P-07`, `P-08`, `P-09`, `P-10`).

---

## 1. Lexical Structure, LL(1) Proof & `flap` Separability

### 1.1 Source Encoding & Whitespace
- Source files are UTF-8 encoded (BOM rejected).
- File extensions: `.arvel.api` (module interface) and `.arvel.impl` (module implementation).
- Line comments: `//` to `\n` or EOF.
- Nested block comments: `/* ... */` (depth-counted in lexer; unmatched `/*` is a lexical error).
- Whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`) is skipped and carries no syntactic significance (no indentation-sensitive layout, no automatic semicolon insertion).

### 1.2 Token Classes
The lexer is a pure maximal-munch Deterministic Finite Automaton (DFA) with **zero** feedback from the parser or symbol table.

| Class | Lexeme Specification | Notes |
|---|---|---|
| `IDENT` | `[A-Za-z_][A-Za-z0-9_]*` (excluding keywords & `_`) | Raw identifiers are not supported in V0. |
| `UNDERSCORE` | `_` | Distinct token for wildcard patterns and ignored bindings. |
| `INT_LIT` | `0x[0-9A-Fa-f_]+` \| `0b[01_]+` \| `0o[0-7_]+` \| `[0-9][0-9_]*` + optional type suffix (`i8`..`i64`, `u8`..`u64`, `isize`, `usize`) | Underscores permitted between digits. |
| `FLOAT_LIT` | `[0-9][0-9_]* "." [0-9][0-9_]* ([eE][+-]?[0-9_]+)?` + optional suffix (`f32`, `f64`) | Lexer requires an ASCII digit immediately after `.` so `0..10` and `x.0` never mis-lex as floats. |
| `CHAR_LIT` | `'([^'\\\n] \| \\[nrt0\\'"] \| \\x[0-9A-Fa-f]{2} \| \\u\{[0-9A-Fa-f]{1,6}\})'` | UTF-8 scalar value. |
| `STRING_LIT` | `"([^"\\\n] \| escape)*"` | Raw strings: `r#"..."#` (balanced `#` count). |
| `BOOL_LIT` | `true` \| `false` | Reserved literals. |

#### Reserved Keywords (39)
```text
api      as       break    const    continue else     enum     false
fn       for      freeze   if       impl     import   in       inout
interface let     loop     match    module   pkg      priv     pub
return   self     Self     sink     struct   true     type     unsafe
var      where    while    yield    sizeof   alignof  task
```
*(Zero contextual keywords in V0. Every keyword is unconditionally reserved across all contexts.)*

#### Punctuation & Operators
```text
Delimiters:  (  )  [  ]  {  }  ,  ;  :  ::  .  ..  ..=  ->  =>  @  ?
Arithmetic:  +  -  *  /  %  +%  -%  *%  +|  -|  *|
Bitwise:     &  |  ^  ~  <<  >>
Logical:     &&  ||  !
Comparison:  ==  !=  <  <=  >  >=
Assignment:  =  +=  -=  *=  /=  %=  &=  |=  ^=  <<=  >>=
```

### 1.3 Proof of `flap` Separability (Fused Lexing & Parsing)
Arvel satisfies both formal requirements of `flap` separability:

1. **Lexical Separability (Context-Free Maximal-Munch DFA):**
   - **No multi-character token splitting:** Generic delimiters are `[` and `]`. Neither `[[` nor `]]` is a multi-character operator token; nested generics `Map[K, Vec[V]]` always lex as `]`, `]` with zero ambiguity against `>>`.
   - **No `|` vs `||` splitting:** Closures use `fn(...)` rather than `|...|`. Thus `||` is unambiguously `LOGICAL_OR` everywhere.
   - **No `.` vs `..` vs `FLOAT_LIT` ambiguity:** A `.` following digits enters `FLOAT_LIT` iff the immediately following byte is `[0-9]` (1-byte DFA lookahead); otherwise maximal munch produces `..=`, `..`, or `.`.
   - **Zero lexer-to-sema feedback:** No token class depends on symbol-table entries or parser state.

2. **Syntactic Separability (Strict LL(1) / 1-Token Lookahead):**
   - Every alternation in Section 2 has pairwise-disjoint `FIRST` sets, and every optional (`?` / `*`) construct satisfies $\text{FIRST}(\alpha) \cap \text{FOLLOW}(A) = \emptyset$.
   - No left recursion exists; binary expression precedence uses iterative precedence climbing (isomorphic to right-factored LL(1)).

### 1.4 Formal `FIRST` / `FOLLOW` LL(1) Disambiguation Proof (`[T]` Generics vs. Indexing vs. Arrays/Slices)

The most subtle ambiguity in `[T]`-generic languages is distinguishing generic type arguments (`foo[i32](x)`), indexing (`arr[i]`), fixed-size array types (`[i32; 4]`), slice types (`Slice[i32]`), and array literals (`[1, 2, 3]`) using **strictly 1-token lookahead** with **zero backtracking** and **zero symbol-table lookup**.

Arvel resolves this structurally by **syntactically separating `[` (indexing/array) from `::[` (expression-position generic instantiation)**:

| Nonterminal / Position | Production Alternatives | `FIRST` Set (1 Token) | Disambiguation Guarantee |
|---|---|---|---|
| `Type` | `TypePath` (`Vec[i32]`, `Slice[T]`, `Arena[T]`) | `{ IDENT, Self }` | In `Type`, `[` after `TypePath` is unconditionally `GenericArgs`; indexing cannot appear in `Type`. |
| `Type` | `"[" Type ";" ConstExpr "]"` (fixed-size array) | `{ "[" }` | Disjoint from `IDENT`/`Self`, `(`, `fn`, `*`. |
| `Type` | `"(" TypeTupleTail? ")"` \| `"fn" ...` \| `"*" ...` | `{ "(" }`, `{ "fn" }`, `{ "*" }` | All 5 `Type` alternatives are pairwise disjoint. |
| `PrimaryExpr` | `"[" ArrayElemList? "]"` (array literal) | `{ "[" }` | Starts a primary expression; disjoint from `IDENT`, `self`, `(`, `{`, literals, keywords. |
| `PostfixOp` (after `PrimaryExpr`) | `"[" Expr "]"` (indexing / `arena[h]`) | `{ "[" }` | **Unconditionally indexing.** `arr[i]` NEVER parses as generic args; zero symbol-table check! |
| `PostfixOp` (after `PrimaryExpr`) | `"::" PostfixColonTail` | `{ "::" }` | Consumes `::`, then dispatches on 1-token lookahead in `PostfixColonTail`: |
| `PostfixColonTail` | `"[" TypeList? "]"` (explicit generic args) vs `IDENT` (path seg) | `{ "[" }` vs `{ IDENT }` | **`foo::[i32](x)`** is unconditionally generic instantiation; **`Option::Some`** is path segment. Pairwise disjoint! |
| `PostfixOp` (after `PrimaryExpr`) | `"." PostfixDotTail` | `{ "." }` | Consumes `.`, then dispatches on 1-token lookahead in `PostfixDotTail`: |
| `PostfixDotTail` | `IDENT` (field/method) vs `INT_LIT` (tuple) vs `"{"` (struct lit) | `{ IDENT }`, `{ INT_LIT }`, `{ "{" }` | **`Point.{ x: 1 }`** never collides with `if cond { ... }` because bare `{` $\notin \text{FIRST}(\text{PostfixOp})$. |
| `BlockItem` | `LocalDecl` \| `Return` \| `Break` \| `Continue` \| `Yield` \| `While` \| `For` \| `Loop` \| `ExprOrAssignOrTail` | `{ let, var }`, `{ return }`, `{ break }`, `{ continue }`, `{ yield }`, `{ while }`, `{ for }`, `{ loop }`, `FIRST(Expr)` | None of the 9 statement keywords appear in `FIRST(Expr)`. Inside `ExprOrAssignOrTail`, after `Expr`, lookahead is `AssignOp` vs `";"` vs `"}"` — pairwise disjoint! |
| `ImportTail` | `"::" ImportSeg` \| `"as" IDENT` \| `ε` | `{ "::" }`, `{ "as" }`; `FOLLOW = { ";" }` | Left-factored: consumes `::` first, then `ImportSeg` dispatches on `"{"` vs `IDENT` (1-token lookahead). |
| `FnApiDecl` | `FnSig (";" \| Block)` | After `FnSig`: `{ ";" }` vs `{ "{" }` | 1-token lookahead; semantic check restricts `Block` in `.arvel.api` strictly to `@specialize` generic kernels (`E-MOD-002`). |

**Corollary (Zero Backtracking, Linear Parallel Parse):** Because every nonterminal in Section 2 has disjoint 1-token `FIRST` sets (and disjoint `FOLLOW` sets on nullable productions), a single fused lexer+recursive-descent parser processes every `.arvel.api` and `.arvel.impl` file in $O(\text{bytes})$ time with zero lookahead > 1, zero backtracking, and zero cross-file synchronization.

---

## 2. Complete V0 Concrete Grammar (EBNF)

Conventions: `"tok"` = terminal, `A?` = optional, `A*` = zero or more, `A+` = one or more, `(A | B)` = alternation.

### 2.1 Compilation Units & Static Top-of-File Imports

```ebnf
SourceFile      ::= ApiFile | ImplFile

ApiFile         ::= "api"  "module" ModulePath ";" ImportDecl* ApiItem* EOF
ImplFile        ::= "impl" "module" ModulePath ";" ImportDecl* ImplItem* EOF

ModulePath      ::= IDENT ("::" IDENT)*

ImportDecl      ::= "import" IDENT ImportTail ";"
ImportTail      ::= "::" ImportSeg
                  | "as" IDENT
                  | ε
ImportSeg       ::= "{" ImportItem ("," ImportItem)* ","? "}"
                  | IDENT ImportTail
ImportItem      ::= IDENT ("as" IDENT)?
```
*(Imports are strictly static and top-of-file only; local imports inside blocks or functions are forbidden.)*

### 2.2 Attributes & Visibility

```ebnf
Attr            ::= "@" IDENT ("(" AttrArgList? ")")?
AttrArgList     ::= AttrArg ("," AttrArg)* ","?
AttrArg         ::= ConstExpr ("=" ConstExpr)?  (* semantic check: LHS of '=' must be IDENT *)

Vis             ::= "pub" | "pkg" | "priv"
```
*(Standard V0 attributes: `@stable_abi`, `@specialize`, `@derive(...)`, `@no_rc`.)*

### 2.3 Top-Level Declarations (`.arvel.api` vs. `.arvel.impl`)

```ebnf
ApiItem         ::= Attr* ApiVis ApiDecl
ApiVis          ::= "pub" | "pkg"

ApiDecl         ::= StructDecl
                  | EnumDecl
                  | InterfaceDecl
                  | TypeAliasDecl
                  | ConstDecl
                  | FnApiDecl
                  | ImplHeaderDecl

ImplItem        ::= Attr* ImplVis? ImplDecl
ImplVis         ::= "priv"

ImplDecl        ::= StructDecl          (* priv helper struct only *)
                  | EnumDecl            (* priv helper enum only *)
                  | TypeAliasDecl       (* priv helper alias only *)
                  | ConstDecl           (* priv helper const only *)
                  | FnDefDecl
                  | ImplBlockDecl
```

### 2.4 Data Types, Interfaces, and Signatures

```ebnf
GenericParams   ::= "[" GenericParam ("," GenericParam)* ","? "]"
GenericParam    ::= IDENT (":" BoundList)?
BoundList       ::= TypePath ("+" TypePath)*
WhereClause     ::= "where" WherePred ("," WherePred)* ","?
WherePred       ::= IDENT ":" BoundList

StructDecl      ::= "struct" IDENT GenericParams? WhereClause? "{" StructFieldList? "}"
StructFieldList ::= StructField ("," StructField)* ","?
StructField     ::= Vis? IDENT ":" Type

EnumDecl        ::= "enum" IDENT GenericParams? WhereClause? "{" EnumVariantList? "}"
EnumVariantList ::= EnumVariant ("," EnumVariant)* ","?
EnumVariant     ::= IDENT VariantPayload? ("=" ConstExpr)?
VariantPayload  ::= "(" TypeList? ")"
                  | "{" StructFieldList? "}"

InterfaceDecl   ::= "interface" IDENT GenericParams? (":" BoundList)? WhereClause?
                    "{" InterfaceMember* "}"
InterfaceMember ::= Attr* FnSig ";"
                  | "type" IDENT (":" BoundList)? ";"

TypeAliasDecl   ::= "type" IDENT GenericParams? "=" Type ";"

ConstDecl       ::= "const" IDENT ":" Type "=" ConstExpr ";"
```

### 2.5 Functions, Passing Conventions, and `impl` Blocks

```ebnf
FnApiDecl       ::= FnSig (";" | Block) (* Block allowed ONLY on @specialize generic fn *)
FnDefDecl       ::= FnSig Block

FnSig           ::= FnQualifiers "fn" IDENT GenericParams?
                    "(" ParamList? ")" ReturnSpec? WhereClause?
FnQualifiers    ::= "unsafe"? "yield"?

ParamList       ::= Param ("," Param)* ","?
Param           ::= ParamMode? (IDENT | "self") ":" Type
ParamMode       ::= "let" | "inout" | "sink"

ReturnSpec      ::= "->" ReturnMode? Type
ReturnMode      ::= "let" | "inout"     (* permitted ONLY when FnQualifiers includes "yield" *)

ImplHeaderDecl  ::= "impl" GenericParams? TypePath ("for" Type)? WhereClause?
                    "{" ImplHeaderMember* "}"
ImplHeaderMember::= Attr* FnApiDecl     (* Block allowed ONLY on @specialize generic method *)
                  | "type" IDENT "=" Type ";"

ImplBlockDecl   ::= "impl" GenericParams? TypePath ("for" Type)? WhereClause?
                    "{" ImplBlockMember* "}"
ImplBlockMember ::= Attr* FnDefDecl
                  | "type" IDENT "=" Type ";"
```
*(Inherent methods `impl Type { ... }` and interface impls `impl Interface for Type { ... }` are left-factored on `"for" Type` after `TypePath` — strictly LL(1).)*

### 2.6 Type Grammar

```ebnf
Type            ::= TypePath
                  | "(" TypeTupleTail? ")"
                  | "[" Type ";" ConstExpr "]"      (* fixed-size array *)
                  | "fn" "(" ParamTypeList? ")" ("->" Type)?
                  | "*" ("const" | "var") Type      (* raw pointer; deref requires unsafe *)

TypePath        ::= (IDENT | "Self") ("::" IDENT)* GenericArgs?
GenericArgs     ::= "[" TypeList? "]"
TypeList        ::= Type ("," Type)* ","?

TypeTupleTail   ::= Type ("," Type)* ","?
ParamTypeList   ::= (ParamMode? Type) ("," ParamMode? Type)* ","?
```
*(First-class arena, slice, option/result, and shared types use standard `TypePath` syntax: `Arena[Node]`, `Handle[Node]`, `Slice[T]`, `Result[T, E]`, `Option[T]`, `Shared[State]`.)*

### 2.7 Statements & Blocks

```ebnf
Block           ::= "{" BlockItem* "}"

BlockItem       ::= LocalDeclStmt
                  | ReturnStmt
                  | BreakStmt
                  | ContinueStmt
                  | YieldStmt
                  | WhileStmt
                  | ForStmt
                  | LoopStmt
                  | ExprOrAssignOrTail

LocalDeclStmt   ::= ("let" | "var") Pattern (":" Type)? "=" Expr ";"
ReturnStmt      ::= "return" Expr? ";"
BreakStmt       ::= "break" ";"
ContinueStmt    ::= "continue" ";"
YieldStmt       ::= "yield" ("let" | "inout") Expr ";"

WhileStmt       ::= "while" Expr Block
ForStmt         ::= "for" Pattern "in" Expr Block
LoopStmt        ::= "loop" Block

ExprOrAssignOrTail ::= Expr ( AssignOp Expr ";" | ";" | (* peek '}' => tail expr *) )

AssignOp        ::= "=" | "+=" | "-=" | "*=" | "/=" | "%="
                  | "&=" | "|=" | "^=" | "<<=" | ">>="
```

### 2.8 Expressions (Precedence-Climbing / LL(1))

```ebnf
Expr            ::= OrExpr

OrExpr          ::= AndExpr   ( "||" AndExpr )*
AndExpr         ::= CmpExpr   ( "&&" CmpExpr )*
CmpExpr         ::= BitOrExpr ( CmpOp BitOrExpr )?          (* non-associative *)
CmpOp           ::= "==" | "!=" | "<" | "<=" | ">" | ">="

BitOrExpr       ::= BitXorExpr ( "|" BitXorExpr )*
BitXorExpr      ::= BitAndExpr ( "^" BitAndExpr )*
BitAndExpr      ::= ShiftExpr  ( "&" ShiftExpr )*
ShiftExpr       ::= AddExpr    ( ("<<" | ">>") AddExpr )*
AddExpr         ::= MulExpr    ( ("+" | "-" | "+%" | "-%" | "+|" | "-|") MulExpr )*
MulExpr         ::= CastExpr   ( ("*" | "/" | "%" | "*%" | "*|") CastExpr )*
CastExpr        ::= UnaryExpr  ( "as" Type )*

UnaryExpr       ::= ("-" | "!" | "~") UnaryExpr
                  | PostfixExpr

PostfixExpr     ::= PrimaryExpr PostfixOp*
PostfixOp       ::= "(" CallArgList? ")"                    (* call *)
                  | "[" Expr "]"                            (* index / arena[handle] *)
                  | "?"                                     (* Result/Option propagation *)
                  | "." PostfixDotTail
                  | "::" PostfixColonTail

PostfixDotTail  ::= IDENT                                   (* field / method *)
                  | INT_LIT                                 (* tuple element *)
                  | "{" FieldInitList? "}"                  (* struct literal *)

PostfixColonTail::= IDENT                                   (* path / variant / assoc item *)
                  | "[" TypeList? "]"                       (* explicit generic args *)

CallArgList     ::= CallArg ("," CallArg)* ","?
CallArg         ::= "let" Expr
                  | "inout" Expr
                  | "sink" Expr
                  | Expr

FieldInitList   ::= FieldInit ("," FieldInit)* ","?
FieldInit       ::= IDENT ":" Expr
```

### 2.9 Primary Expressions, Control Flow, `freeze`, `unsafe`, `task.scope`

```ebnf
PrimaryExpr     ::= INT_LIT | FLOAT_LIT | CHAR_LIT | STRING_LIT | BOOL_LIT
                  | IDENT
                  | "self"
                  | "(" ParenTail? ")"
                  | "[" ArrayElemList? "]"
                  | Block
                  | IfExpr
                  | MatchExpr
                  | FreezeExpr
                  | UnsafeExpr
                  | TaskScopeExpr
                  | SizeofExpr
                  | AlignofExpr
                  | ClosureExpr

ParenTail       ::= Expr ("," (Expr ("," Expr)* ","?)?)?
ArrayElemList   ::= Expr (";" ConstExpr | ("," Expr)* ","?)

IfExpr          ::= "if" Expr Block ("else" (IfExpr | Block))?

MatchExpr       ::= "match" Expr "{" MatchArmList? "}"
MatchArmList    ::= MatchArm ("," MatchArm)* ","?
MatchArm        ::= Pattern ("if" Expr)? "=>" Expr

FreezeExpr      ::= "freeze" "(" FreezeBind ("," FreezeBind)* ","? ")" Block
FreezeBind      ::= IDENT ("as" IDENT)?

UnsafeExpr      ::= "unsafe" Block

TaskScopeExpr   ::= "task" "." "scope" "(" IDENT ")" Block  (* parsed in V0; runtime in V1 *)

SizeofExpr      ::= "sizeof" "[" Type "]"
AlignofExpr     ::= "alignof" "[" Type "]"

ClosureExpr     ::= "fn" "(" ParamList? ")" ReturnSpec? Block
```

### 2.10 Patterns

```ebnf
Pattern         ::= "_"
                  | INT_LIT | FLOAT_LIT | CHAR_LIT | STRING_LIT | BOOL_LIT
                  | "(" PatternList? ")"
                  | IDENT PatternIdentTail?

PatternIdentTail::= "::" IDENT ("::" IDENT)* PatternPayload?
                  | PatternPayload

PatternPayload  ::= "(" PatternList? ")"
                  | "." "{" FieldPatList? "}"

PatternList     ::= Pattern ("," Pattern)* ","?
FieldPatList    ::= FieldPat ("," FieldPat)* ","?
FieldPat        ::= IDENT (":" Pattern)?
```

### 2.11 Restricted `ConstExpr` Sub-Grammar (`Value` & `Layout` Units Only)

```ebnf
ConstExpr       ::= ConstOrExpr
ConstOrExpr     ::= ConstAndExpr ( "||" ConstAndExpr )*
ConstAndExpr    ::= ConstCmpExpr ( "&&" ConstCmpExpr )*
ConstCmpExpr    ::= ConstBitOr   ( CmpOp ConstBitOr )?
ConstBitOr      ::= ConstBitXor  ( "|" ConstBitXor )*
ConstBitXor     ::= ConstBitAnd  ( "^" ConstBitAnd )*
ConstBitAnd     ::= ConstShift   ( "&" ConstShift )*
ConstShift      ::= ConstAdd     ( ("<<" | ">>") ConstAdd )*
ConstAdd        ::= ConstMul     ( ("+" | "-" | "+%" | "-%" | "+|" | "-|") ConstMul )*
ConstMul        ::= ConstCast    ( ("*" | "/" | "%" | "*%" | "*|") ConstCast )*
ConstCast       ::= ConstUnary   ( "as" Type )*
ConstUnary      ::= ("-" | "!" | "~") ConstUnary
                  | ConstPrimary

ConstPrimary    ::= INT_LIT | FLOAT_LIT | CHAR_LIT | STRING_LIT | BOOL_LIT
                  | IDENT ("::" IDENT)* ("." "{" ConstFieldInitList? "}")?
                  | "(" ConstExpr ("," ConstExpr)* ","? ")"
                  | "[" ConstExpr (";" ConstExpr | ("," ConstExpr)* ","?) "]"
                  | "sizeof" "[" Type "]"
                  | "alignof" "[" Type "]"
                  | "if" ConstExpr "{" ConstExpr "}" "else" "{" ConstExpr "}"

ConstFieldInitList ::= IDENT ":" ConstExpr ("," IDENT ":" ConstExpr)* ","?
```
*(Function calls `(...)` are syntactically absent from `ConstPrimary`, enforcing `INV-06` at parse time.)*

---

## 3. Hermetic `.arvel.api` / `.arvel.impl` Module Firewall

### 3.1 File Mapping, Implicit Binding & Allowed Constructs
Every logical module `pkg::a::b` consists of:
- **Exactly one** interface file: `a/b.arvel.api` starting with `api module pkg::a::b;`.
- **Zero or more** implementation files: `a/b.arvel.impl` (or `a/b_*.arvel.impl`) starting with `impl module pkg::a::b;`.

**Implicit `.arvel.impl` -> `.arvel.api` Binding:**
An `.arvel.impl` file declaring `impl module pkg::a::b;` automatically binds to its owning `a/b.arvel.api` without an explicit `import`. All symbols (including `priv` struct fields) declared in `a/b.arvel.api` are in scope inside `a/b.arvel.impl`. Importing any `.arvel.impl` file—directly or via a private symbol—is a hard compile error (`E-MOD-001`).

| Construct | `.arvel.api` File | `.arvel.impl` File |
|---|---|---|
| `import` of another module's `.arvel.api` | Allowed | Allowed |
| `import` of any `.arvel.impl` file | **FORBIDDEN** (`E-MOD-001`) | **FORBIDDEN** (`E-MOD-001`) |
| `pub` / `pkg` `struct`, `enum`, `interface`, `type`, `const` | Allowed | **FORBIDDEN** (`E-MOD-004`) |
| `priv` `struct` fields (for `Layout` calculation) | Allowed (inaccessible by name outside owning `.arvel.impl`) | Allowed (in `priv` structs) |
| `priv` top-level helper types / functions / consts | **FORBIDDEN** (`E-MOD-005`) | Allowed (file-local scope) |
| `fn` signature without body (`fn f(...) -> T;`) | Allowed | **FORBIDDEN** |
| Non-`@specialize` `fn` definition with body (`{ ... }`) | **FORBIDDEN** (`E-MOD-002`) | Allowed |
| Opt-in cross-module `@specialize` generic `fn` with body (`{ ... }`) | **REQUIRED** for cross-module specialization (`INV-05`, `INV-09`) | Allowed only for same-module `@specialize` (never read downstream) |
| `impl` header (method signatures + associated types) | Required for all `pub`/`pkg` impls | **FORBIDDEN** without body |
| `impl` block (method bodies) | **FORBIDDEN** (`E-MOD-002`) except opt-in `@specialize` generic methods | Required (must match `.arvel.api` header 1:1) |

### 3.2 Canonical `BLAKE3` Interface Hashing (`ModuleApiHash`)
To guarantee `INV-05`, `INV-06`, `INV-08`, and **RL-1** (editing any `.arvel.impl` file triggers **0** downstream recomputations in both Debug and Release builds):

1. Every `.arvel.api` file produces `Layout`, `Type`, and `Value` units (plus optional isolated `SpecBodyHash` digests ONLY for opt-in `@specialize` bodies explicitly placed in `.arvel.api`).
2. Each exported item in `.arvel.api` is hashed canonically via `BLAKE3` over its `InternPool` representation (stripping comments, whitespace, and byte-offset spans):
   - **`LayoutHash(TypeId)`:** `BLAKE3(tag="LAYOUT" || stable_abi_flag || repr_size || repr_align || field_layouts)`.
   - **`TypeHash(DeclId)`:** `BLAKE3(tag="TYPE" || symbol_path || generic_param_bounds || param_modes || param_type_hashes || return_mode || return_type_hash || fn_qualifiers || specialize_flag)`.
   - **`ValueHash(ConstId)`:** `BLAKE3(tag="VALUE" || type_hash || canonical_const_bytes)`.
   - **`ImplHeaderHash(ImplId)`:** `BLAKE3(tag="IMPL" || interface_type_hash || target_type_hash || sorted_method_type_hashes)`.
   - **`SpecBodyHash(FnId)` (Release-only, opt-in `.arvel.api` `@specialize` kernels only):** `BLAKE3(tag="SPECBODY" || normalized_zir_bytes)`.
3. **`ModuleApiHash(ModId)`:**
   $$\text{ModuleApiHash}(M) = \text{BLAKE3}\big(\text{tag}=\text{"API"} \;\|\; \text{sort}_{name}\{(n, \text{ItemHash}(n))\} \;\|\; \text{sort}_{dep}\{\text{DepApiHash}(d)\}\big)$$
   where `DepApiHash(d)` includes ONLY the `ItemHash` digests of foreign symbols actually referenced in $M$'s `.arvel.api` signatures/layouts.
4. **100% `.arvel.impl` Firewall Proof:**
   - `.arvel.impl` files are **never** inputs to `Layout`, `Type`, `Value`, `SpecBodyHash`, or `ModuleApiHash` — in Debug **or** Release.
   - Modifying any function `Body` in `.arvel.impl`, adding/removing `priv` helpers, or reformatting `.arvel.impl` leaves `ModuleApiHash` bit-for-bit identical, causing Salsa Red-Green backdating to short-circuit with **0** downstream invalidations.
   - Editing an opt-in `@specialize` body inside `.arvel.api` updates `SpecBodyHash(FnId)` (invalidating Release specialization consumers of that kernel, while Debug/Dev polymorphic callers depend only on `TypeHash` and remain un-invalidated!).

### 3.3 Strict Orphan Rules (Modular Coherence)
An interface implementation `impl[Params] Interface[IArgs] for TargetType` declared in package `P` is valid **iff**:
1. **Local Interface:** `Interface` is defined in package `P`; **OR**
2. **Local Fundamental Target:** The outermost type constructor of `TargetType` is a nominal `struct` or `enum` defined in package `P` (not a bare generic type parameter `T`, not a foreign type, and not a primitive).

Additional coherence rules:
- **No overlapping impls:** Within package `P`, two `impl` blocks for the same `Interface` whose target types unify under substitution fail with `E-MOD-003`.
- **Local verification:** Every `pub`/`pkg` `impl` header appears in an `.arvel.api` file within package `P`. Coherence is checked locally using only `.arvel.api` files of `P` and its direct dependencies—never whole-program search.

### 3.4 Deterministic Name Resolution (Zero Wildcard Injection)
- Every cross-module symbol reference must be explicitly imported via `import pkg::mod;`, `import pkg::mod as alias;`, or `import pkg::mod::{A, B as C};`.
- Wildcard imports (`import pkg::mod::*;`) and `usingnamespace` are syntax errors (`P-07`).
- Lookup order for an unqualified `IDENT` is strictly deterministic:
  1. Lexical local scopes (innermost block -> enclosing function parameters -> function generic parameters).
  2. Current `.arvel.impl` file `priv` declarations (only when resolving inside `.arvel.impl`).
  3. Current module `.arvel.api` top-level declarations (and enclosing `struct`/`enum`/`interface`/`impl` generic parameters).
  4. Explicit `import` bindings in the current file (duplicate imported names are a hard error `E-RES-001`; imports never silently shadow each other).
  5. Built-in core prelude (`bool`, `i8`..`i64`, `u8`..`u64`, `isize`, `usize`, `f32`, `f64`, `char`, `str`, `Slice`, `Option`, `Result`, `Arena`, `Handle`, `Shared`, `CancelToken`).

---

## 4. Metaprogramming & Const-Eval Boundaries

### 4.1 Pure Acyclic `ConstExpr` Evaluation (`Value` & `Layout` Units Only)
To enforce `INV-06` and **RL-1**, `const` evaluation is restricted to the `ConstExpr` sub-grammar (Section 2.11):
- **Allowed:** Primitive/aggregate literals, references to other `const` `Value`s (acyclic DAG; cycles fail with `E-CONST-002`), explicit arithmetic (`+`/`-`/`*`/`/` trap on overflow as a compile error; `+%`/`-%`/`*%` wrap; `+|`/`-|`/`*|` saturate), bitwise/logical/comparison ops, `sizeof[T]`, `alignof[T]`, `as` primitive casts, and `if` expressions over `ConstExpr`.
- **Forbidden:** Calling any `fn` body (`E-CONST-001`), heap/`Arena` allocation, `Shared[T]`, raw pointer dereference, `unsafe`, I/O, or host-nondeterministic queries.
- **Determinism:** Exact target-width two's-complement and IEEE-754 software arithmetic produces identical `ValueHash` digests across all host platforms.

### 4.2 Hygienic, Schema-Bounded `@derive(...)` (Zero Token Proc-Macros)
Standard interface implementations are synthesized via compiler-known `@derive(...)` attributes on `struct`/`enum` declarations in `.arvel.api` — never arbitrary token-stream procedural macros (`P-08`):

```arvel
@stable_abi
@derive(Eq, Hash, Debug, Clone)
pub struct Vertex {
    pub id: u32,
    pub weight: f32,
}
```

- **V0 Built-in Derivable Interfaces:** `Eq`, `Hash`, `Debug`, `Clone`, `Copy`.
- **Compilation Contract:**
  1. **Schema-Bounded:** Inspects only `Layout` and `Type` metadata in `.arvel.api` (field names, field types, variant tags, generic parameters). Never reads `.arvel.impl` files or executes user code.
  2. **Automatic Bounds:** For `struct Pair[A, B]`, `@derive(Eq)` emits `impl[A: Eq, B: Eq] Eq for Pair[A, B]` into the module's `.arvel.api` interface table.
  3. **Hygienic Synthesis:** Emits SemIR/AIR leaf `Body` units referencing canonical `InternPool` symbol IDs directly (immune to local shadowing).
  4. **Verification:** `@derive(Copy)` fails with `E-DRV-001` if any field is non-`Copy` (`Arena[T]`, `Shared[T]`, custom drop). Unknown derive names fail with `E-DRV-002`.

---

## 5. Adversarial Grammar & Module Test Suite (15 Cases)

All 15 cases below are mandatory V0 parser and module-resolver conformance tests.

### Case 1: Generic Call Inside Comparison & Logical Expression (VALID)
```arvel
let ok = a < parse::[i32](s)? && b > max::[i32](x, y);
```
**Expected Parse Tree:**
```text
LocalDeclStmt(let, Pat(ok), None,
  BinOp(&&,
    BinOp(<, Ident(a), Try(Call(GenericArgs(Ident(parse), [Type(i32)]), [Ident(s)]))),
    BinOp(>, Ident(b), Call(GenericArgs(Ident(max), [Type(i32)]), [Ident(x), Ident(y)]))
  ))
```
*Verifies:* Zero `<` vs generic ambiguity (`INV-04`); `?` binds tighter than `<`.

### Case 2: Generic Type Instantiation + Chained Indexing (VALID)
```arvel
let val = Matrix::[f64]::identity()[i][j];
```
**Expected Parse Tree:**
```text
LocalDeclStmt(let, Pat(val), None,
  Index(
    Index(
      Call(PathSeg(GenericArgs(Ident(Matrix), [Type(f64)]), identity), []),
      Ident(i)),
    Ident(j)))
```
*Verifies:* `::[f64]` is unconditionally generic args; `[i]` and `[j]` are unconditionally indexing (`INV-04`, Section 1.4).

### Case 3: Nested `match` with Guard, Destructuring, and `?` Propagation (VALID)
```arvel
match fetch(let id)? {
    Option::Some(entry) if entry.active => match entry.kind {
        Kind::Leaf(v) => v,
        Kind::Node.{ left, right } => sum(let left, let right),
    },
    Option::None => 0,
}
```
**Expected Parse Tree:**
```text
MatchExpr(
  scrutinee = Try(Call(Ident(fetch), [CallArg(Let, Ident(id))])),
  arms = [
    MatchArm(
      pat = VariantPat(Option::Some, [Bind(entry)]),
      guard = Some(Field(Ident(entry), active)),
      body = MatchExpr(
        scrutinee = Field(Ident(entry), kind),
        arms = [
          MatchArm(VariantPat(Kind::Leaf, [Bind(v)]), None, Ident(v)),
          MatchArm(StructVariantPat(Kind::Node, [left, right]), None, Call(Ident(sum), ...))
        ])),
    MatchArm(VariantPat(Option::None, []), None, IntLit(0))
  ])
```
*Verifies:* Nested `match`, guards, `.{}` struct-variant patterns, and comma separation parse in 1-token lookahead.

### Case 4: Chained `inout` Projection, `sink` Call, and `yield fn` Signature (VALID)
```arvel
pub yield fn edge_mut(inout self: Graph, let h: Handle[Node], let i: usize) -> inout Edge;
// Call site:
transfer(inout graph[src_h].edges[idx], sink payload);
```
**Expected Parse Tree (Call Site):**
```text
ExprStmt(
  Call(Ident(transfer), [
    CallArg(Inout, Index(Field(Index(Ident(graph), Ident(src_h)), edges), Ident(idx))),
    CallArg(Sink, Ident(payload))
  ]))
```
*Verifies:* `inout`/`sink` dispatch on 1-token lookahead in `CallArg`; `yield fn ... -> inout Edge` parses cleanly (`INV-01`, `INV-02`).

### Case 5: Struct Literal Inside `if` Condition (VALID)
```arvel
if Point.{ x: 1, y: 2 } == origin {
    reset(inout cursor);
}
```
**Expected Parse Tree:**
```text
IfExpr(
  cond = BinOp(==, StructLit(Ident(Point), [x: 1, y: 2]), Ident(origin)),
  then = Block([ExprStmt(Call(Ident(reset), [CallArg(Inout, Ident(cursor))]))]),
  else = None)
```
*Verifies:* `.{ ... }` eliminates the Rust/C++ struct-literal vs block-body conflict (`INV-04`).

### Case 6: Opt-In Cross-Module `@specialize` Generic Kernel in `.arvel.api` (VALID)
```arvel
// In math/sort.arvel.api:
api module app::math::sort;

@specialize
pub fn min_of[T: Ord](let a: T, let b: T) -> T {
    if a.cmp(let b) <= 0 { a } else { b }
}
```
**Expected Parse Tree:** `ApiItem([Attr(specialize)], Pub, FnApiDecl(FnSig(min_of, [T: Ord], ...), Block(...)))`.
*Verifies:* Cross-module `@specialize` kernels declare their body in `.arvel.api`, preserving the 100% `.arvel.impl` firewall (`INV-05`, `INV-09`).

### Case 7: `@stable_abi` Struct with `Arena`/`Handle` & `freeze` Block (VALID)
```arvel
@stable_abi
pub struct MeshHeader { pub root: Handle[Node], pub count: u32 }

// Inside .arvel.impl body:
freeze (nodes as ro_nodes) {
    let n = ro_nodes[hdr.root];
}
```
**Expected Parse Tree:** `StructDecl` with `Attr(stable_abi)` and `FreezeExpr([FreezeBind(nodes, Some(ro_nodes))], Block(...))`.

### Case 8: Braceless `if` / Dangling `else` Attempt (REJECTED — `E-SYN-001`)
```arvel
if a
    if b
        f();
    else
        g();
```
**Rejection Rule:** `E-SYN-001: Expected '{' to start 'if' branch block; braceless control flow is forbidden.` (`INV-04`).

### Case 9: Angle-Bracket Generics (REJECTED — `E-SYN-002` / `P-05`)
```arvel
pub fn make() -> Vec<i32>;
```
**Rejection Rule:** `E-SYN-002: Unexpected token '<' after type 'Vec'; generic arguments must use '[...]' brackets.` (`INV-04`, `P-05`).

### Case 10: `.arvel.impl`-to-`.arvel.impl` Import (REJECTED — `E-MOD-001` / `P-10`)
```arvel
// In net/client.arvel.impl:
impl module app::net::client;
import app::net::socket.arvel.impl;
```
**Rejection Rule:**
- Syntactic: `E-SYN-003: Unexpected '.' in module path (expected ';', 'as', or '::').`
- Resolver (if targeting private `.arvel.impl` symbols via `import app::net::socket::{priv_helper};`): `E-MOD-001: Cannot import '.arvel.impl' unit or private symbol 'priv_helper'; cross-module imports must traverse '.arvel.api' boundaries.` (`INV-05`, `P-10`).

### Case 11: Wildcard Import / Scope Injection (REJECTED — `E-SYN-004` / `P-07`)
```arvel
import std::collections::*;
```
**Rejection Rule:** `E-SYN-004: Wildcard '*' is forbidden in import declarations; list imported symbols explicitly.` (`INV-05`, `P-07`).

### Case 12: Omitted Top-Level Type Signature (REJECTED — `E-SYN-005` / `INV-06`)
```arvel
pub const MAX_SIZE = 4096;
pub fn double(x) { x * 2 }
```
**Rejection Rule:**
- Line 1: `E-SYN-005: Expected ':' and explicit type annotation on top-level 'const' declaration.`
- Line 2: `E-SYN-005: Expected ':' and explicit parameter type on 'x' in top-level 'fn' signature.` (`INV-06`).

### Case 13: Non-`@specialize` Function Body Inside `.arvel.api` (REJECTED — `E-MOD-002` / `INV-05`)
```arvel
// In math/vec.arvel.api:
api module app::math::vec;
pub fn dot(let a: Vec3, let b: Vec3) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z
}
```
**Rejection Rule:** `E-MOD-002: Function bodies are forbidden in '.arvel.api' files unless annotated '@specialize' on a generic kernel; terminate declaration with ';' and place the body in '.arvel.impl'.` (`INV-05`, `INV-06`, `INV-09`).

### Case 14: Orphan Interface Implementation (REJECTED — `E-MOD-003` / `P-09`)
```arvel
// In package `my_app`:
api module my_app::fmt_ext;
import fmt_pkg::Display;
import uuid_pkg::Uuid;

pub impl Display for Uuid {
    fn fmt(let self: Uuid, inout out: Writer) -> Result[(), FmtError];
}
```
**Rejection Rule:** `E-MOD-003: Orphan impl violation: neither interface 'fmt_pkg::Display' nor target type 'uuid_pkg::Uuid' is defined in package 'my_app'.` (`INV-05`, `P-09`).

### Case 15: Runtime Function Call in `const` Expression (REJECTED — `E-CONST-001` / `INV-06`)
```arvel
pub const TABLE_LEN: usize = compute_len(16);
```
**Rejection Rule:** `E-CONST-001: Function calls are forbidden in 'const' expressions; 'Value' and 'Layout' units cannot depend on function 'Body' units.` (`INV-06`, `P-10`).
