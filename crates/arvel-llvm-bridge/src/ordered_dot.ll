; Only independent products can run in parallel under strict FP semantics.
; The original loop handles the last zero to three elements.
define internal float @arvel.ordered.dot(i64 %x, i64 %y, i64 %end, float %init) alwaysinline {
entry:
  %a = inttoptr i64 %x to ptr
  %b = inttoptr i64 %y to ptr
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %sum = phi float [%init, %entry], [%s3, %body]
  %done = icmp eq i64 %i, %end
  br i1 %done, label %exit, label %body
body:
  %p = getelementptr float, ptr %a, i64 %i
  %q = getelementptr float, ptr %b, i64 %i
  %u = load <4 x float>, ptr %p, align 1
  %v = load <4 x float>, ptr %q, align 1
  %products = fmul <4 x float> %u, %v
  %m0 = extractelement <4 x float> %products, i32 0
  %m1 = extractelement <4 x float> %products, i32 1
  %m2 = extractelement <4 x float> %products, i32 2
  %m3 = extractelement <4 x float> %products, i32 3
  %s0 = fadd float %sum, %m0
  %s1 = fadd float %s0, %m1
  %s2 = fadd float %s1, %m2
  %s3 = fadd float %s2, %m3
  %next = add i64 %i, 4
  ; The ordered add chain gains no parallelism from LLVM's fourfold
  ; unroll, which also introduces another remainder loop on short spans.
  br label %loop, !llvm.loop !6
exit:
  ret float %sum
}
!6 = distinct !{!6, !7}
!7 = !{!"llvm.loop.unroll.disable"}
