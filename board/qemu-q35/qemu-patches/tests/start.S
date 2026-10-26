.section .multiboot,"a"
.align 4
.long 0x1badb002, 0, -0x1badb002
.section .text
.code32
.global _start, irq_stub, gp_stub, fault_stub
_start:
    cli
    lgdt gdtptr
    ljmp $8, $1f
1:  mov $16, %ax
    mov %ax, %ds
    mov %ax, %es
    mov %ax, %ss
    mov $stack_top, %esp
    call main
2:  hlt
    jmp 2b
irq_stub:
    pushal
    call irq
    popal
    iret
gp_stub:
    pushal
    incl gp_count
    addl $2, 36(%esp)
    popal
    add $4, %esp
    iret
fault_stub:
    mov $0x7f, %eax
    mov $0xf4, %dx
    out %eax, %dx
    cli
3:  hlt
    jmp 3b
.align 8
gdt: .quad 0, 0x00cf9a000000ffff, 0x00cf92000000ffff
gdtptr: .word 23
.long gdt
.section .bss
.align 16
.skip 16384
stack_top:
.section .note.GNU-stack,"",@progbits
.section .text
.code16
.global sipi_start, sipi_end
sipi_start:
    cli
    xor %ax, %ax
    mov %ax, %ds
    .byte 0x67, 0x66, 0x0f, 0x01, 0x15 /* addr32 lgdtl absolute */
    .long gdtptr
    mov %cr0, %eax
    or $1, %eax
    mov %eax, %cr0
    ljmpl $8, $_start
sipi_end:
.code32
