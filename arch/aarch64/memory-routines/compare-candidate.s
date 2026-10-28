.align 6 ; .global aluminos_arm_compare_candidate; .type aluminos_arm_compare_candidate,%function; aluminos_arm_compare_candidate: ; .cfi_startproc ; hint 34
 cmp x2, 16
 b.lo .Lmemcmp_less16
 ldp x3, x5, [x0]
 ldp x4, x6, [x1]
 ccmp x3, x4, 0, ne
 ccmp x5, x6, 0, eq
 b.ne .Lmemcmp_return2
 add x7, x0, x2
 add x8, x1, x2
 cmp x2, 32
 b.ls .Lmemcmp_last_bytes
 cmp x2, 160
 b.hs .Lmemcmp_loop_align
 sub x2, x2, 32
 .p2align 4
.Lmemcmp_loop32:
 ldp x3, x5, [x0, 16]
 ldp x4, x6, [x1, 16]
 cmp x3, x4
 ccmp x5, x6, 0, eq
 b.ne .Lmemcmp_return2
 cmp x2, 16
 b.ls .Lmemcmp_last_bytes
 ldp x3, x5, [x0, 32]
 ldp x4, x6, [x1, 32]
 cmp x3, x4
 ccmp x5, x6, 0, eq
 b.ne .Lmemcmp_return2
 add x0, x0, 32
 add x1, x1, 32
.Lmemcmp_last64:
 subs x2, x2, 32
 b.hi .Lmemcmp_loop32
.Lmemcmp_last_bytes:
 ldp x3, x5, [x7, -16]
 ldp x4, x6, [x8, -16]
.Lmemcmp_return2:
 cmp x3, x4
 csel x3, x3, x5, ne
 csel x4, x4, x6, ne
.Lmemcmp_return:
 rev x3, x3
 rev x4, x4
 cmp x3, x4
 cset w0, ne
 cneg w0, w0, lo
 ret
 .p2align 4
.Lmemcmp_less16:
 add x7, x0, x2
 add x8, x1, x2
 tbz x2, 3, .Lmemcmp_less8
 ldr x3, [x0]
 ldr x4, [x1]
 ldr x5, [x7, -8]
 ldr x6, [x8, -8]
 b .Lmemcmp_return2
 .p2align 4
.Lmemcmp_less8:
 tbz x2, 2, .Lmemcmp_less4
 ldr w3, [x0]
 ldr w4, [x1]
 ldr w5, [x7, -4]
 ldr w6, [x8, -4]
 b .Lmemcmp_return2
.Lmemcmp_less4:
 tbz x2, 1, .Lmemcmp_less2
 ldrh w3, [x0]
 ldrh w4, [x1]
 cmp w3, w4
 b.ne .Lmemcmp_return
.Lmemcmp_less2:
 mov w0, 0
 tbz x2, 0, .Lmemcmp_return_zero
 ldrb w3, [x7, -1]
 ldrb w4, [x8, -1]
 sub w0, w3, w4
.Lmemcmp_return_zero:
 ret
.Lmemcmp_loop_align:
 ldp x3, x5, [x0, 16]
 ldp x4, x6, [x1, 16]
 cmp x3, x4
 ccmp x5, x6, 0, eq
 b.ne .Lmemcmp_return2
 and x6, x1, 15
 sub x6, x6, 16
 sub x1, x1, x6
 add x2, x2, x6
 sub x0, x0, x6
 sub x2, x2, 64 + 16
 .p2align 4
.Lmemcmp_loop64:
 ldr q0, [x0, 16]
 ldr q1, [x1, 16]
 subs x2, x2, 64
 ldr q2, [x0, 32]
 ldr q3, [x1, 32]
 eor v0.16b, v0.16b, v1.16b
 eor v1.16b, v2.16b, v3.16b
 ldr q2, [x0, 48]
 ldr q3, [x1, 48]
 umaxp v0.16b, v0.16b, v1.16b
 ldr q4, [x0, 64]!
 ldr q5, [x1, 64]!
 eor v1.16b, v2.16b, v3.16b
 eor v2.16b, v4.16b, v5.16b
 umaxp v1.16b, v1.16b, v2.16b
 umaxp v0.16b, v0.16b, v1.16b
 umaxp v0.16b, v0.16b, v0.16b
 fmov x6, d0
 ccmp x6, 0, 0, hi
 b.eq .Lmemcmp_loop64
 add x2, x2, 64 + 16
 cbz x6, .Lmemcmp_last64
 rev x6, x6
 clz x6, x6
 bic x6, x6, 7
 sub x6, x6, 48
 ldr x3, [x0, x6]
 ldr x4, [x1, x6]
 rev x3, x3
 rev x4, x4
 mov w0, 1
 cmp x3, x4
 cneg w0, w0, lo
 ret
.cfi_endproc; .size aluminos_arm_compare_candidate, .-aluminos_arm_compare_candidate
