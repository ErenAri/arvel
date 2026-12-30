ENTRY(_start)
SECTIONS {
    . = RAM_BASE;
    .text : { KEEP(*(.text.boot)) *(.text .text.*) }
    .rodata : { *(.rodata .rodata.* .srodata .srodata.*) }
    ASSERT(. <= RAM_BASE + 0x200000, "code exceeds RX mapping")
    . = RAM_BASE + 0x200000;
    .data : { *(.data .data.* .sdata .sdata.*) }
    .bss (NOLOAD) : {
        . = ALIGN(16);
        __zero = .;
        *(.bss .bss.* .sbss .sbss.* COMMON)
        . = ALIGN(16);
        __shared = .;
        . += 64;
        __sched = .;
        . += 64;
        __timer = .;
        . += 16;
        __zero_end = .;
    }
    .pool (NOLOAD) : {
        . = ALIGN(4096);
        __pool = .;
        . += POOL_BYTES;
        __pool_end = .;
        . = ALIGN(16);
        __stacks = .;
        . += 4 * 16384;
        __tasks = .;
        . += 2 * 16384;
    }
    ASSERT(. <= RAM_BASE + 0x400000, "data exceeds RW mapping")
    ASSERT((__tasks % 16) == 0, "task stack alignment")
    ASSERT((__sched % 8) == 0, "scheduler word alignment")
    ASSERT(CPUS >= 1 && CPUS <= 4, "supported CPU count is 1 to 4")
    /DISCARD/ : { *(.comment .eh_frame .eh_frame.*) }
}
