; Popcount is additive over disjoint words in either byte order. Consume
; complete words after the carry-save blocks, leaving at most seven bytes.
define internal i64 @arvel.popcount.words(i64 %src, i64 %begin, i64 %end, i64 %init) alwaysinline {
entry:
  %base = inttoptr i64 %src to ptr
  br label %loop
loop:
  %i = phi i64 [%begin, %entry], [%next, %body]
  %sum = phi i64 [%init, %entry], [%updated, %body]
  %done = icmp eq i64 %i, %end
  br i1 %done, label %exit, label %body
body:
  %p = getelementptr i8, ptr %base, i64 %i
  %word = load i64, ptr %p, align 1
  %count = call i64 @llvm.ctpop.i64(i64 %word)
  %updated = add i64 %sum, %count
  %next = add i64 %i, 8
  br label %loop
exit:
  ret i64 %sum
}
