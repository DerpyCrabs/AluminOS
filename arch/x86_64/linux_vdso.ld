PHDRS {
    image PT_LOAD FILEHDR PHDRS FLAGS(5);
    dynamic PT_DYNAMIC FLAGS(4);
}
SECTIONS {
    . = SIZEOF_HEADERS;
    .hash : { *(.hash) } :image
    .dynsym : { *(.dynsym) }
    .dynstr : { *(.dynstr) }
    .gnu.version : { *(.gnu.version) }
    .gnu.version_d : { *(.gnu.version_d) }
    .dynamic : { *(.dynamic) } :image :dynamic
    .text : { *(.text*) } :image
    /DISCARD/ : { *(.comment) *(.note*) }
}
VERSION {
    LINUX_2.6 { global: __vdso_time; local: *; };
}
