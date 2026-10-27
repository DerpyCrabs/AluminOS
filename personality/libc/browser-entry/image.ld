/* Diagnostic fused-image layout; parent must merge these lifecycle/TLS rules
 * into its real image script. Not a loader, stack or hardware bootstrap. */
ENTRY(aluminos_browser_entry_v1_start)
SECTIONS {
    . = 0xffffffff80000000;
    .text : { *(.text .text.*) }
    .rodata : { *(.rodata .rodata.*) }
    .eh_frame : { *(.eh_frame) }
    .preinit_array : {
        __preinit_array_start = .; KEEP(*(.preinit_array .preinit_array.*))
        __preinit_array_end = .;
    }
    .init_array : {
        __init_array_start = .; KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*)))
        KEEP(*(.init_array)) __init_array_end = .;
    }
    .fini_array : {
        __fini_array_start = .; KEEP(*(SORT_BY_INIT_PRIORITY(.fini_array.*)))
        KEEP(*(.fini_array)) __fini_array_end = .;
    }
    /* Linker image identity, not a runtime service implementation. */
    .data : { __dso_handle = .; QUAD(__dso_handle); *(.data .data.*) }
    .tdata : { *(.tdata .tdata.*) }
    .tbss : { *(.tbss .tbss.*) }
    .bss : { *(.bss .bss.*) *(COMMON) }
}
