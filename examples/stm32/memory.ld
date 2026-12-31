ENTRY(reset)
SECTIONS {
    .vectors 0x08000000 : { KEEP(*(.vectors)) }
    .text : { *(.text .text.*) *(.rodata .rodata.*) }
    ASSERT(. <= 0x08020000, "image exceeds flash")
    /DISCARD/ : { *(.ARM.exidx* .comment .eh_frame*) }
}
