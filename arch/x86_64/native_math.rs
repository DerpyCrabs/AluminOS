//! Exercise the actual linked public math symbols through the C/C++ SysV ABI.
//! Assembly keeps this oracle independent of Rust's selected float ABI and
//! prevents constant folding or replacement with compiler intrinsics.
core::arch::global_asm!(r#"
.section .text
.global aluminos_x86_native_math_check
.type aluminos_x86_native_math_check,@function
aluminos_x86_native_math_check:
    sub rsp,8
    mov eax,0x3fc00000
    movd xmm0,eax
    call floorf
    movd eax,xmm0
    cmp eax,0x3f800000
    jne 1f
    mov eax,0xbfc00000
    movd xmm0,eax
    call ceilf
    movd eax,xmm0
    cmp eax,0xbf800000
    jne 2f
    mov eax,0x40800000
    movd xmm0,eax
    mov eax,0x3f000000
    movd xmm1,eax
    call powf
    movd eax,xmm0
    cmp eax,0x40000000
    jne 3f
    mov rax,0x4016000000000000
    movq xmm0,rax
    mov rax,0x4000000000000000
    movq xmm1,rax
    call fmod
    movq rax,xmm0
    mov rcx,0x3ff8000000000000
    cmp rax,rcx
    jne 4f
    xor eax,eax
    jmp 5f
1:  mov eax,1
    jmp 5f
2:  mov eax,2
    jmp 5f
3:  mov eax,3
    jmp 5f
4:  mov eax,4
5:  add rsp,8
    ret
.size aluminos_x86_native_math_check,.-aluminos_x86_native_math_check
"#);

unsafe extern "C" { fn aluminos_x86_native_math_check() -> u32; }

/// # Safety
/// Current CPU has baseline SSE controls initialized, an ABI-aligned owned
/// stack and no IRQ handler that modifies FP/SIMD state.
pub unsafe fn verify() -> Result<(),u32> {
    // SAFETY: caller establishes the actual native execution prerequisites.
    let failure = unsafe { aluminos_x86_native_math_check() };
    if failure==0 {Ok(())} else {Err(failure)}
}
