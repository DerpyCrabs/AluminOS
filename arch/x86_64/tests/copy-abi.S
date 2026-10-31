/* Host-only ABI oracle: save the host caller before seeding preserved registers. */
.section .text.aluminos_x86_copy_abi,"ax",@progbits
.globl aluminos_x86_copy_abi
.type aluminos_x86_copy_abi,@function
aluminos_x86_copy_abi:
    pushq %rbp
    pushq %rbx
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15
    subq $8, %rsp
    movq %rdi, (%rsp)
    movabsq $0x1122334455667788, %rbp
    movabsq $0x2233445566778899, %rbx
    movabsq $0x33445566778899aa, %r12
    movabsq $0x445566778899aabb, %r13
    movabsq $0x5566778899aabbcc, %r14
    movabsq $0x66778899aabbccdd, %r15
    cld
    call aluminos_x86_memcpy
    cmpq (%rsp), %rax
    jne .Labi_fail
    pushfq
    popq %rcx
    testl $0x400, %ecx
    jne .Labi_fail
    movabsq $0x1122334455667788, %r10
    cmpq %r10, %rbp
    jne .Labi_fail
    movabsq $0x2233445566778899, %r10
    cmpq %r10, %rbx
    jne .Labi_fail
    movabsq $0x33445566778899aa, %r10
    cmpq %r10, %r12
    jne .Labi_fail
    movabsq $0x445566778899aabb, %r10
    cmpq %r10, %r13
    jne .Labi_fail
    movabsq $0x5566778899aabbcc, %r10
    cmpq %r10, %r14
    jne .Labi_fail
    movabsq $0x66778899aabbccdd, %r10
    cmpq %r10, %r15
    jne .Labi_fail
    xorl %eax, %eax
    jmp .Labi_restore
.Labi_fail:
    movl $1, %eax
.Labi_restore:
    cld
    addq $8, %rsp
    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbx
    popq %rbp
    ret
.size aluminos_x86_copy_abi,.-aluminos_x86_copy_abi
.section .note.GNU-stack,"",@progbits
