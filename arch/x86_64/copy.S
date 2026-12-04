/* SysV memcpy for ordinary nonoverlapping RAM. DF is clear on entry/return.
 * Exact-width scalar accesses only; no SIMD, stack, TLS or allocator state. */
.section .text.aluminos_x86_memcpy,"ax",@progbits
.p2align 4
.globl aluminos_x86_memcpy
.type aluminos_x86_memcpy,@function
aluminos_x86_memcpy:
    .cfi_startproc
    movq %rdi, %rax
    cmpq $16, %rdx
    ja .Lcopy_above16
    cmpq $8, %rdx
    jae .Lcopy8_16
    cmpq $4, %rdx
    jae .Lcopy4_7
    testq %rdx, %rdx
    je .Lcopy_return
    movzbl (%rsi), %ecx
    movzbl -1(%rsi,%rdx), %r8d
    movb %cl, (%rdi)
    movb %r8b, -1(%rdi,%rdx)
    shrq $1, %rdx
    movzbl (%rsi,%rdx), %ecx
    movb %cl, (%rdi,%rdx)
.Lcopy_return:
    ret
.Lcopy4_7:
    movl (%rsi), %ecx
    movl -4(%rsi,%rdx), %r8d
    movl %ecx, (%rdi)
    movl %r8d, -4(%rdi,%rdx)
    ret
.Lcopy8_16:
    movq (%rsi), %rcx
    movq -8(%rsi,%rdx), %r8
    movq %rcx, (%rdi)
    movq %r8, -8(%rdi,%rdx)
    ret
.Lcopy_above16:
    cmpq $32, %rdx
    ja .Lcopy_above32
    movq (%rsi), %rcx
    movq 8(%rsi), %r8
    movq -16(%rsi,%rdx), %r9
    movq -8(%rsi,%rdx), %r10
    movq %rcx, (%rdi)
    movq %r8, 8(%rdi)
    movq %r9, -16(%rdi,%rdx)
    movq %r10, -8(%rdi,%rdx)
    ret
.Lcopy_above32:
    cmpq $64, %rdx
    ja .Lcopy_bulk
    movq (%rsi), %rcx
    movq 8(%rsi), %r8
    movq 16(%rsi), %r9
    movq 24(%rsi), %r10
    movq %rcx, (%rdi)
    movq %r8, 8(%rdi)
    movq %r9, 16(%rdi)
    movq %r10, 24(%rdi)
    movq -32(%rsi,%rdx), %rcx
    movq -24(%rsi,%rdx), %r8
    movq -16(%rsi,%rdx), %r9
    movq -8(%rsi,%rdx), %r10
    movq %rcx, -32(%rdi,%rdx)
    movq %r8, -24(%rdi,%rdx)
    movq %r9, -16(%rdi,%rdx)
    movq %r10, -8(%rdi,%rdx)
    ret
.Lcopy_bulk:
    cmpq $256, %rdx
    ja .Lcopy_large
.Lcopy_loop32:
    movq (%rsi), %rcx
    movq 8(%rsi), %r8
    movq 16(%rsi), %r9
    movq 24(%rsi), %r10
    movq %rcx, (%rdi)
    movq %r8, 8(%rdi)
    movq %r9, 16(%rdi)
    movq %r10, 24(%rdi)
    addq $32, %rsi
    addq $32, %rdi
    subq $32, %rdx
    cmpq $32, %rdx
    ja .Lcopy_loop32
    movq -32(%rsi,%rdx), %rcx
    movq -24(%rsi,%rdx), %r8
    movq -16(%rsi,%rdx), %r9
    movq -8(%rsi,%rdx), %r10
    movq %rcx, -32(%rdi,%rdx)
    movq %r8, -24(%rdi,%rdx)
    movq %r9, -16(%rdi,%rdx)
    movq %r10, -8(%rdi,%rdx)
    ret
.Lcopy_large:
    testl $7, %edi
    jz .Lcopy_aligned
    movl %edi, %ecx
    negl %ecx
    andl $7, %ecx
    subq %rcx, %rdx
    rep movsb
.Lcopy_aligned:
    movq %rdx, %rcx
    shrq $3, %rcx
    rep movsq
    movl %edx, %ecx
    andl $7, %ecx
    jz .Lcopy_large_done
    rep movsb
.Lcopy_large_done:
    ret
    .cfi_endproc
.size aluminos_x86_memcpy,.-aluminos_x86_memcpy
.section .note.GNU-stack,"",@progbits
