.global aluminos_arm_move_short_candidate_sc; .type aluminos_arm_move_short_candidate_sc,%function; aluminos_arm_move_short_candidate_sc:
.global aluminos_arm_copy_short_candidate_sc; .type aluminos_arm_copy_short_candidate_sc,%function; aluminos_arm_copy_short_candidate_sc:
.global aluminos_arm_move_short_candidate; .type aluminos_arm_move_short_candidate,%function; aluminos_arm_move_short_candidate:
.align 6 ; .global aluminos_arm_copy_short_candidate; .type aluminos_arm_copy_short_candidate,%function; aluminos_arm_copy_short_candidate: ; .cfi_startproc ; hint 34
 cmp x2, #16
 b.eq aluminos_arm_copy_exact16
 add x4, x1, x2
 add x5, x0, x2
 cmp x2, 128
 b.hi .Lshort_copy_long
 cmp x2, 32
 b.hi .Lshort_copy32_128
 cmp x2, 16
 b.lo .Lshort_copy16
 ldp x6, x7, [x1]
 ldp x12, x13, [x4, -16]
 stp x6, x7, [x0]
 stp x12, x13, [x5, -16]
 ret
.Lshort_copy16:
 tbz x2, 3, .Lshort_copy8
 ldr x6, [x1]
 ldr x7, [x4, -8]
 str x6, [x0]
 str x7, [x5, -8]
 ret
 .p2align 3
.Lshort_copy8:
 tbz x2, 2, .Lshort_copy4
 ldr w6, [x1]
 ldr w8, [x4, -4]
 str w6, [x0]
 str w8, [x5, -4]
 ret
.Lshort_copy4:
 cbz x2, .Lshort_copy0
 lsr x14, x2, 1
 ldrb w6, [x1]
 ldrb w10, [x4, -1]
 ldrb w8, [x1, x14]
 strb w6, [x0]
 strb w8, [x0, x14]
 strb w10, [x5, -1]
.Lshort_copy0:
 ret
 .p2align 4
.Lshort_copy32_128:
 ldp x6, x7, [x1]
 ldp x8, x9, [x1, 16]
 ldp x10, x11, [x4, -32]
 ldp x12, x13, [x4, -16]
 cmp x2, 64
 b.hi .Lshort_copy128
 stp x6, x7, [x0]
 stp x8, x9, [x0, 16]
 stp x10, x11, [x5, -32]
 stp x12, x13, [x5, -16]
 ret
 .p2align 4
.Lshort_copy128:
 ldp x14, x15, [x1, 32]
 ldp x16, x17, [x1, 48]
 cmp x2, 96
 b.ls .Lshort_copy96
 ldp x2, x3, [x4, -64]
 ldp x1, x4, [x4, -48]
 stp x2, x3, [x5, -64]
 stp x1, x4, [x5, -48]
.Lshort_copy96:
 stp x6, x7, [x0]
 stp x8, x9, [x0, 16]
 stp x14, x15, [x0, 32]
 stp x16, x17, [x0, 48]
 stp x10, x11, [x5, -32]
 stp x12, x13, [x5, -16]
 ret
 .p2align 4
.Lshort_copy_long:
 sub x14, x0, x1
 cbz x14, .Lshort_copy0
 cmp x14, x2
 b.lo .Lshort_copy_long_backwards
 ldp x12, x13, [x1]
 and x14, x0, 15
 bic x3, x0, 15
 sub x1, x1, x14
 add x2, x2, x14
 ldp x6, x7, [x1, 16]
 stp x12, x13, [x0]
 ldp x8, x9, [x1, 32]
 ldp x10, x11, [x1, 48]
 ldp x12, x13, [x1, 64]!
 subs x2, x2, 128 + 16
 b.ls .Lshort_copy64_from_end
.Lshort_loop64:
 stp x6, x7, [x3, 16]
 ldp x6, x7, [x1, 16]
 stp x8, x9, [x3, 32]
 ldp x8, x9, [x1, 32]
 stp x10, x11, [x3, 48]
 ldp x10, x11, [x1, 48]
 stp x12, x13, [x3, 64]!
 ldp x12, x13, [x1, 64]!
 subs x2, x2, 64
 b.hi .Lshort_loop64
.Lshort_copy64_from_end:
 ldp x14, x15, [x4, -64]
 stp x6, x7, [x3, 16]
 ldp x6, x7, [x4, -48]
 stp x8, x9, [x3, 32]
 ldp x8, x9, [x4, -32]
 stp x10, x11, [x3, 48]
 ldp x10, x11, [x4, -16]
 stp x12, x13, [x3, 64]
 stp x14, x15, [x5, -64]
 stp x6, x7, [x5, -48]
 stp x8, x9, [x5, -32]
 stp x10, x11, [x5, -16]
 ret
 .p2align 4
.Lshort_copy_long_backwards:
 ldp x12, x13, [x4, -16]
 and x14, x5, 15
 sub x4, x4, x14
 sub x2, x2, x14
 ldp x6, x7, [x4, -16]
 stp x12, x13, [x5, -16]
 ldp x8, x9, [x4, -32]
 ldp x10, x11, [x4, -48]
 ldp x12, x13, [x4, -64]!
 sub x5, x5, x14
 subs x2, x2, 128
 b.ls .Lshort_copy64_from_start
.Lshort_loop64_backwards:
 stp x6, x7, [x5, -16]
 ldp x6, x7, [x4, -16]
 stp x8, x9, [x5, -32]
 ldp x8, x9, [x4, -32]
 stp x10, x11, [x5, -48]
 ldp x10, x11, [x4, -48]
 stp x12, x13, [x5, -64]!
 ldp x12, x13, [x4, -64]!
 subs x2, x2, 64
 b.hi .Lshort_loop64_backwards
.Lshort_copy64_from_start:
 ldp x2, x3, [x1, 48]
 stp x6, x7, [x5, -16]
 ldp x6, x7, [x1, 32]
 stp x8, x9, [x5, -32]
 ldp x8, x9, [x1, 16]
 stp x10, x11, [x5, -48]
 ldp x10, x11, [x1]
 stp x12, x13, [x5, -64]
 stp x2, x3, [x0, 48]
 stp x6, x7, [x0, 32]
 stp x8, x9, [x0, 16]
 stp x10, x11, [x0]
 ret
.cfi_endproc; .size aluminos_arm_copy_short_candidate, .-aluminos_arm_copy_short_candidate

.p2align 4
.global aluminos_arm_copy_exact16
.type aluminos_arm_copy_exact16,%function
aluminos_arm_copy_exact16:
 ldr q0, [x1]
 str q0, [x0]
 ret
.size aluminos_arm_copy_exact16, .-aluminos_arm_copy_exact16
