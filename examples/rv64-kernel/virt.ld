OUTPUT_ARCH(riscv)
ENTRY(_start)
MEMORY { RAM (rwx) : ORIGIN = 0x80000000, LENGTH = 16M }
SECTIONS {
    .text : { KEEP(*(.text.boot)) *(.text .text.*) } > RAM
    .rodata : { *(.rodata .rodata.* .srodata .srodata.*) } > RAM
    .data : { *(.data .data.* .sdata .sdata.*) } > RAM
    .bss (NOLOAD) : {
        . = ALIGN(8);
        __bss_start = .;
        *(.bss .bss.* .sbss .sbss.* COMMON)
        . = ALIGN(8);
        __bss_end = .;
    } > RAM
    .scratch (NOLOAD) : {
        . = ALIGN(16);
        __heap_start = .;
        . += HEAP_BYTES;
        __heap_end = .;
        . += 16384;
        __stack_top = .;
    } > RAM
    /DISCARD/ : { *(.comment .eh_frame .eh_frame.*) }
}
