ENTRY(reset)
SECTIONS {
    .vectors 0 : { KEEP(*(.vectors)) }
    .text : { *(.text .text.*) *(.rodata .rodata.*) }
    ASSERT(. <= 0x400000, "image exceeds SSRAM1")
    /DISCARD/ : { *(.ARM.exidx* .comment .eh_frame*) }
}
