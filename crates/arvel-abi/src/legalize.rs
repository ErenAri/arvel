//! Centralized Frontend ABI Lowering & Pre-LLVM SIMD Vector Legalization (Spec 04 Section 2).
//!
//! Runs BEFORE LLVM IR emission so Tier-1 (TPDE-LLVM / LLVM FastISel) and Tier-2 (LLVM -O2/-O3)
//! consume the EXACT same ABI-legalized, SIMD-legalized LLVM IR (`INV-10`, `INV-11`).

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TargetAbi {
    SysVAmd64,
    Win64,
    Aapcs64,
}

impl TargetAbi {
    pub fn host_default() -> Self {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            Self::Win64
        }
        #[cfg(all(not(target_os = "windows"), target_arch = "x86_64"))]
        {
            Self::SysVAmd64
        }
        #[cfg(target_arch = "aarch64")]
        {
            Self::Aapcs64
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldLayout {
    pub name: String,
    pub size: u64,
    pub align: u64,
    pub offset: u64,
    pub is_float: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegalizedStruct {
    pub name: String,
    pub stable_abi: bool,
    pub size: u64,
    pub align: u64,
    pub fields: Vec<FieldLayout>,
}

/// Compute struct layout:
/// - `@stable_abi`: exact C ABI declaration order (zero reordering).
/// - internal MVS structs: sorted by descending alignment to minimize padding.
pub fn legalize_struct(
    name: impl Into<String>,
    fields: &[(String, u64, u64, bool)], // (name, size, align, is_float)
    stable_abi: bool,
) -> LegalizedStruct {
    let mut order: Vec<usize> = (0..fields.len()).collect();
    if !stable_abi {
        order.sort_by(|&a, &b| fields[b].2.cmp(&fields[a].2));
    }
    let mut offset: u64 = 0;
    let mut max_align: u64 = 1;
    let mut out_fields = Vec::with_capacity(fields.len());
    for i in order {
        let (ref fname, fsize, falign, is_float) = fields[i];
        let al = falign.max(1);
        max_align = max_align.max(al);
        offset = (offset + al - 1) & !(al - 1);
        out_fields.push(FieldLayout {
            name: fname.clone(),
            size: fsize,
            align: al,
            offset,
            is_float,
        });
        offset = offset.saturating_add(fsize);
    }
    let total_size = (offset + max_align - 1) & !(max_align - 1);
    LegalizedStruct {
        name: name.into(),
        stable_abi,
        size: total_size,
        align: max_align,
        fields: out_fields,
    }
}

/// Niche optimization kind for `Option[T]` (Spec 04 Section 2.1).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NicheKind {
    /// Separate discriminant tag byte/word required.
    None,
    /// `Option[Handle[T]]` = 8 bytes (invalid handle `0` represents `None`).
    HandleZeroSentinel,
    /// `Option[bool]` = 1 byte (`2` represents `None`; `0` = `Some(false)`, `1` = `Some(true)`).
    BoolTwoSentinel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumVariantLayout {
    pub name: String,
    pub tag: u32,
    pub payload_size: u64,
    pub payload_align: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegalizedEnum {
    pub name: String,
    pub niche: NicheKind,
    pub tag_size: u64,
    pub payload_offset: u64,
    pub payload_size: u64,
    pub size: u64,
    pub align: u64,
    pub variants: Vec<EnumVariantLayout>,
}

/// Compute layout for a tagged `enum` (`{ tag, [payload_size x i8] }`).
pub fn legalize_enum(
    name: impl Into<String>,
    variants: &[(String, u64, u64)], // (variant_name, payload_size, payload_align)
) -> LegalizedEnum {
    let tag_size: u64 = if variants.len() <= 256 { 1 } else { 4 };
    let mut max_psize: u64 = 0;
    let mut max_palign: u64 = 1;
    let mut out_vars = Vec::with_capacity(variants.len());
    for (i, (vname, psz, pal)) in variants.iter().enumerate() {
        let al = (*pal).max(1);
        max_psize = max_psize.max(*psz);
        max_palign = max_palign.max(al);
        out_vars.push(EnumVariantLayout {
            name: vname.clone(),
            tag: i as u32,
            payload_size: *psz,
            payload_align: al,
        });
    }
    let align = max_palign.max(tag_size);
    let payload_offset = if max_psize == 0 {
        0
    } else {
        (tag_size + max_palign - 1) & !(max_palign - 1)
    };
    let raw_size = if max_psize == 0 {
        tag_size
    } else {
        payload_offset + max_psize
    };
    let size = (raw_size + align - 1) & !(align - 1);
    LegalizedEnum {
        name: name.into(),
        niche: NicheKind::None,
        tag_size,
        payload_offset,
        payload_size: max_psize,
        size,
        align,
        variants: out_vars,
    }
}

/// Compute niche-optimized `Option[T]` layout (`Option[Handle[T]]` = 8B, `Option[bool]` = 1B).
pub fn legalize_option_niche(inner_name: &str, inner_size: u64, inner_align: u64) -> LegalizedEnum {
    if inner_name == "Handle" || inner_name.starts_with("Handle[") {
        return LegalizedEnum {
            name: format!("Option_{inner_name}"),
            niche: NicheKind::HandleZeroSentinel,
            tag_size: 0,
            payload_offset: 0,
            payload_size: 8,
            size: 8,
            align: 8,
            variants: vec![
                EnumVariantLayout { name: "None".into(), tag: 0, payload_size: 0, payload_align: 1 },
                EnumVariantLayout { name: "Some".into(), tag: 1, payload_size: 8, payload_align: 8 },
            ],
        };
    }
    if inner_name == "bool" {
        return LegalizedEnum {
            name: "Option_bool".into(),
            niche: NicheKind::BoolTwoSentinel,
            tag_size: 0,
            payload_offset: 0,
            payload_size: 1,
            size: 1,
            align: 1,
            variants: vec![
                EnumVariantLayout { name: "None".into(), tag: 2, payload_size: 0, payload_align: 1 },
                EnumVariantLayout { name: "Some".into(), tag: 1, payload_size: 1, payload_align: 1 },
            ],
        };
    }
    legalize_enum(
        format!("Option_{inner_name}"),
        &[
            ("None".into(), 0, 1),
            ("Some".into(), inner_size, inner_align),
        ],
    )
}

/// Emit canonical LLVM aggregate type definition `%struct.Name = type { ... }`.
pub fn llvm_struct_type_def(st: &LegalizedStruct) -> String {
    let mut parts = Vec::with_capacity(st.fields.len());
    for f in &st.fields {
        let ty = match (f.size, f.is_float) {
            (1, false) => "i8".to_owned(),
            (2, false) => "i16".to_owned(),
            (4, false) => "i32".to_owned(),
            (4, true) => "float".to_owned(),
            (8, false) => "i64".to_owned(),
            (8, true) => "double".to_owned(),
            (n, _) => format!("[{n} x i8]"),
        };
        parts.push(ty);
    }
    format!("%struct.{} = type {{ {} }}", st.name, parts.join(", "))
}

/// Emit canonical LLVM aggregate type definition `%enum.Name = type { ... }`.
pub fn llvm_enum_type_def(en: &LegalizedEnum) -> String {
    match en.niche {
        NicheKind::HandleZeroSentinel => format!("%enum.{} = type {{ i64 }}", en.name),
        NicheKind::BoolTwoSentinel => format!("%enum.{} = type {{ i8 }}", en.name),
        NicheKind::None => {
            let tag_ty = if en.tag_size == 1 { "i8" } else { "i32" };
            if en.payload_size == 0 {
                format!("%enum.{} = type {{ {tag_ty} }}", en.name)
            } else {
                format!("%enum.{} = type {{ {tag_ty}, [{} x i8] }}", en.name, en.payload_size)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgClass {
    /// Zero-sized type (omitted from ABI register list).
    Ignore,
    /// Passed directly in 1 or 2 GPR/XMM/V registers.
    Direct { reg_count: u8, is_hfa: bool },
    /// Passed by pointer (`ptr` to caller stack slot).
    Indirect { size: u64, align: u64 },
    /// Returned via hidden first `sret` pointer parameter.
    Sret { size: u64, align: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegalizedSig {
    pub abi: TargetAbi,
    pub ret: ArgClass,
    pub params: Vec<ArgClass>,
}

fn is_power_of_two_up_to_8(n: u64) -> bool {
    matches!(n, 1 | 2 | 4 | 8)
}

fn is_aapcs64_hfa(st: &LegalizedStruct) -> Option<u8> {
    if st.fields.is_empty() || st.fields.len() > 4 {
        return None;
    }
    let first_sz = st.fields[0].size;
    if !matches!(first_sz, 4 | 8) {
        return None;
    }
    if st
        .fields
        .iter()
        .all(|f| f.is_float && f.size == first_sz)
    {
        Some(st.fields.len() as u8)
    } else {
        None
    }
}

/// Classify a function signature for SysV AMD64, Win64, or AAPCS64 BEFORE LLVM IR emission.
pub fn legalize_fn_sig(
    abi: TargetAbi,
    params: &[LegalizedStruct],
    ret: Option<&LegalizedStruct>,
) -> LegalizedSig {
    let classify_param = |st: &LegalizedStruct| -> ArgClass {
        if st.size == 0 {
            return ArgClass::Ignore;
        }
        match abi {
            TargetAbi::SysVAmd64 => {
                if st.size <= 8 {
                    ArgClass::Direct { reg_count: 1, is_hfa: false }
                } else if st.size <= 16 {
                    ArgClass::Direct { reg_count: 2, is_hfa: false }
                } else {
                    ArgClass::Indirect { size: st.size, align: st.align }
                }
            }
            TargetAbi::Win64 => {
                // Win64 strictly passes aggregates by value in 1 register ONLY if size is 1, 2, 4, or 8 bytes!
                if is_power_of_two_up_to_8(st.size) {
                    ArgClass::Direct { reg_count: 1, is_hfa: false }
                } else {
                    ArgClass::Indirect { size: st.size, align: st.align }
                }
            }
            TargetAbi::Aapcs64 => {
                if let Some(lanes) = is_aapcs64_hfa(st) {
                    ArgClass::Direct { reg_count: lanes, is_hfa: true }
                } else if st.size <= 8 {
                    ArgClass::Direct { reg_count: 1, is_hfa: false }
                } else if st.size <= 16 {
                    ArgClass::Direct { reg_count: 2, is_hfa: false }
                } else {
                    ArgClass::Indirect { size: st.size, align: st.align }
                }
            }
        }
    };

    let ret_class = match ret {
        None => ArgClass::Ignore,
        Some(st) if st.size == 0 => ArgClass::Ignore,
        Some(st) => match classify_param(st) {
            ArgClass::Indirect { size, align } => ArgClass::Sret { size, align },
            other => other,
        },
    };

    LegalizedSig {
        abi,
        ret: ret_class,
        params: params.iter().map(classify_param).collect(),
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SimdElement {
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
}

impl SimdElement {
    pub const fn bits(self) -> u32 {
        match self {
            Self::I8 => 8,
            Self::I16 => 16,
            Self::I32 | Self::F32 => 32,
            Self::I64 | Self::F64 => 64,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TargetSimdCap {
    /// Baseline x86-64 SSE2 / AArch64 NEON (128-bit native vectors; TPDE-safe!).
    Vec128,
    /// x86-64 AVX2 (256-bit native vectors).
    Vec256,
}

impl TargetSimdCap {
    pub const fn max_bits(self) -> u32 {
        match self {
            Self::Vec128 => 128,
            Self::Vec256 => 256,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LegalizedVector {
    /// Already native legal vector (`<lanes x elem>`).
    Native { elem: SimdElement, lanes: u32 },
    /// Split into `chunks` native vectors of width `chunk_lanes`.
    Split { elem: SimdElement, chunk_lanes: u32, chunks: u32 },
    /// Scalarized into `lanes` independent scalar operations (e.g., non-power-of-two `<3 x f32>`).
    Scalarized { elem: SimdElement, lanes: u32 },
}

/// Pre-LLVM SIMD legalization addressing TPDE-LLVM's illegal-vector constraint (Spec 04 Section 2.3).
pub fn legalize_simd_vector(
    elem: SimdElement,
    lanes: u32,
    cap: TargetSimdCap,
) -> LegalizedVector {
    if lanes <= 1 || !lanes.is_power_of_two() {
        return LegalizedVector::Scalarized { elem, lanes };
    }
    let total_bits = elem.bits().saturating_mul(lanes);
    let max_bits = cap.max_bits();
    if total_bits <= max_bits && total_bits >= 64 {
        LegalizedVector::Native { elem, lanes }
    } else if total_bits > max_bits {
        let chunk_lanes = max_bits / elem.bits();
        if chunk_lanes >= 2 && lanes.is_multiple_of(chunk_lanes) {
            LegalizedVector::Split {
                elem,
                chunk_lanes,
                chunks: lanes / chunk_lanes,
            }
        } else {
            LegalizedVector::Scalarized { elem, lanes }
        }
    } else {
        // Sub-64-bit vectors (e.g., <2 x i8>) scalarized for TPDE safety
        LegalizedVector::Scalarized { elem, lanes }
    }
}
