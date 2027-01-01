; Four unaligned SSE2 loads. Flipping bit 31 converts signed x to
; unsigned x + 2^31. Accumulate modulo 2^64 and remove the bias once.
define internal i64 @arvel.sum.i32(ptr %base, i64 %n) alwaysinline {
entry:
  %limit = and i64 %n, -16
  %small = icmp eq i64 %limit, 0
  br i1 %small, label %tail, label %vector
vector:
  %i = phi i64 [0, %entry], [%next, %vector]
  %a = phi <2 x i64> [zeroinitializer, %entry], [%a4, %vector]
  %b = phi <2 x i64> [zeroinitializer, %entry], [%b4, %vector]
  %i1 = add i64 %i, 0
  %p1 = getelementptr i32, ptr %base, i64 %i1
  %x1 = load <4 x i32>, ptr %p1, align 1
  %y1 = xor <4 x i32> %x1, <i32 -2147483648, i32 -2147483648, i32 -2147483648, i32 -2147483648>
  %apart1 = shufflevector <4 x i32> %y1, <4 x i32> zeroinitializer, <2 x i32> <i32 0, i32 1>
  %awide1 = zext <2 x i32> %apart1 to <2 x i64>
  %a1 = add <2 x i64> %a, %awide1
  %bpart1 = shufflevector <4 x i32> %y1, <4 x i32> zeroinitializer, <2 x i32> <i32 2, i32 3>
  %bwide1 = zext <2 x i32> %bpart1 to <2 x i64>
  %b1 = add <2 x i64> %b, %bwide1
  %i2 = add i64 %i, 4
  %p2 = getelementptr i32, ptr %base, i64 %i2
  %x2 = load <4 x i32>, ptr %p2, align 1
  %y2 = xor <4 x i32> %x2, <i32 -2147483648, i32 -2147483648, i32 -2147483648, i32 -2147483648>
  %apart2 = shufflevector <4 x i32> %y2, <4 x i32> zeroinitializer, <2 x i32> <i32 0, i32 1>
  %awide2 = zext <2 x i32> %apart2 to <2 x i64>
  %a2 = add <2 x i64> %a1, %awide2
  %bpart2 = shufflevector <4 x i32> %y2, <4 x i32> zeroinitializer, <2 x i32> <i32 2, i32 3>
  %bwide2 = zext <2 x i32> %bpart2 to <2 x i64>
  %b2 = add <2 x i64> %b1, %bwide2
  %i3 = add i64 %i, 8
  %p3 = getelementptr i32, ptr %base, i64 %i3
  %x3 = load <4 x i32>, ptr %p3, align 1
  %y3 = xor <4 x i32> %x3, <i32 -2147483648, i32 -2147483648, i32 -2147483648, i32 -2147483648>
  %apart3 = shufflevector <4 x i32> %y3, <4 x i32> zeroinitializer, <2 x i32> <i32 0, i32 1>
  %awide3 = zext <2 x i32> %apart3 to <2 x i64>
  %a3 = add <2 x i64> %a2, %awide3
  %bpart3 = shufflevector <4 x i32> %y3, <4 x i32> zeroinitializer, <2 x i32> <i32 2, i32 3>
  %bwide3 = zext <2 x i32> %bpart3 to <2 x i64>
  %b3 = add <2 x i64> %b2, %bwide3
  %i4 = add i64 %i, 12
  %p4 = getelementptr i32, ptr %base, i64 %i4
  %x4 = load <4 x i32>, ptr %p4, align 1
  %y4 = xor <4 x i32> %x4, <i32 -2147483648, i32 -2147483648, i32 -2147483648, i32 -2147483648>
  %apart4 = shufflevector <4 x i32> %y4, <4 x i32> zeroinitializer, <2 x i32> <i32 0, i32 1>
  %awide4 = zext <2 x i32> %apart4 to <2 x i64>
  %a4 = add <2 x i64> %a3, %awide4
  %bpart4 = shufflevector <4 x i32> %y4, <4 x i32> zeroinitializer, <2 x i32> <i32 2, i32 3>
  %bwide4 = zext <2 x i32> %bpart4 to <2 x i64>
  %b4 = add <2 x i64> %b3, %bwide4
  %next = add i64 %i, 16
  %done = icmp eq i64 %next, %limit
  br i1 %done, label %fold, label %vector
fold:
  %both = add <2 x i64> %a4, %b4
  %lo = extractelement <2 x i64> %both, i32 0
  %hi = extractelement <2 x i64> %both, i32 1
  %total = add i64 %lo, %hi
  %bias = shl i64 %limit, 31
  %sum = sub i64 %total, %bias
  br label %tail
tail:
  %j = phi i64 [0, %entry], [%limit, %fold], [%advance, %scalar]
  %s = phi i64 [0, %entry], [%sum, %fold], [%updated, %scalar]
  %finished = icmp eq i64 %j, %n
  br i1 %finished, label %exit, label %scalar
scalar:
  %addr = getelementptr i32, ptr %base, i64 %j
  %last = load i32, ptr %addr, align 1
  %signed = sext i32 %last to i64
  %updated = add i64 %s, %signed
  %advance = add i64 %j, 1
  br label %tail
exit:
  ret i64 %s
}
