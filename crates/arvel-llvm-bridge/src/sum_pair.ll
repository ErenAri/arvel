; Caller rounds the limit down to four and retains the scalar tail.
define internal i64 @arvel.mixed.sum(i64 %x, i64 %y, i64 %end) alwaysinline {
entry:
  %a = inttoptr i64 %x to ptr
  %b = inttoptr i64 %y to ptr
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %sum = phi <4 x i64> [zeroinitializer, %entry], [%updated, %body]
  %done = icmp eq i64 %i, %end
  br i1 %done, label %exit, label %body
body:
  %p = getelementptr i32, ptr %a, i64 %i
  %q = getelementptr i64, ptr %b, i64 %i
  %l = load <4 x i32>, ptr %p, align 1
  %r = load <4 x i64>, ptr %q, align 1
  %wide = sext <4 x i32> %l to <4 x i64>
  %pair = add <4 x i64> %wide, %r
  %updated = add <4 x i64> %sum, %pair
  %next = add i64 %i, 4
  br label %loop
exit:
  %lo = shufflevector <4 x i64> %sum, <4 x i64> zeroinitializer, <2 x i32> <i32 0, i32 1>
  %hi = shufflevector <4 x i64> %sum, <4 x i64> zeroinitializer, <2 x i32> <i32 2, i32 3>
  %both = add <2 x i64> %lo, %hi
  %u = extractelement <2 x i64> %both, i32 0
  %v = extractelement <2 x i64> %both, i32 1
  %result = add i64 %u, %v
  ret i64 %result
}

; Vectorize memory traffic only. Every addition stays in original order.
define internal float @arvel.ordered.sum(i64 %x, i64 %end, float %initial) alwaysinline {
entry:
  %a = inttoptr i64 %x to ptr
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %sum = phi float [%initial, %entry], [%updated, %body]
  %done = icmp eq i64 %i, %end
  br i1 %done, label %exit, label %body
body:
  %p = getelementptr float, ptr %a, i64 %i
  %values = load <4 x float>, ptr %p, align 1
  %v0 = extractelement <4 x float> %values, i32 0
  %v1 = extractelement <4 x float> %values, i32 1
  %v2 = extractelement <4 x float> %values, i32 2
  %v3 = extractelement <4 x float> %values, i32 3
  %s0 = fadd float %sum, %v0
  %s1 = fadd float %s0, %v1
  %s2 = fadd float %s1, %v2
  %updated = fadd float %s2, %v3
  %next = add i64 %i, 4
  br label %loop
exit:
  ret float %sum
}
