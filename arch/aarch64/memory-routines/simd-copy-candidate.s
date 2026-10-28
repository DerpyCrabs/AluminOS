.global aluminos_arm_move_simd_candidate; .type aluminos_arm_move_simd_candidate,%function; aluminos_arm_move_simd_candidate:
.align 6 ; .global aluminos_arm_copy_simd_candidate; .type aluminos_arm_copy_simd_candidate,%function; aluminos_arm_copy_simd_candidate: ; .cfi_startproc ; hint 34
 add x4, x1, x2
 cmp x2, 128
 b.hi .Lsimd_copy_copy_long
 add x5, x0, x2
 cmp x2, 32
 b.hi .Lsimd_copy_copy32_128
 nop
 cmp x2, 16
 b.lo .Lsimd_copy_copy16
 ldr q0, [x1]
 ldr q1, [x4, -16]
 str q0, [x0]
 str q1, [x5, -16]
 ret
 .p2align 4
.Lsimd_copy_copy32_128:
 ldp q0, q1, [x1]
 ldp q2, q3, [x4, -32]
 cmp x2, 64
 b.hi .Lsimd_copy_copy128
 stp q0, q1, [x0]
 stp q2, q3, [x5, -32]
 ret
 .p2align 4
.Lsimd_copy_copy16:
 tbz x2, 3, .Lsimd_copy_copy8
 ldr x6, [x1]
 ldr x7, [x4, -8]
 str x6, [x0]
 str x7, [x5, -8]
 ret
.Lsimd_copy_copy8:
 tbz x2, 2, .Lsimd_copy_copy4
 ldr w6, [x1]
 ldr w8, [x4, -4]
 str w6, [x0]
 str w8, [x5, -4]
 ret
.Lsimd_copy_copy128:
 ldp q4, q5, [x1, 32]
 cmp x2, 96
 b.ls .Lsimd_copy_copy96
 ldp q6, q7, [x4, -64]
 stp q6, q7, [x5, -64]
.Lsimd_copy_copy96:
 stp q0, q1, [x0]
 stp q4, q5, [x0, 32]
 stp q2, q3, [x5, -32]
 ret
.Lsimd_copy_copy4:
 cbz x2, .Lsimd_copy_copy0
 lsr x14, x2, 1
 ldrb w6, [x1]
 ldrb w10, [x4, -1]
 ldrb w8, [x1, x14]
 strb w6, [x0]
 strb w8, [x0, x14]
 strb w10, [x5, -1]
.Lsimd_copy_copy0:
 ret
 .p2align 3
.Lsimd_copy_copy_long:
 add x5, x0, x2
 sub x14, x0, x1
 cmp x14, x2
 b.lo .Lsimd_copy_copy_long_backwards
 ldr q3, [x1]
 and x14, x1, 15
 bic x1, x1, 15
 sub x3, x0, x14
 add x2, x2, x14
 ldp q0, q1, [x1, 16]
 str q3, [x0]
 ldp q2, q3, [x1, 48]
 subs x2, x2, 128 + 16
 b.ls .Lsimd_copy_copy64_from_end
.Lsimd_copy_loop64:
 stp q0, q1, [x3, 16]
 ldp q0, q1, [x1, 80]
 stp q2, q3, [x3, 48]
 ldp q2, q3, [x1, 112]
 add x1, x1, 64
 add x3, x3, 64
 subs x2, x2, 64
 b.hi .Lsimd_copy_loop64
.Lsimd_copy_copy64_from_end:
 ldp q4, q5, [x4, -64]
 stp q0, q1, [x3, 16]
 ldp q0, q1, [x4, -32]
 stp q2, q3, [x3, 48]
 stp q4, q5, [x5, -64]
 stp q0, q1, [x5, -32]
 ret
 .p2align 4
 nop
.Lsimd_copy_copy_long_backwards:
 cbz x14, .Lsimd_copy_copy0
 ldr q3, [x4, -16]
 and x14, x4, 15
 bic x4, x4, 15
 sub x2, x2, x14
 ldp q0, q1, [x4, -32]
 str q3, [x5, -16]
 ldp q2, q3, [x4, -64]
 sub x5, x5, x14
 subs x2, x2, 128
 b.ls .Lsimd_copy_copy64_from_start
.Lsimd_copy_loop64_backwards:
 str q1, [x5, -16]
 str q0, [x5, -32]
 ldp q0, q1, [x4, -96]
 str q3, [x5, -48]
 str q2, [x5, -64]!
 ldp q2, q3, [x4, -128]
 sub x4, x4, 64
 subs x2, x2, 64
 b.hi .Lsimd_copy_loop64_backwards
.Lsimd_copy_copy64_from_start:
 ldp q4, q5, [x1, 32]
 stp q0, q1, [x5, -32]
 ldp q0, q1, [x1]
 stp q2, q3, [x5, -64]
 stp q4, q5, [x0, 32]
 stp q0, q1, [x0]
 ret
.cfi_endproc; .size aluminos_arm_copy_simd_candidate, .-aluminos_arm_copy_simd_candidate
