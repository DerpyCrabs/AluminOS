.text
.global aluminos_preemption_probe_arm
.type aluminos_preemption_probe_arm,%function
aluminos_preemption_probe_arm:
    sub sp,sp,#16
    str q8,[sp]
    mov x9,#0x1234
    mov x10,#0x5678
    movi v0.16b,#255
    movi v8.16b,#255
    movi v31.16b,#255
1:  ldar x2,[x0]
    cmp x2,#2
    b.eq 2f
    mrs x2,cntpct_el0
    cmp x2,x1
    b.hs 6f
    yield
    b 1b
2:  mov x2,#0x1234
    cmp x9,x2
    b.ne 7f
    mov x2,#0x5678
    cmp x10,x2
    b.ne 7f
    umov x2,v0.d[0]
    cmn x2,#1
    b.ne 8f
    umov x2,v0.d[1]
    cmn x2,#1
    b.ne 8f
    umov x2,v31.d[0]
    cmn x2,#1
    b.ne 8f
    umov x2,v31.d[1]
    cmn x2,#1
    b.ne 8f
    umov x2,v8.d[1]
    cmn x2,#1
    b.ne 8f
    mov x0,#0
    b 9f
6:  mov x0,#1
    b 9f
7:  mov x0,#2
    b 9f
8:  mov x0,#3
9:  ldr q8,[sp]
    add sp,sp,#16
    ret
.size aluminos_preemption_probe_arm,.-aluminos_preemption_probe_arm

.global aluminos_preemption_clobber_arm
.type aluminos_preemption_clobber_arm,%function
aluminos_preemption_clobber_arm:
    mov x9,xzr
    mov x10,xzr
    movi v0.16b,#0
    movi v31.16b,#0
    // The upper half is caller-saved in base AAPCS64. An IRQ context must
    // preserve it nevertheless, unlike the cooperative context switch.
    ins v8.d[1],xzr
    ret
.size aluminos_preemption_clobber_arm,.-aluminos_preemption_clobber_arm
