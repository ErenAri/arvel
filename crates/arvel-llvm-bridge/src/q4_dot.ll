; GGML Q4_0 x Q8_0, 32 values per block, unaligned little-endian.
; Each lane accumulates groups of four. Preserve the AVX2 reduction tree.
declare <32 x i8> @llvm.x86.avx2.psign.b(<32 x i8>, <32 x i8>)
declare <16 x i16> @llvm.x86.avx2.pmadd.ub.sw(<32 x i8>, <32 x i8>)
declare <8 x i32> @llvm.x86.avx2.pmadd.wd(<16 x i16>, <16 x i16>)

define internal i64 @simd_q4_q8_dot_blocks(i64 %a, i64 %b, i64 %n) alwaysinline {
entry:
  %empty = icmp sle i64 %n, 0
  br i1 %empty, label %zero, label %loop
zero:
  ret i64 0
loop:
  %i = phi i64 [0, %entry], [%next, %loop]
  %acc = phi <8 x float> [zeroinitializer, %entry], [%sum, %loop]
  %ai = mul i64 %i, 18
  %bi = mul i64 %i, 34
  %ax = add i64 %a, %ai
  %by = add i64 %b, %bi
  %x = inttoptr i64 %ax to ptr
  %y = inttoptr i64 %by to ptr
  %hx = load half, ptr %x, align 1
  %hy = load half, ptr %y, align 1
  %dx = fpext half %hx to float
  %dy = fpext half %hy to float
  %d = fmul float %dx, %dy
  %lane = insertelement <8 x float> poison, float %d, i32 0
  %scale = shufflevector <8 x float> %lane, <8 x float> poison, <8 x i32> zeroinitializer
  %xp = getelementptr i8, ptr %x, i64 2
  %yp = getelementptr i8, ptr %y, i64 2
  %lo = load <16 x i8>, ptr %xp, align 1
  %q8 = load <32 x i8>, ptr %yp, align 1
  %hi = lshr <16 x i8> %lo, <i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4>
  %packed = shufflevector <16 x i8> %lo, <16 x i8> %hi, <32 x i32> <i32 0, i32 1, i32 2, i32 3, i32 4, i32 5, i32 6, i32 7, i32 8, i32 9, i32 10, i32 11, i32 12, i32 13, i32 14, i32 15, i32 16, i32 17, i32 18, i32 19, i32 20, i32 21, i32 22, i32 23, i32 24, i32 25, i32 26, i32 27, i32 28, i32 29, i32 30, i32 31>
  %bits = and <32 x i8> %packed, <i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15>
  %q4 = sub <32 x i8> %bits, <i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8>
  %abs = call <32 x i8> @llvm.x86.avx2.psign.b(<32 x i8> %q4, <32 x i8> %q4)
  %signed = call <32 x i8> @llvm.x86.avx2.psign.b(<32 x i8> %q8, <32 x i8> %q4)
  %pairs = call <16 x i16> @llvm.x86.avx2.pmadd.ub.sw(<32 x i8> %abs, <32 x i8> %signed)
  %dots = call <8 x i32> @llvm.x86.avx2.pmadd.wd(<16 x i16> %pairs, <16 x i16> <i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1>)
  %v = sitofp <8 x i32> %dots to <8 x float>
  %sum = call <8 x float> @llvm.fma.v8f32(<8 x float> %scale, <8 x float> %v, <8 x float> %acc)
  %next = add i64 %i, 1
  %more = icmp ult i64 %next, %n
  br i1 %more, label %loop, label %reduce
reduce:
  %low = shufflevector <8 x float> %sum, <8 x float> poison, <4 x i32> <i32 0,i32 1,i32 2,i32 3>
  %high = shufflevector <8 x float> %sum, <8 x float> poison, <4 x i32> <i32 4,i32 5,i32 6,i32 7>
  %four = fadd <4 x float> %high, %low
  %a0 = extractelement <4 x float> %four, i32 0
  %a1 = extractelement <4 x float> %four, i32 1
  %a2 = extractelement <4 x float> %four, i32 2
  %a3 = extractelement <4 x float> %four, i32 3
  %even = fadd float %a0, %a2
  %odd = fadd float %a1, %a3
  %total = fadd float %even, %odd
  %bits32 = bitcast float %total to i32
  %result = zext i32 %bits32 to i64
  ret i64 %result
}
