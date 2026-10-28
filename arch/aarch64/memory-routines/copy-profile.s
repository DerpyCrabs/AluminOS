// OS-only size diagnostic. x0..x2 and LR are untouched. Caller-saved scratch
// registers and flags only; the original leaf remains the sole copy algorithm.
.if {copy_profile}
.global aluminos_arm_copy_profile
.type aluminos_arm_copy_profile,%function
.p2align 4
aluminos_arm_copy_profile:
 hint 34
 adrp x9, ALUMINOS_COPY_PROFILE_ENABLED
 ldr x10, [x9, :lo12:ALUMINOS_COPY_PROFILE_ENABLED]
 cbz x10, .Lcopy_profile_done
 mov x10, x2
 cmp x2, #256
 b.ls .Lcopy_profile_bin
 clz x10, x2
 mov x11, #312
 sub x10, x11, x10
.Lcopy_profile_bin:
 adrp x9, ALUMINOS_COPY_PROFILE_COUNTS
 add x9, x9, :lo12:ALUMINOS_COPY_PROFILE_COUNTS
 add x9, x9, x10, lsl #3
.Lcopy_profile_retry:
 ldxr x10, [x9]
 add x10, x10, #1
 stxr w11, x10, [x9]
 cbnz w11, .Lcopy_profile_retry
.Lcopy_profile_done:
 b aluminos_arm_copy_candidate
.size aluminos_arm_copy_profile, .-aluminos_arm_copy_profile
.endif
