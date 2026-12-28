; Borrowed foreign storage. Lengths in the public API are element counts.
; Adjacent, equal-length borrows can share one overflow and range check.
; For a nonempty range, bytes < (0 - addr) rejects both null and wrap.
declare i64 @llvm.umin.i64(i64, i64)
define internal i64 @arvel.slice.pair(i64 %x, i64 %y, i64 %n, i64 %width) alwaysinline {
entry:
  %size = call {i64, i1} @llvm.smul.with.overflow.i64(i64 %n, i64 %width)
  %overflow = extractvalue {i64, i1} %size, 1
  %bytes = extractvalue {i64, i1} %size, 0
  %left = sub i64 0, %x
  %right = sub i64 0, %y
  %limit = call i64 @llvm.umin.i64(i64 %left, i64 %right)
  %outside = icmp uge i64 %bytes, %limit
  %nonempty = icmp ne i64 %n, 0
  %bad = and i1 %outside, %nonempty
  %negative = icmp slt i64 %n, 0
  %invalid = or i1 %negative, %overflow
  %trap_needed = or i1 %invalid, %bad
  br i1 %trap_needed, label %trap, label %ok, !prof !8
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  ret i64 %y
}

define internal i64 @arvel.slice.borrow(i64 %addr, i64 %n, i64 %width) alwaysinline {
entry:
  %size = call {i64, i1} @llvm.smul.with.overflow.i64(i64 %n, i64 %width)
  %overflow = extractvalue {i64, i1} %size, 1
  br i1 %overflow, label %trap, label %ok
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %bytes = extractvalue {i64, i1} %size, 0
  %base = call i64 @rt_borrow_bytes(i64 %addr, i64 %bytes)
  ret i64 %base
}

define internal ptr @arvel.slice.at(i64 %addr, i64 %n, i64 %idx, i64 %width) alwaysinline {
entry:
  %bad = icmp uge i64 %idx, %n
  br i1 %bad, label %trap, label %ok
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %p = inttoptr i64 %addr to ptr
  %offset = mul i64 %idx, %width
  %at = getelementptr i8, ptr %p, i64 %offset
  ret ptr %at
}

define internal i64 @rt_borrow_bytes(i64 %addr, i64 %n) alwaysinline {
entry:
  %neg = icmp slt i64 %n, 0
  ; Non-empty borrows require 1 <= addr <= UINT64_MAX - n.
  ; Subtract one so null wraps to UINT64_MAX and fails the same test.
  %offset = sub i64 %addr, 1
  %limit = xor i64 %n, -1
  %outside = icmp uge i64 %offset, %limit
  %nonempty = icmp ne i64 %n, 0
  %bad = and i1 %outside, %nonempty
  %invalid = or i1 %neg, %bad
  br i1 %invalid, label %trap, label %ok
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  ret i64 %addr
}

define internal i64 @arvel.slice.read(i64 %addr, i64 %n, i64 %idx, i1 %wide) alwaysinline {
entry:
  %width = select i1 %wide, i64 8, i64 1
  %short = icmp ult i64 %n, %width
  %last = sub i64 %n, %width
  %past = icmp ugt i64 %idx, %last
  %bad = or i1 %short, %past
  br i1 %bad, label %trap, label %ok
trap:
  call void @arvel_trap_unreachable()
  unreachable
ok:
  %at = add i64 %addr, %idx
  br i1 %wide, label %word, label %byte
word:
  %w = call i64 @rt_load_u64_le(i64 %at)
  ret i64 %w
byte:
  %b = call i64 @pal_load_u8(i64 %at)
  ret i64 %b
}

; The second result is dead for isolated scans and eliminated by LLVM.
define internal {i64, i64} @arvel.slice.count2(i64 %addr, i64 %n, i64 %a, i64 %b) alwaysinline {
entry:
  %p = inttoptr i64 %addr to ptr
  %empty = icmp eq i64 %n, 0
  br i1 %empty, label %done, label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %loop]
  %s = phi i64 [0, %entry], [%sa, %loop]
  %t = phi i64 [0, %entry], [%tb, %loop]
  %at = getelementptr i8, ptr %p, i64 %i
  %byte = load i8, ptr %at, align 1
  %x = zext i8 %byte to i64
  %ma = icmp eq i64 %x, %a
  %mb = icmp eq i64 %x, %b
  %da = zext i1 %ma to i64
  %db = zext i1 %mb to i64
  %sa = add i64 %s, %da
  %tb = add i64 %t, %db
  %next = add i64 %i, 1
  %end = icmp eq i64 %next, %n
  br i1 %end, label %done, label %loop
done:
  %lhs = phi i64 [0, %entry], [%sa, %loop]
  %rhs = phi i64 [0, %entry], [%tb, %loop]
  %first = insertvalue {i64, i64} zeroinitializer, i64 %lhs, 0
  %both = insertvalue {i64, i64} %first, i64 %rhs, 1
  ret {i64, i64} %both
}
