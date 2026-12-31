declare i16 @llvm.vector.reduce.add.v16i16(<16 x i16>)
; Eight GGML Q4_0 rows per panel. Each 144-byte block starts with eight
; binary16 scales and two stripes of eight 8-byte chunks. Repacking XORs
; both sign bits. Restore unsigned nibbles and subtract 8*sum(y) once.
; Four byte products fit a signed halfword even at the extreme values.
define internal <16 x i16> @q4_stripe(ptr %p, <32 x i8> %a, <32 x i8> %b) alwaysinline {
  %packed = load <32 x i8>, ptr %p, align 1
  %u = xor <32 x i8> %packed, <i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120, i8 -120>
  %lo = and <32 x i8> %u, <i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15, i8 15>
  %hi = lshr <32 x i8> %u, <i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4, i8 4>
  %l = call <16 x i16> @llvm.x86.avx2.pmadd.ub.sw(<32 x i8> %lo, <32 x i8> %a)
  %h = call <16 x i16> @llvm.x86.avx2.pmadd.ub.sw(<32 x i8> %hi, <32 x i8> %b)
  %pairs = add <16 x i16> %l, %h
  ret <16 x i16> %pairs
}

define internal i64 @simd_q4_panel8(i64 %xa, i64 %ya, i64 %count, i64 %dest) alwaysinline {
entry:
  %empty = icmp sle i64 %count, 0
  br i1 %empty, label %exit, label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %loop]
  %acc = phi <8 x float> [zeroinitializer, %entry], [%sum, %loop]
  %ix = mul i64 %i, 144
  %iy = mul i64 %i, 34
  %xb = add i64 %xa, %ix
  %yb = add i64 %ya, %iy
  %x = inttoptr i64 %xb to ptr
  %y = inttoptr i64 %yb to ptr
  %hx = load <8 x half>, ptr %x, align 1
  %hy = load half, ptr %y, align 1
  %dx = fpext <8 x half> %hx to <8 x float>
  %dy = fpext half %hy to float
  %lane = insertelement <8 x float> poison, float %dy, i32 0
  %scale = shufflevector <8 x float> %lane, <8 x float> poison, <8 x i32> zeroinitializer
  %d = fmul <8 x float> %dx, %scale
  %yp = getelementptr i8, ptr %y, i64 2
  %qy = load <4 x i64>, ptr %yp, align 1
  %y0 = shufflevector <4 x i64> %qy, <4 x i64> poison, <4 x i32> <i32 0, i32 0, i32 0, i32 0>
  %b0 = bitcast <4 x i64> %y0 to <32 x i8>
  %p0 = getelementptr i8, ptr %x, i64 16
  %y1 = shufflevector <4 x i64> %qy, <4 x i64> poison, <4 x i32> <i32 1, i32 1, i32 1, i32 1>
  %b1 = bitcast <4 x i64> %y1 to <32 x i8>
  %p1 = getelementptr i8, ptr %x, i64 48
  %y2 = shufflevector <4 x i64> %qy, <4 x i64> poison, <4 x i32> <i32 2, i32 2, i32 2, i32 2>
  %b2 = bitcast <4 x i64> %y2 to <32 x i8>
  %p2 = getelementptr i8, ptr %x, i64 80
  %y3 = shufflevector <4 x i64> %qy, <4 x i64> poison, <4 x i32> <i32 3, i32 3, i32 3, i32 3>
  %b3 = bitcast <4 x i64> %y3 to <32 x i8>
  %p3 = getelementptr i8, ptr %x, i64 112
  %a0 = call <16 x i16> @q4_stripe(ptr %p0, <32 x i8> %b0, <32 x i8> %b2)
  %a1 = call <16 x i16> @q4_stripe(ptr %p1, <32 x i8> %b0, <32 x i8> %b2)
  %a2 = call <16 x i16> @q4_stripe(ptr %p2, <32 x i8> %b1, <32 x i8> %b3)
  %a3 = call <16 x i16> @q4_stripe(ptr %p3, <32 x i8> %b1, <32 x i8> %b3)
  %s0 = add <16 x i16> %a0, %a2
  %m0 = call <8 x i32> @llvm.x86.avx2.pmadd.wd(<16 x i16> %s0, <16 x i16> <i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1>)
  %s1 = add <16 x i16> %a1, %a3
  %m1 = call <8 x i32> @llvm.x86.avx2.pmadd.wd(<16 x i16> %s1, <16 x i16> <i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1, i16 1>)
  %ev = shufflevector <8 x i32> %m0, <8 x i32> %m1, <8 x i32> <i32 0, i32 2, i32 4, i32 6, i32 8, i32 10, i32 12, i32 14>
  %od = shufflevector <8 x i32> %m0, <8 x i32> %m1, <8 x i32> <i32 1, i32 3, i32 5, i32 7, i32 9, i32 11, i32 13, i32 15>
  %raw = add <8 x i32> %ev, %od
  %ys = bitcast <4 x i64> %qy to <32 x i8>
  %bias = call <16 x i16> @llvm.x86.avx2.pmadd.ub.sw(<32 x i8> <i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8, i8 8>, <32 x i8> %ys)
  %corr = call i16 @llvm.vector.reduce.add.v16i16(<16 x i16> %bias)
  %wide = sext i16 %corr to i32
  %one = insertelement <8 x i32> poison, i32 %wide, i32 0
  %offset = shufflevector <8 x i32> %one, <8 x i32> poison, <8 x i32> zeroinitializer
  %dots = sub <8 x i32> %raw, %offset
  %vf = sitofp <8 x i32> %dots to <8 x float>
  %sum = call <8 x float> @llvm.fma.v8f32(<8 x float> %vf, <8 x float> %d, <8 x float> %acc)
  %next = add i64 %i, 1
  %more = icmp ult i64 %next, %count
  br i1 %more, label %loop, label %store
store:
  %out = inttoptr i64 %dest to ptr
  store <8 x float> %sum, ptr %out, align 1
  br label %exit
exit:
  ret i64 0
}
