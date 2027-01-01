; Two byte predicates share one unaligned load. Out-of-domain keys must
; never match, even if their low byte matches. The tail is always bounded.
define internal {i64, i64} @arvel.slice.count32(i64 %addr, i64 %n, i64 %a, i64 %b) alwaysinline {
entry:
  %validA = icmp ult i64 %a, 256
  %validB = icmp ult i64 %b, 256
  %end = and i64 %n, -32
  %short = icmp eq i64 %end, 0
  br i1 %short, label %tail, label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %loop]
  %s = phi i64 [0, %entry], [%sa, %loop]
  %t = phi i64 [0, %entry], [%tb, %loop]
  %at = add i64 %addr, %i
  %ma = call i64 @simd_u8x32_eq_mask(i64 %at, i64 %a)
  %mb = call i64 @simd_u8x32_eq_mask(i64 %at, i64 %b)
  %da = call i64 @llvm.ctpop.i64(i64 %ma)
  %db = call i64 @llvm.ctpop.i64(i64 %mb)
  %sa = add i64 %s, %da
  %tb = add i64 %t, %db
  %next = add i64 %i, 32
  %done = icmp eq i64 %next, %end
  br i1 %done, label %tail, label %loop
tail:
  %lhs = phi i64 [0, %entry], [%sa, %loop]
  %rhs = phi i64 [0, %entry], [%tb, %loop]
  %p = add i64 %addr, %end
  %rem = sub i64 %n, %end
  %rest = call {i64, i64} @arvel.slice.count2(i64 %p, i64 %rem, i64 %a, i64 %b)
  %x = extractvalue {i64, i64} %rest, 0
  %y = extractvalue {i64, i64} %rest, 1
  %u = add i64 %lhs, %x
  %v = add i64 %rhs, %y
  %r = select i1 %validA, i64 %u, i64 0
  %q = select i1 %validB, i64 %v, i64 0
  %first = insertvalue {i64, i64} zeroinitializer, i64 %r, 0
  %both = insertvalue {i64, i64} %first, i64 %q, 1
  ret {i64, i64} %both
}
