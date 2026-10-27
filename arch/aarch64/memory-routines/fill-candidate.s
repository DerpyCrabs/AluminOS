.align 6 ; .global aluminos_arm_fill_candidate; .type aluminos_arm_fill_candidate,%function; aluminos_arm_fill_candidate: ; .cfi_startproc ; hint 34
 dup v0.16B, w1
 cmp x2, 16
 b.lo .Lset_small
 add x4, x0, x2
 cmp x2, 64
 b.hi .Lset_128
 mov x3, 48
 and x3, x3, x2, lsr 1
 sub x5, x4, x3
 str q0, [x0]
 str q0, [x0, x3]
 str q0, [x5, -16]
 str q0, [x4, -16]
 ret
 .p2align 4
.Lset_small:
 add x4, x0, x2
 cmp x2, 4
 b.lo 2f
 lsr x3, x2, 3
 sub x5, x4, x3, lsl 2
 str s0, [x0]
 str s0, [x0, x3, lsl 2]
 str s0, [x5, -4]
 str s0, [x4, -4]
 ret
2: cbz x2, 3f
 lsr x3, x2, 1
 strb w1, [x0]
 strb w1, [x0, x3]
 strb w1, [x4, -1]
3: ret
 .p2align 4
.Lset_128:
 bic x3, x0, 15
 cmp x2, 128
 b.hi .Lset_long
 stp q0, q0, [x0]
 stp q0, q0, [x0, 32]
 stp q0, q0, [x4, -64]
 stp q0, q0, [x4, -32]
 ret
 .p2align 4
.Lset_long:
 str q0, [x0]
 str q0, [x3, 16]
 tst w1, 255
 b.ne .Lno_zva
 mrs x5, dczid_el0
 and x5, x5, 31
 cmp x5, 4
 b.ne .Lno_zva
 stp q0, q0, [x3, 32]
 bic x3, x0, 63
 sub x2, x4, x3
 sub x2, x2, 64 + 64
 stp q0, q0, [x4, -64]
 stp q0, q0, [x4, -32]
 .p2align 4
.Lzva64_loop:
 add x3, x3, 64
 dc zva, x3
 subs x2, x2, 64
 b.hi .Lzva64_loop
 ret
 .p2align 3
.Lno_zva:
 sub x2, x4, x3
 sub x2, x2, 64 + 32
.Lno_zva_loop:
 stp q0, q0, [x3, 32]
 stp q0, q0, [x3, 64]
 add x3, x3, 64
 subs x2, x2, 64
 b.hi .Lno_zva_loop
 stp q0, q0, [x4, -64]
 stp q0, q0, [x4, -32]
 ret
.cfi_endproc; .size aluminos_arm_fill_candidate, .-aluminos_arm_fill_candidate
