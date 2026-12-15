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
