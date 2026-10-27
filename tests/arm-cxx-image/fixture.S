.section .requests,"aw"
.quad 0
.section .text,"ax"
.global _start
_start:
    ret
.section .rodata,"a"
.quad 0
.section .data,"aw"
.quad 0
.section .preinit_array,"aw",%preinit_array
.quad _start
.section .init_array,"aw",%init_array
.quad _start
.section .fini_array,"aw",%fini_array
.quad _start
.section .tdata,"awT",%progbits
.balign 64
.byte 1,2,3
.section .tbss,"awT",%nobits
.space 5
