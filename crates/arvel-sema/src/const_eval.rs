//! Pure, acyclic ConstExpr evaluator restricted strictly to Value and Layout units (INV-06).

use crate::types::{Ty, TypeLayout};
use arvel_base::{DiagBag, DiagCode, NodeId, Span};
use arvel_syntax::{Ast, NodeTag, TokenTag};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConstVal {
    Int(i128),
    Bool(bool),
}

impl ConstVal {
    pub fn as_u64(self) -> Option<u64> {
        match self {
            Self::Int(v) if v >= 0 => u64::try_from(v).ok(),
            _ => None,
        }
    }

    pub fn to_bytes(self) -> Vec<u8> {
        match self {
            Self::Int(v) => v.to_le_bytes().to_vec(),
            Self::Bool(b) => vec![b as u8],
        }
    }
}

pub struct ConstEnv<'a> {
    pub known_consts: &'a FxHashMap<String, ConstVal>,
    pub known_layouts: &'a FxHashMap<String, TypeLayout>,
    pub visiting: FxHashSet<String>,
}

pub fn eval_const_expr(
    ast: &Ast,
    src: &str,
    node: NodeId,
    env: &ConstEnv<'_>,
    diags: &mut DiagBag,
) -> Option<ConstVal> {
    if !node.is_valid() {
        return None;
    }
    let idx = node.index();
    let tok = ast.main_tokens[idx];
    let span = Span::new(ast.file, ast.tokens.starts[tok.index()], ast.tokens.starts[tok.index()] + 1);

    match ast.tags[idx] {
        NodeTag::LitInt => {
            let raw = ast.token_slice(src, tok).replace('_', "");
            let cleaned = raw
                .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                .trim_end_matches('_');
            let parsed = if let Some(h) = cleaned.strip_prefix("0x").or_else(|| cleaned.strip_prefix("0X")) {
                i128::from_str_radix(h, 16)
            } else if let Some(b) = cleaned.strip_prefix("0b").or_else(|| cleaned.strip_prefix("0B")) {
                i128::from_str_radix(b, 2)
            } else if let Some(o) = cleaned.strip_prefix("0o").or_else(|| cleaned.strip_prefix("0O")) {
                i128::from_str_radix(o, 8)
            } else {
                cleaned.parse::<i128>()
            };
            parsed.ok().map(ConstVal::Int)
        }
        NodeTag::LitBool => Some(ConstVal::Bool(ast.lhs[idx] != 0)),
        NodeTag::ParenExpr => eval_const_expr(ast, src, NodeId::new(ast.lhs[idx]), env, diags),
        NodeTag::IdentExpr => {
            let name = ast.token_slice(src, tok);
            if env.visiting.contains(name) {
                diags.push(
                    DiagCode::EConst002,
                    span,
                    format!("cyclic const dependency involving '{name}'"),
                );
                return None;
            }
            if let Some(&v) = env.known_consts.get(name) {
                Some(v)
            } else {
                None
            }
        }
        NodeTag::UnaryExpr => {
            let inner = eval_const_expr(ast, src, NodeId::new(ast.lhs[idx]), env, diags)?;
            match (ast.tokens.tags[tok.index()], inner) {
                (TokenTag::Minus, ConstVal::Int(v)) => v.checked_neg().map(ConstVal::Int),
                (TokenTag::Bang, ConstVal::Bool(b)) => Some(ConstVal::Bool(!b)),
                (TokenTag::Tilde, ConstVal::Int(v)) => Some(ConstVal::Int(!v)),
                _ => None,
            }
        }
        NodeTag::BinaryExpr => {
            let l = eval_const_expr(ast, src, NodeId::new(ast.lhs[idx]), env, diags)?;
            let r = eval_const_expr(ast, src, NodeId::new(ast.rhs[idx]), env, diags)?;
            match (ast.tokens.tags[tok.index()], l, r) {
                (TokenTag::Plus, ConstVal::Int(a), ConstVal::Int(b)) => match a.checked_add(b) {
                    Some(v) => Some(ConstVal::Int(v)),
                    None => {
                        diags.push(DiagCode::EConst002, span, "integer overflow in const addition");
                        None
                    }
                },
                (TokenTag::Minus, ConstVal::Int(a), ConstVal::Int(b)) => a.checked_sub(b).map(ConstVal::Int),
                (TokenTag::Star, ConstVal::Int(a), ConstVal::Int(b)) => a.checked_mul(b).map(ConstVal::Int),
                (TokenTag::Slash, ConstVal::Int(a), ConstVal::Int(b)) => {
                    if b == 0 {
                        diags.push(DiagCode::EConst002, span, "division by zero in const expression");
                        None
                    } else {
                        a.checked_div(b).map(ConstVal::Int)
                    }
                }
                (TokenTag::PlusPct, ConstVal::Int(a), ConstVal::Int(b)) => {
                    Some(ConstVal::Int((a as i64).wrapping_add(b as i64) as i128))
                }
                (TokenTag::MinusPct, ConstVal::Int(a), ConstVal::Int(b)) => {
                    Some(ConstVal::Int((a as i64).wrapping_sub(b as i64) as i128))
                }
                (TokenTag::StarPct, ConstVal::Int(a), ConstVal::Int(b)) => {
                    Some(ConstVal::Int((a as i64).wrapping_mul(b as i64) as i128))
                }
                (TokenTag::PlusPipe, ConstVal::Int(a), ConstVal::Int(b)) => {
                    Some(ConstVal::Int((a as i64).saturating_add(b as i64) as i128))
                }
                (TokenTag::Shl, ConstVal::Int(a), ConstVal::Int(b)) => {
                    Some(ConstVal::Int(a.wrapping_shl((b as u32) & 63)))
                }
                (TokenTag::Shr, ConstVal::Int(a), ConstVal::Int(b)) => {
                    Some(ConstVal::Int(a.wrapping_shr((b as u32) & 63)))
                }
                (TokenTag::Pipe, ConstVal::Int(a), ConstVal::Int(b)) => {
                    Some(ConstVal::Int(a | b))
                }
                (TokenTag::Amp, ConstVal::Int(a), ConstVal::Int(b)) => Some(ConstVal::Int(a & b)),
                (TokenTag::Caret, ConstVal::Int(a), ConstVal::Int(b)) => Some(ConstVal::Int(a ^ b)),
                (TokenTag::EqEq, ConstVal::Int(a), ConstVal::Int(b)) => Some(ConstVal::Bool(a == b)),
                (TokenTag::BangEq, ConstVal::Int(a), ConstVal::Int(b)) => Some(ConstVal::Bool(a != b)),
                (TokenTag::Lt, ConstVal::Int(a), ConstVal::Int(b)) => Some(ConstVal::Bool(a < b)),
                (TokenTag::LtEq, ConstVal::Int(a), ConstVal::Int(b)) => Some(ConstVal::Bool(a <= b)),
                (TokenTag::Gt, ConstVal::Int(a), ConstVal::Int(b)) => Some(ConstVal::Bool(a > b)),
                (TokenTag::GtEq, ConstVal::Int(a), ConstVal::Int(b)) => Some(ConstVal::Bool(a >= b)),
                (TokenTag::AmpAmp, ConstVal::Bool(a), ConstVal::Bool(b)) => Some(ConstVal::Bool(a && b)),
                (TokenTag::PipePipe, ConstVal::Bool(a), ConstVal::Bool(b)) => Some(ConstVal::Bool(a || b)),
                _ => None,
            }
        }
        NodeTag::SizeofExpr | NodeTag::AlignofExpr => {
            let ty_node = NodeId::new(ast.lhs[idx]);
            let ty_name = ast.token_slice(src, ast.main_tokens[ty_node.index()]);
            let layout = Ty::from_primitive_name(ty_name)
                .and_then(|t| TypeLayout::builtin_layout(&t))
                .or_else(|| env.known_layouts.get(ty_name).copied())
                .unwrap_or(TypeLayout::new(8, 8));
            let val = if ast.tags[idx] == NodeTag::SizeofExpr {
                layout.size
            } else {
                layout.align
            };
            Some(ConstVal::Int(val as i128))
        }
        NodeTag::IfExpr => {
            let ms = ast.lhs[idx] as usize;
            let cond = eval_const_expr(ast, src, NodeId::new(ast.extra_data[ms]), env, diags)?;
            match cond {
                ConstVal::Bool(true) => {
                    eval_const_expr(ast, src, NodeId::new(ast.extra_data[ms + 1]), env, diags)
                }
                ConstVal::Bool(false) => {
                    eval_const_expr(ast, src, NodeId::new(ast.extra_data[ms + 2]), env, diags)
                }
                _ => None,
            }
        }
        _ => None,
    }
}
