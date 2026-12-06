//! Native C ABI memcpy: exact small scalar copies and bounded REP bulk copies.
//! Callers retain disjoint ordinary readable/writable RAM extents; no MMIO.
//! SysV supplies DF=0. No SIMD/x87, stack, TLS, heap or privileged state is used.

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    include_str!("copy.S"),
    ".global memcpy",
    ".type memcpy,@function",
    ".set memcpy,aluminos_x86_memcpy",
    ".section .text.aluminos_x86_zero_streaming,\"ax\",@progbits",
    ".globl aluminos_x86_zero_streaming",
    ".type aluminos_x86_zero_streaming,@function",
    "aluminos_x86_zero_streaming:",
    "cmpq $0x200000, %rsi",
    "jb 9f",
    "testq $63, %rdi",
    "jnz 9f",
    "testq $63, %rsi",
    "jnz 9f",
    "xorl %eax, %eax",
    ".p2align 4",
    "2:",
    "movntiq %rax, 0(%rdi)",
    "movntiq %rax, 8(%rdi)",
    "movntiq %rax, 16(%rdi)",
    "movntiq %rax, 24(%rdi)",
    "movntiq %rax, 32(%rdi)",
    "movntiq %rax, 40(%rdi)",
    "movntiq %rax, 48(%rdi)",
    "movntiq %rax, 56(%rdi)",
    "addq $64, %rdi",
    "subq $64, %rsi",
    "jnz 2b",
    "sfence",
    "ret",
    "9:",
    "movq %rsi, %rdx",
    "xorl %esi, %esi",
    "jmp memset",
    ".size aluminos_x86_zero_streaming,.-aluminos_x86_zero_streaming",
    options(att_syntax),
);

#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".section .text.aluminos_x86_zero_streaming,\"ax\",%progbits",
    ".globl aluminos_x86_zero_streaming",
    ".type aluminos_x86_zero_streaming,%function",
    "aluminos_x86_zero_streaming:",
    "mov x2, x1",
    "mov x1, #0",
    "b memset",
    ".size aluminos_x86_zero_streaming,.-aluminos_x86_zero_streaming",
);

#[cfg(not(test))]
unsafe extern "C" {
    /// Zero `len` bytes at `dst`, using non-temporal 64-byte streaming stores on
    /// x86_64 for `>= 2 MiB` 64-byte-aligned RAM buffers (0 RFO reads, 0 L3 eviction).
    pub(crate) fn aluminos_x86_zero_streaming(dst: *mut u8, len: usize);
}
