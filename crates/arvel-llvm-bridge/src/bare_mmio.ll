; Single volatile accesses. Device ordering is explicit at the call site.
define internal i64 @rt_mmio_read8(i64 %address) alwaysinline {
  %p = inttoptr i64 %address to ptr
  %v = load volatile i8, ptr %p, align 1
  %r = zext i8 %v to i64
  ret i64 %r
}
define internal i64 @rt_mmio_write8(i64 %address, i64 %value) alwaysinline {
  %p = inttoptr i64 %address to ptr
  %v = trunc i64 %value to i8
  store volatile i8 %v, ptr %p, align 1
  ret i64 0
}
define internal i64 @rt_mmio_write32(i64 %address, i64 %value) alwaysinline {
  %p = inttoptr i64 %address to ptr
  %v = trunc i64 %value to i32
  store volatile i32 %v, ptr %p, align 4
  ret i64 0
}
define internal i64 @rt_io_fence() alwaysinline {
  call void asm sideeffect "IO_BARRIER", "~{memory}"()
  ret i64 0
}
; Native-width volatile RAM access. Caller supplies an 8-byte-aligned address.
define internal i64 @rt_volatile_read64(i64 %address) alwaysinline {
  %p = inttoptr i64 %address to ptr
  %value = load volatile i64, ptr %p, align 8
  ret i64 %value
}
define internal i64 @rt_volatile_write64(i64 %address, i64 %value) alwaysinline {
  %p = inttoptr i64 %address to ptr
  store volatile i64 %value, ptr %p, align 8
  ret i64 0
}

define internal i64 @rt_mmio_read32(i64 %address) alwaysinline {
  %p = inttoptr i64 %address to ptr
  %v = load volatile i32, ptr %p, align 4
  %r = zext i32 %v to i64
  ret i64 %r
}
; Naturally aligned, coherent RAM only. These operations are not MMIO.
define internal i64 @rt_shared_add64(i64 %address, i64 %delta) alwaysinline {
  %p = inttoptr i64 %address to ptr
  %old = atomicrmw add ptr %p, i64 %delta acq_rel, align 8
  ret i64 %old
}
define internal i64 @rt_shared_read64(i64 %address) alwaysinline {
  %p = inttoptr i64 %address to ptr
  %v = load atomic i64, ptr %p acquire, align 8
  ret i64 %v
}

; No operands, no clobbers, no memory ordering. A scheduling hint only.
define internal i64 @rt_cpu_relax() alwaysinline {
  call void asm sideeffect "CPU_RELAX", ""()
  ret i64 0
}
