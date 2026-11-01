.text
.global aluminos_preemption_probe_x86
.type aluminos_preemption_probe_x86,@function
aluminos_preemption_probe_x86:
    sub rsp,16
    mov ecx,0x12345678
    mov r8d,0x23456789
    mov r9d,0x3456789a
    mov r10d,0x456789ab
    mov r11d,0x56789abc
    pcmpeqd xmm0,xmm0
    pcmpeqd xmm15,xmm15
    fld1
1:  cmp qword ptr [rdi],2
    je 2f
    rdtsc
    shl rdx,32
    or rax,rdx
    cmp rax,rsi
    jae 6f
    pause
    jmp 1b
2:  cmp rcx,0x12345678
    jne 7f
    cmp r8,0x23456789
    jne 7f
    cmp r9,0x3456789a
    jne 7f
    cmp r10,0x456789ab
    jne 7f
    cmp r11,0x56789abc
    jne 7f
    movq rax,xmm0
    cmp rax,-1
    jne 8f
    psrldq xmm0,8
    movq rax,xmm0
    cmp rax,-1
    jne 8f
    movq rax,xmm15
    cmp rax,-1
    jne 8f
    psrldq xmm15,8
    movq rax,xmm15
    cmp rax,-1
    jne 8f
    fstp qword ptr [rsp]
    mov rax,0x3ff0000000000000
    cmp [rsp],rax
    jne 5f
    xor eax,eax
    add rsp,16
    ret
5:  mov eax,4
    add rsp,16
    ret
6:  mov eax,1
    jmp 9f
7:  mov eax,2
    jmp 9f
8:  mov eax,3
9:  fstp qword ptr [rsp]
    add rsp,16
    ret
.size aluminos_preemption_probe_x86,.-aluminos_preemption_probe_x86

.global aluminos_preemption_clobber_x86
.type aluminos_preemption_clobber_x86,@function
aluminos_preemption_clobber_x86:
    xor ecx,ecx
    xor r8d,r8d
    xor r9d,r9d
    xor r10d,r10d
    xor r11d,r11d
    pxor xmm0,xmm0
    pxor xmm15,xmm15
    // ABI permits caller-saved data changes, but keep the x87 control word
    // and empty entry stack contract. This dirties the physical x87 register.
    fldz
    fstp st(0)
    ret
.size aluminos_preemption_clobber_x86,.-aluminos_preemption_clobber_x86
