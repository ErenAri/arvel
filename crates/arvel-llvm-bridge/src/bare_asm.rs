// Inline assembly is a trusted, freestanding boundary. Reject malformed
// constraints before passing a template to LLVM's integrated assembler.
use super::{BareTarget, CanonFn, CanonOp, CanonTy};
use arvel_abi::canon_ir::ValId;

pub(super) fn expression(
    target: Option<BareTarget>,
    f: &CanonFn,
    args: &[ValId],
) -> Result<String, String> {
    let Some(arch @ (BareTarget::Aarch64 | BareTarget::Riscv64)) = target else {
        return Err("rt_asm_i64 requires a freestanding 64-bit target".into());
    };
    let [template, constraints, inputs @ ..] = args else {
        return Err("rt_asm_i64 requires a template and constraints".into());
    };
    let find = |id| f.blocks.iter().flat_map(|b| &b.insts).find(|i| i.id == id);
    let literal = |id| match find(id).map(|i| &i.op) {
        Some(CanonOp::ConstStr { bytes, .. }) if bytes.iter().all(|b| matches!(b, 32..=126) && *b != 34 && *b != 92) =>
            Ok(String::from_utf8(bytes.clone()).unwrap()),
        _ => Err("assembly templates and constraints must be printable string literals"),
    };
    let text = literal(*template)?;
    let spec = literal(*constraints)?;
    let mut parts = spec.split(',');
    if !matches!(parts.next(), Some("=r" | "=&r")) || inputs.len() > 6 {
        return Err("expected one =r or =&r output and at most six inputs".into());
    }
    let mut operands = Vec::new();
    for &id in inputs {
        if parts.next() != Some("r") || !matches!(find(id), Some(i) if i.ty == CanonTy::I64) {
            return Err("each assembly input requires one r constraint and an i64 value".into());
        }
        operands.push(format!("i64 %v{id}"));
    }
    for clobber in parts {
        let valid = clobber == "~{memory}" || match arch {
            BareTarget::Aarch64 => matches!(clobber, "~{cc}" | "~{x9}" | "~{x10}" | "~{x11}"),
            BareTarget::Riscv64 => matches!(clobber, "~{t0}" | "~{t1}" | "~{t2}"),
            _ => false,
        };
        if !valid { return Err(format!("unsupported assembly clobber {clobber}")); }
    }
    let mut used = vec![false; inputs.len()+1];
    let mut it = text.bytes().peekable();
    while let Some(c) = it.next() {
        if c == b'$' {
            let Some(digit @ b'0'..=b'6') = it.next() else { return Err("invalid assembly placeholder".into()) };
            if it.peek().is_some_and(u8::is_ascii_digit) { return Err("invalid assembly placeholder".into()); }
            let Some(flag) = used.get_mut((digit-b'0') as usize) else { return Err("assembly operand out of range".into()) };
            *flag = true;
        }
    }
    if !used.into_iter().all(|u| u) { return Err("unused assembly operand".into()); }
    Ok(format!("asm sideeffect \"{text}\", \"{spec}\"({})", operands.join(", ")))
}
