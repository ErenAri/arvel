ENTRY(_start)
SECTIONS {
    . = 0x80000000;
    .reset : { KEEP(*(.reset)) }
    . = ALIGN(4096);
    .user : {
        __user = .;
        KEEP(*(.user.entry))
        KEEP(*(.text.spin_task))
    }
    ASSERT(user == __user && probe == user + 4 && resume == user + 12, "probe offsets changed")
    ASSERT(SIZEOF(.user) <= 4096, "user code must fit one isolated page")
    . = ALIGN(4096);
    .text : { KEEP(*(.text.boot)) *(.text .text.*) }
    .rodata : { *(.rodata .rodata.* .srodata .srodata.*) }
    .data : { *(.data .data.* .sdata .sdata.*) }
    .bss (NOLOAD) : {
        *(.bss .bss.* .sbss .sbss.* COMMON)
        . = ALIGN(65536);
        __arenas = .;
        . += 4 * 65536;
        __shared = .;
        . += 128;
    }
    /DISCARD/ : { *(.comment .eh_frame .eh_frame.*) }
}
