.text
.global __vdso_time
.type __vdso_time,@function
__vdso_time:
    endbr64
    push %rdi
    sub $16, %rsp
    mov %rsp, %rsi
    xor %edi, %edi
    mov $228, %eax
    syscall
    test %rax, %rax
    jne 1f
    mov (%rsp), %rax
    mov 16(%rsp), %rdi
    test %rdi, %rdi
    je 1f
    mov %rax, (%rdi)
1:
    add $24, %rsp
    ret
.size __vdso_time, .-__vdso_time
