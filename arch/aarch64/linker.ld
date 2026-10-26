ENTRY(_start)
PHDRS { requests PT_LOAD FLAGS(6); text PT_LOAD FLAGS(5); rodata PT_LOAD FLAGS(4); data PT_LOAD FLAGS(6); }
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
        . = ALIGN(4096);
        __rodata_end = .;
    } :rodata
    .data : {
        __data_start = .;
        *(.data .data.*)
        *(.got .got.*)
    } :data
    .bss : {
        *(.bss .bss.*) *(COMMON)
        . = ALIGN(4096);
        __data_end = .;
    } :data
    __image_end = .;
    __executable_start = __text_start;
    __etext = __text_end;
    /DISCARD/ : { *(.eh_frame_hdr) *(.note*) }
}
