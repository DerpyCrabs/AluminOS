ENTRY(_start)
PHDRS { requests PT_LOAD FLAGS(6); text PT_LOAD FLAGS(5); rodata PT_LOAD FLAGS(4); data PT_LOAD FLAGS(6); tls PT_TLS FLAGS(4); }
SECTIONS {
    . = 0xffffffff80000000;
    __image_start = .;
    .requests : {
        __requests_start = .;
        KEEP(*(.requests_start)) KEEP(*(.requests)) KEEP(*(.requests_end))
        . = ALIGN(4096);
        __requests_end = .;
    } :requests
    .text : {
        __text_start = .;
        *(.text .text.*)
        /* libc++ detects replaced allocation functions using this code range.
           Merging the input section into .text needs explicit ELF bounds. */
        __start___lcxx_override = .;
        KEEP(*(__lcxx_override))
        __stop___lcxx_override = .;
        *(.iplt .plt .plt.*)
        . = ALIGN(4096);
        __text_end = .;
    } :text
    .rodata : {
        __rodata_start = .;
        *(.rodata .rodata.*)
        . = ALIGN(8);
        __eh_frame = .;
        KEEP(*(.eh_frame)) KEEP(*(.eh_frame.*))
        LONG(0);
        KEEP(*(.gcc_except_table .gcc_except_table.*))
        . = ALIGN(8);
    } :rodata
    /* Input arrays carry SHF_WRITE, but callbacks are immutable in the RO LOAD.
       Keep their flags separate from ordinary read-only data. */
    .preinit_array : ALIGN(8) {
        __preinit_array_start = .;
        KEEP(*(.preinit_array .preinit_array.*))
        __preinit_array_end = .;
    } :rodata
    .init_array : ALIGN(8) {
        __init_array_start = .;
        KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*)))
        KEEP(*(.init_array))
        __init_array_end = .;
    } :rodata
    .fini_array : ALIGN(8) {
        __fini_array_start = .;
        KEEP(*(SORT_BY_INIT_PRIORITY(.fini_array.*)))
        KEEP(*(.fini_array))
        __fini_array_end = .;
    } :rodata
    .rela.dyn : {
        __rela_start = .;
        *(.rela.dyn .rela.iplt)
        __rela_end = .;
    } :rodata
    .rodata_padding : {
        . = ALIGN(4096);
        __rodata_end = .;
    } :rodata
    .data : {
        __data_start = .;
        __dso_handle = .;
        QUAD(__dso_handle);
        /* Private mutable image of the embedded game. The launcher, SDL,
           libc and the graphics driver retain their own lifetimes. */
        . = ALIGN(64);
        __vkquake_data_start = .;
        *libAluminOSVkQuake.a:*Quake_*.c.o(.data .data.*)
        __vkquake_data_end = .;
        *(.data .data.*)
        *(.got .got.*)
    } :data
    /* The template remains in owned image RAM. Each thread gets its own copy;
       no thread uses this image backing as mutable thread-local storage. */
    .tdata ALIGN(4096) : {
        __tls_start = .;
        *(.tdata .tdata.*)
        __tls_file_end = .;
    } :data :tls
    .tbss : {
        *(.tbss .tbss.*)
        __tls_end = .;
    } :data :tls
    __tls_alignment = MAX(ALIGNOF(.tdata), ALIGNOF(.tbss));
    ASSERT(__tls_alignment <= 4096, "TLS alignment exceeds owned image page")
    /* TLS NOBITS must not alias ordinary BSS in the retained image mapping. */
    . = __tls_end;
    .bss : {
        /* Private mutable image of the embedded game. The launcher, SDL,
           libc and the graphics driver retain their own lifetimes. */
        . = ALIGN(64);
        __vkquake_bss_start = .;
        *libAluminOSVkQuake.a:*Quake_*.c.o(.bss .bss.* COMMON)
        __vkquake_bss_end = .;
        *(.bss .bss.*) *(COMMON)
        . = ALIGN(4096);
        __data_end = .;
    } :data
    __image_end = .;
    __executable_start = __text_start;
    __etext = __text_end;
    /DISCARD/ : { *(.eh_frame_hdr) *(.note*) }
}
