; Both spans have been validated for n bytes. For a partial final vector,
; overlap the previous equal bytes instead of reading past either end.
define internal i64 @arvel.prefix(i64 %x, i64 %y, i64 %n) alwaysinline {
entry:
  %short = icmp ult i64 %n, 32
  %last = sub i64 %n, 32
  br i1 %short, label %tail, label %first, !prof !5
first:
  %mask = call i64 @simd_u8x32_match(i64 %x, i64 %y)
  %different_bits = xor i64 %mask, 4294967295
  %same_first = icmp eq i64 %different_bits, 0
  br i1 %same_first, label %advance, label %early, !prof !5
early:
  %index = call i64 @llvm.cttz.i64(i64 %different_bits, i1 false)
  ret i64 %index
loop:
  %i = select i1 %partial, i64 %last, i64 %step
  %a = add i64 %x, %i
  %b = add i64 %y, %i
  %same = call i64 @simd_u8x32_match(i64 %a, i64 %b)
  %diff = xor i64 %same, 4294967295
  %equal = icmp eq i64 %diff, 0
  br i1 %equal, label %advance, label %found
found:
  %lane = call i64 @llvm.cttz.i64(i64 %diff, i1 false)
  %pos = add i64 %i, %lane
  ret i64 %pos
advance:
  %previous = phi i64 [ 0, %first ], [ %i, %loop ]
  %done = icmp eq i64 %previous, %last
  %step = add i64 %previous, 32
  %partial = icmp ugt i64 %step, %last
  br i1 %done, label %end, label %loop
tail:
  %j = phi i64 [ 0, %entry ], [ %inc, %byte ]
  %stop = icmp eq i64 %j, %n
  br i1 %stop, label %end, label %byte
byte:
  %left = add i64 %x, %j
  %right = add i64 %y, %j
  %l = call i64 @pal_load_u8(i64 %left)
  %r = call i64 @pal_load_u8(i64 %right)
  %match = icmp eq i64 %l, %r
  %inc = add i64 %j, 1
  br i1 %match, label %tail, label %different
different:
  ret i64 %j
end:
  ret i64 %n
}
!5 = !{!"branch_weights", i32 1, i32 8}
