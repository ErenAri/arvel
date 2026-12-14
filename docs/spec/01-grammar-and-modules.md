# Specification 01: Grammar, Lexical Structure, and Module System

> **Status:** V0 Specification
> **Invariant Compliance:** Implements `INV-04`, `INV-05`, `INV-06`, `INV-07`, `INV-08`, `INV-14`, `INV-15`; interoperates with `INV-01`, `INV-02`, `INV-03`, `INV-09`, `INV-10`, `INV-13`.
> **Prohibition Audit:** Zero violations of `P-01`–`P-15` (specifically enforces `P-05`, `P-06`, `P-07`, `P-08`, `P-09`, `P-10`).

---

## 1. Lexical Structure & `flap` Separability

### 1.1 Source Encoding & Whitespace
- Source files are UTF-8 encoded (BOM rejected).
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
*(No contextual keywords in V0. Every keyword is unconditionally reserved across all contexts.)*

#### Punctuation & Operators
```text
Delimiters:  (  )  [  ]  {  }  ,  ;  :  ::  .  ..  ..=  ->  =>  @  ?
Arithmetic:  +  -  *  /  %  +%  -%  *%  +|  -|  *|
Bitwise:     &  |  ^  ~  <<  >>
Logical:     &&  ||  !
Comparison:  ==  !=  <  <=  >  >=
Assignment:  =  +=  -=  *=  /=  %=  &=  |=  ^=  <<=  >>=
```

### 1.3 Proof of Context-Freedom, LL(1) Determinism, and `flap` Separability

Arvel satisfies the two formal requirements of `flap` separability (fused lexing and parsing):

1. **Lexical Separability (Context-Free DFA):**
   - **No multi-character token splitting:** Generic delimiters are `[` and `]`. Neither `[[` nor `]]` is a valid operator token; therefore nested generics `Map[K, Vec[V]]` always lex as `]`, `]` with zero ambiguity against `>>`.
   - **No `|` vs `||` splitting:** Anonymous functions use `fn(...)` syntax rather than `|...|`. Thus `||` is unambiguously `LOGICAL_OR` in all contexts.
   - **No `.` vs `..` vs `FLOAT_LIT` ambiguity:** A `.` following digits enters `FLOAT_LIT` if and only if the immediately following byte is `[0-9]`. Otherwise, maximal munch produces `..=` (3 bytes), `..` (2 bytes), or `.` (1 byte).
   - **Zero symbol-table feedback:** No token class depends on whether an `IDENT` names a type, value, or module.

2. **Syntactic Separability (Strict LL(1) / 1-Token Lookahead):**
   - **No `<T>` vs `<` ambiguity:** Generics use `[T]` in `Type` position and `::[T]` in `Expr` position. In `Expr`, `a[b]` is unconditionally indexing and `a::[T]` is unconditionally generic instantiation.
   - **No struct-literal vs block ambiguity:** Struct construction uses `TypePath.{ field: expr }` (`.` followed by `{`). Bare `{` is never a postfix operator on `Expr`, so `if cond { ... }`, `while cond { ... }`, and `match expr { ... }` terminate `Expr` deterministically at `{` without parser-mode flags.
   - **No dangling-`else` ambiguity:** Both `then` and `else` arms of `IfExpr` require mandatory `{ ... }` (`Block`) delimiters (or `else if ...`).
   - **No `ExprStmt` vs `AssignStmt` vs `TailExpr` ambiguity:** All three are left-factored behind a single `Expr` parse inside `Block`, dispatched on 1-token lookahead (`AssignOp` vs `;` vs `}`).
   - **No left recursion:** All precedence-governed binary expressions use iterative Pratt/precedence-climbing loops (isomorphic to right-factored LL(1)).

Because both lexical and syntactic separability hold with 1-token lookahead, a compiler frontend can fuse lexing directly into recursive-descent parser states (single byte-stream pass straight into 32-bit SoA AST tables per `INV-07`) and parse all `.api`/`.impl` files in parallel without synchronization.

---

## 2. Complete V0 Concrete Grammar (EBNF)

Conventions: `"tok"` = terminal, `A?` = optional, `A*` = zero or more, `A+` = one or more, `(A | B)` = alternation. Every alternation below has pairwise-disjoint `FIRST` sets.

### 2.1 Compilation Units & Module Headers

```ebnf
SourceFile      ::= ApiFile | ImplFile

ApiFile         ::= "api"  "module" ModulePath ";" ImportDecl* ApiItem* EOF
ImplFile        ::= "impl" "module" ModulePath ";" ImportDecl* ImplItem* EOF

ModulePath      ::= IDENT ("::" IDENT)*

ImportDecl      ::= "import" ModulePath ImportSuffix? ";"
ImportSuffix    ::= "as" IDENT
                  | "::" "{" ImportItem ("," ImportItem)* ","? "}"
ImportItem      ::= IDENT ("as" IDENT)?
```

### 2.2 Attributes & Visibility

```ebnf
Attr            ::= "@" IDENT ("(" AttrArgList? ")")?
AttrArgList     ::= AttrArg ("," AttrArg)* ","?
AttrArg         ::= IDENT ("=" ConstExpr)? | ConstExpr

Vis             ::= "pub" | "pkg" | "priv"
```
*(In `.api` files, top-level items must use `pub` or `pkg`; `priv` is only permitted on `struct` fields. In `.impl` files, top-level items may be `priv`, or omit visibility when implementing a declaration already declared in `.api`.)*

### 2.3 Top-Level Declarations (`.api` vs `.impl`)

```ebnf
ApiItem         ::= Attr* ApiVis ApiDecl
ApiVis          ::= "pub" | "pkg"

ApiDecl         ::= StructDecl
                  | EnumDecl
                  | InterfaceDecl
                  | TypeAliasDecl
                  | ConstDecl
                  | FnSigDecl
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
FnSigDecl       ::= FnSig ";"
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
ImplHeaderMember::= Attr* FnSig ";"
                  | "type" IDENT "=" Type ";"

ImplBlockDecl   ::= "impl" GenericParams? TypePath ("for" Type)? WhereClause?
                    "{" ImplBlockMember* "}"
ImplBlockMember ::= Attr* FnDefDecl
                  | "type" IDENT "=" Type ";"
```

*(Note: `impl Type { ... }` defines inherent methods; `impl Interface for Type { ... }` implements an interface. Both are left-factored on the optional `"for" Type` after `TypePath` — strictly LL(1).)*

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
*(First-class arena and shared types use standard `TypePath` syntax: `Arena[Node]`, `Handle[Node]`, `Shared[State]`, `Result[T, E]`, `Option[T]`.)*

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

TaskScopeExpr   ::= "task" "." "scope" "(" IDENT ")" Block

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
*(Notice: function call `(...)` is syntactically absent from `ConstPrimary`. See Section 4.1.)*

---

## 3. Separate Compilation & Module Contract (`.api` / `.impl`)

### 3.1 File Mapping & Allowed Constructs
Every logical module `pkg::a::b` consists of:
- **Exactly one** interface file: `a/b.api` starting with `api module pkg::a::b;`.
- **Zero or more** implementation files: `a/b.impl` (or `a/b_*.impl`) starting with `impl module pkg::a::b;`.

| Construct | `.api` File | `.impl` File |
|---|---|---|
| `import` of another module's `.api` | Allowed | Allowed |
| `import` of any `.impl` file | **FORBIDDEN** (`E-MOD-001`) | **FORBIDDEN** (`E-MOD-001`) |
| `pub` / `pkg` `struct`, `enum`, `interface`, `type`, `const` | Allowed | **FORBIDDEN** (`E-MOD-004`) |
| `priv` `struct` fields (for `Layout` calculation) | Allowed (inaccessible by name outside `.impl`) | Allowed (in `priv` structs) |
| `priv` top-level helper types / functions / consts | **FORBIDDEN** (`E-MOD-005`) | Allowed (file-local scope) |
| `fn` signature without body (`fn f(...) -> T;`) | Allowed | **FORBIDDEN** |
| `fn` definition with body (`fn f(...) -> T { ... }`) | **FORBIDDEN** (`E-MOD-002`) | Allowed |
| `impl` header (method signatures + associated types) | Required for all `pub`/`pkg` impls | **FORBIDDEN** without body |
| `impl` block (method bodies) | **FORBIDDEN** (`E-MOD-002`) | Required (must match `.api` header 1:1) |

### 3.2 Canonical Interface Hashing (`ModuleApiHash`)
To guarantee `INV-05`, `INV-06`, and `INV-08` (editing any `.impl` file triggers **0** downstream recomputations):

1. Every `.api` file produces three incremental query artifacts—`Layout`, `Type`, and `Value`—and **zero** `Body` artifacts.
2. Each exported item in `.api` is hashed canonically via `BLAKE3` over its `InternPool` representation (stripping comments, whitespace, and byte-offset spans):
   - **`LayoutHash(TypeId)`:** `BLAKE3(tag="LAYOUT" || stable_abi_flag || repr_size || repr_align || sorted_or_ordered_field_layouts)`.
   - **`TypeHash(DeclId)`:** `BLAKE3(tag="TYPE" || symbol_path || generic_param_bounds || param_modes || param_type_hashes || return_mode || return_type_hash || fn_qualifiers || @specialize_flag)`.
   - **`ValueHash(ConstId)`:** `BLAKE3(tag="VALUE" || type_hash || canonical_const_bytes)`.
   - **`ImplHeaderHash(ImplId)`:** `BLAKE3(tag="IMPL" || interface_type_hash || target_type_hash || sorted_method_type_hashes)`.
3. **`ModuleApiHash(ModId)`:**
   $$\text{ModuleApiHash}(M) = \text{BLAKE3}\big(\text{tag}=\text{"API"} \;\|\; \text{sort}_{name}\{(n, \text{ItemHash}(n))\} \;\|\; \text{sort}_{dep}\{\text{DepApiHash}(d)\}\big)$$
   where `DepApiHash(d)` includes ONLY the `ItemHash` digests of foreign symbols actually referenced in $M$'s `.api` signatures/layouts.
4. **Leaf Isolation Guarantee:**
   - Downstream modules depend exclusively on `(LayoutHash, TypeHash, ValueHash, ImplHeaderHash)` from `.api`.
   - `.impl` files are never read during `.api` parsing, name resolution, type checking, or `ModuleApiHash` computation.
   - Modifying any function `Body`, adding/removing `priv` items in `.impl`, or reformatting `.impl` leaves `ModuleApiHash` bit-for-bit identical, causing Salsa Red-Green backdating to short-circuit with **0** downstream invalidations.
   - If a `priv` field of a `pub struct` in `.api` changes its type or size, `LayoutHash` changes (invalidating downstream `Layout` consumers), while `TypeHash` of functions passing the struct opaquely via `let`/`inout` remains unchanged if the symbol identity is unchanged.

### 3.3 Strict Orphan Rules (Modular Coherence)
An interface implementation `impl[Params] Interface[IArgs] for TargetType` declared in package `P` is valid **if and only if**:
1. **Local Interface:** `Interface` is defined in package `P`; **OR**
2. **Local Fundamental Target:** The outermost type constructor of `TargetType` is a nominal `struct` or `enum` defined in package `P` (not a bare generic type parameter `T`, not a foreign type, and not a primitive).

Additional coherence rules:
- **No overlapping impls:** Within package `P`, two `impl` blocks for the same `Interface` whose target types unify under substitution are rejected with `E-MOD-003`.
- **Single home declaration:** Every `pub`/`pkg` `impl` header must appear in an `.api` file within package `P`. Coherence is verified locally using only `.api` files of `P` and its direct dependencies—never whole-program search.

### 3.4 Deterministic Name Resolution (Zero Wildcard Injection)
- Every cross-module symbol reference must be explicitly imported via `import pkg::mod;`, `import pkg::mod as alias;`, or `import pkg::mod::{A, B as C};`.
- Wildcard imports (`import pkg::mod::*;`) and namespace injection (`usingnamespace`) are syntax errors (`P-07`).
- Lookup order for an unqualified `IDENT` is strictly deterministic:
  1. Lexical local scopes (innermost block -> enclosing function parameters -> function generic parameters).
  2. Current `.impl` file `priv` declarations (only when resolving inside `.impl`).
  3. Current module `.api` top-level declarations (and enclosing `struct`/`enum`/`interface`/`impl` generic parameters).
  4. Explicit `import` bindings in the current file (duplicate imported names are a hard error `E-RES-001`; imports never silently shadow each other).
  5. Built-in core prelude (`bool`, `i8`..`i64`, `u8`..`u64`, `isize`, `usize`, `f32`, `f64`, `char`, `str`, `Option`, `Result`, `Arena`, `Handle`, `Shared`, `CancelToken`).

---

## 4. Metaprogramming & Const-Eval Boundaries

### 4.1 Restricted Pure `const` Evaluation (`Value` & `Layout` Units Only)
To preserve `INV-06` (function `Body` units are strict leaves), `const` evaluation is restricted to the `ConstExpr` sub-grammar (Section 2.11):
- **Allowed:** Primitive/aggregate literals, references to other `const` `Value`s (must form an acyclic DAG; cycles fail with `E-CONST-002`), explicit arithmetic (`+`/`-`/`*`/`/` trap on overflow as a compile error; `+%`/`-%`/`*%` wrap; `+|`/`-|`/`*|` saturate), bitwise/logical/comparison ops, `sizeof[T]`, `alignof[T]`, `as` primitive casts, and `if` expressions over `ConstExpr`.
- **Forbidden:**
  - Calling any `fn` body (`E-CONST-001`) — guarantees no `Value` or `Layout` query can ever depend on a `Body` query.
  - Heap or `Arena` allocation, `Shared[T]` creation, raw pointer dereferencing, `unsafe` blocks, I/O, or platform-nondeterministic queries.
- **Determinism:** All `const` integer/float evaluations use exact target-width two's-complement and IEEE-754 software arithmetic, producing identical `ValueHash` digests across all host platforms.

### 4.2 Hygienic, Schema-Bounded `@derive(...)` (Zero Token Proc-Macros)
Standard trait implementations are generated via compiler-known `@derive(...)` attributes on `struct` and `enum` declarations in `.api` files—never arbitrary token-stream procedural macros (`P-08`):

```arvel
@derive(Eq, Hash, Debug, Clone)
pub struct Vertex {
    pub id: u32,
    pub weight: f32,
}
```

- **V0 Built-in Derivable Interfaces:** `Eq`, `Hash`, `Debug`, `Clone`, `Copy`.
- **Compilation Contract:**
  1. **Schema-Bounded:** Derivation inspects only the type's `Layout` and `Type` metadata in `.api` (field names, field types, variant tags, generic parameters). It never reads `.impl` files or executes user code.
  2. **Automatic Bounds:** For a generic type `struct Pair[A, B]`, `@derive(Eq)` emits `impl[A: Eq, B: Eq] Eq for Pair[A, B]` into the module's `.api` interface table.
  3. **Hygienic Synthesis:** Generated method bodies are constructed directly as SemIR/AIR leaf `Body` units referencing canonical `InternPool` symbol IDs for core traits and methods (immune to local shadowing).
  4. **Verification:** `@derive(Copy)` fails with `E-DRV-001` if any field is non-`Copy` (e.g., `Shared[T]`, `Arena[T]`, or a type with custom destructor). Unknown derive names fail with `E-DRV-002`.

---

## 5. Negative & Edge-Case Grammar Tests

All 12 cases below serve as mandatory parser and module-resolver conformance tests for V0.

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
*Verifies:* `::[f64]` is unconditionally generic args; `[i]` and `[j]` are unconditionally indexing (`INV-04`).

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
  scrutinee = Try(Call(Ident(fetch), [Ident(id)])),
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

### Case 4: Chained `inout` Projection & `sink` Call Arguments (VALID)
```arvel
transfer(inout graph[src_h].edges[idx], sink payload);
```
**Expected Parse Tree:**
```text
ExprStmt(
  Call(Ident(transfer), [
    CallArg(Inout, Index(Field(Index(Ident(graph), Ident(src_h)), edges), Ident(idx))),
    CallArg(Sink, Ident(payload))
  ]))
```
*Verifies:* `inout` and `sink` dispatch on 1-token lookahead in `CallArg` and govern arbitrary postfix projection chains (`INV-01`, `INV-02`).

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
*Verifies:* `.{ ... }` completely eliminates the Rust/C++ struct-literal vs block-body conflict (`INV-04`).

### Case 6: Braceless `if` / Dangling `else` Attempt (REJECTED — `E-SYN-001`)
```arvel
if a
    if b
        f();
    else
        g();
```
**Rejection Rule:** `E-SYN-001: Expected '{' to start 'if' branch block; braceless control flow is forbidden.` (`INV-04`).

### Case 7: Angle-Bracket Generics (REJECTED — `E-SYN-002` / `P-05`)
```arvel
pub fn make() -> Vec<i32>;
```
**Rejection Rule:** `E-SYN-002: Unexpected token '<' after type 'Vec'; generic arguments must use '[...]' brackets.` (`INV-04`, `P-05`).

### Case 8: `.impl`-to-`.impl` Import (REJECTED — `E-MOD-001` / `P-10`)
```arvel
// In net/client.impl:
impl module app::net::client;
import app::net::socket.impl;
```
**Rejection Rule:**
- Syntactic: `E-SYN-003: Unexpected '.' in module path (expected ';' or '::').`
- Resolver (if targeting private `.impl` symbols via `import app::net::socket::{priv_helper};`): `E-MOD-001: Cannot import '.impl' unit or private symbol 'priv_helper'; cross-module imports must traverse '.api' boundaries.` (`INV-05`, `P-10`).

### Case 9: Wildcard Import / Scope Injection (REJECTED — `E-SYN-004` / `P-07`)
```arvel
import std::collections::*;
```
**Rejection Rule:** `E-SYN-004: Wildcard '*' is forbidden in import declarations; list imported symbols explicitly.` (`INV-05`, `P-07`).

### Case 10: Omitted Top-Level Type Signature (REJECTED — `E-SYN-005` / `INV-06`)
```arvel
pub const MAX_SIZE = 4096;
pub fn double(x) { x * 2 }
```
**Rejection Rule:**
- Line 1: `E-SYN-005: Expected ':' and explicit type annotation on top-level 'const' declaration.`
- Line 2: `E-SYN-005: Expected ':' and explicit parameter type on 'x' in top-level 'fn' signature.` (`INV-06`).

### Case 11: Function Body Inside `.api` File (REJECTED — `E-MOD-002` / `INV-05`)
```arvel
// In math/vec.api:
api module app::math::vec;
pub fn dot(let a: Vec3, let b: Vec3) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z
}
```
**Rejection Rule:** `E-MOD-002: Function bodies are forbidden in '.api' files; terminate declaration with ';' and place the body in '.impl'.` (`INV-05`, `INV-06`).

### Case 12: Orphan Interface Implementation (REJECTED — `E-MOD-003` / `P-09`)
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

### Case 13: Runtime Function Call in `const` Expression (REJECTED — `E-CONST-001` / `INV-06`)
```arvel
pub const TABLE_LEN: usize = compute_len(16);
```
**Rejection Rule:** `E-CONST-001: Function calls are forbidden in 'const' expressions; 'Value' and 'Layout' units cannot depend on function 'Body' units.` (`INV-06`, `P-10`).
