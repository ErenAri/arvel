//! Structured compiler diagnostics with canonical ARVEL error/warning codes.

use crate::FileId;
use std::fmt;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    pub file: FileId,
    pub start: u32,
    pub end: u32,
}

impl Span {
    #[inline]
    pub const fn new(file: FileId, start: u32, end: u32) -> Self {
        Self { file, start, end }
    }

    #[inline]
    pub const fn dummy() -> Self {
        Self {
            file: FileId::NONE,
            start: 0,
            end: 0,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DiagCode {
    // Syntax & Lexer (Spec 01)
    ESyn001, // Braceless control flow / expected '{'
    ESyn002, // Angle-bracket generics '<T>' forbidden (P-05)
    ESyn003, // Invalid token / unexpected '.' in module path
    ESyn004, // Wildcard import '*' / usingnamespace forbidden (P-07)
    ESyn005, // Missing mandatory top-level type annotation (INV-06)
    ESyn006, // Missing 'as <ident>' on dotted PlacePath in freeze

    // Module Firewall & Orphan Rules (Spec 01)
    EMod001, // Importing .arvel.impl or private symbol across modules (P-10)
    EMod002, // Non-@specialize function body inside .arvel.api (INV-05)
    EMod003, // Orphan or overlapping interface implementation (P-09)
    EMod004, // pub/pkg type/const/interface declared in .arvel.impl
    EMod005, // priv top-level helper declared in .arvel.api
    EMod006, // @specialize body in .arvel.api references .arvel.impl priv item
    EMod007, // Un-prefixed fn/impl in .arvel.impl has no matching .arvel.api decl

    // Name Resolution (Spec 01)
    ERes001, // Duplicate import binding / unresolved symbol

    // Pure Acyclic ConstExpr (Spec 01)
    EConst001, // Function call forbidden inside ConstExpr (INV-06)
    EConst002, // Cyclic const dependency or const overflow

    // Bounded @derive (Spec 01)
    EDrv001, // @derive(Copy) on type with non-Copy field
    EDrv002, // Unknown @derive interface name

    // Local Bidirectional Level-Based Inference (Spec 02)
    ETyp001, // Local region-bound Skolem type escapes lexical scope
    ETyp002, // Unresolved local metavariable; annotation required
    ETyp003, // Type or freeze-brand mismatch (incl. cross-arena PinnedHandle)
    ETyp004, // Infinite type (occurs check failure)

    // MVS Exclusivity, Projections, Arenas & Freeze (Spec 02)
    EMem001, // Use of moved value after 'sink'
    EMem002, // 'inout' parameter moved out and not reinitialized before exit
    EMem003, // Law of Exclusivity violation (overlapping mutable access)
    EMem004, // Storing second-class projection in struct/enum/container
    EMem005, // Yielding or returning projection past source scope
    EMem006, // Capturing 'inout' place across concurrent task.scope spawn
    EMem007, // Rebinding projection to outer-scope variable
    EMem008, // Mutating frozen arena inside 'freeze' region
    EMem009, // Use of Shared[T] inside @no_rc module/function
    EMem010, // Denied strong Shared[T] reference cycle under @deny(shared_cycles)

    // Warnings (Spec 02)
    WMem001, // Potential strong Shared[T] reference cycle
}

impl DiagCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ESyn001 => "E-SYN-001",
            Self::ESyn002 => "E-SYN-002",
            Self::ESyn003 => "E-SYN-003",
            Self::ESyn004 => "E-SYN-004",
            Self::ESyn005 => "E-SYN-005",
            Self::ESyn006 => "E-SYN-006",
            Self::EMod001 => "E-MOD-001",
            Self::EMod002 => "E-MOD-002",
            Self::EMod003 => "E-MOD-003",
            Self::EMod004 => "E-MOD-004",
            Self::EMod005 => "E-MOD-005",
            Self::EMod006 => "E-MOD-006",
            Self::EMod007 => "E-MOD-007",
            Self::ERes001 => "E-RES-001",
            Self::EConst001 => "E-CONST-001",
            Self::EConst002 => "E-CONST-002",
            Self::EDrv001 => "E-DRV-001",
            Self::EDrv002 => "E-DRV-002",
            Self::ETyp001 => "E-TYP-001",
            Self::ETyp002 => "E-TYP-002",
            Self::ETyp003 => "E-TYP-003",
            Self::ETyp004 => "E-TYP-004",
            Self::EMem001 => "E-MEM-001",
            Self::EMem002 => "E-MEM-002",
            Self::EMem003 => "E-MEM-003",
            Self::EMem004 => "E-MEM-004",
            Self::EMem005 => "E-MEM-005",
            Self::EMem006 => "E-MEM-006",
            Self::EMem007 => "E-MEM-007",
            Self::EMem008 => "E-MEM-008",
            Self::EMem009 => "E-MEM-009",
            Self::EMem010 => "E-MEM-010",
            Self::WMem001 => "W-MEM-001",
        }
    }

    pub const fn severity(self) -> Severity {
        match self {
            Self::WMem001 => Severity::Warning,
            _ => Severity::Error,
        }
    }
}

impl fmt::Display for DiagCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedSpan {
    pub span: Span,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: DiagCode,
    pub span: Span,
    pub message: String,
    pub related: Vec<RelatedSpan>,
}

impl Diagnostic {
    pub fn new(code: DiagCode, span: Span, message: impl Into<String>) -> Self {
        Self {
            code,
            span,
            message: message.into(),
            related: Vec::new(),
        }
    }

    pub fn with_related(mut self, span: Span, label: impl Into<String>) -> Self {
        self.related.push(RelatedSpan {
            span,
            label: label.into(),
        });
        self
    }

    #[inline]
    pub const fn is_error(&self) -> bool {
        matches!(self.code.severity(), Severity::Error)
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} (file={}, {}..{})",
            self.code, self.message, self.span.file.0, self.span.start, self.span.end
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct DiagBag {
    items: Vec<Diagnostic>,
}

impl DiagBag {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub fn push(&mut self, code: DiagCode, span: Span, message: impl Into<String>) {
        self.items.push(Diagnostic::new(code, span, message));
    }

    pub fn push_with_related(
        &mut self,
        code: DiagCode,
        span: Span,
        message: impl Into<String>,
        related_span: Span,
        related_label: impl Into<String>,
    ) {
        self.items.push(
            Diagnostic::new(code, span, message).with_related(related_span, related_label),
        );
    }

    pub fn extend(&mut self, other: DiagBag) {
        self.items.extend(other.items);
    }

    pub fn has_errors(&self) -> bool {
        self.items.iter().any(Diagnostic::is_error)
    }

    pub fn has_code(&self, code: DiagCode) -> bool {
        self.items.iter().any(|d| d.code == code)
    }

    pub fn items(&self) -> &[Diagnostic] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}
