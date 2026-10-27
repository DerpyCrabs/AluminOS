//! Pinned ARM scalar copy implementation. ADR0100; strong C ABI overrides.
// No SIMD, stack, sysregs or DC ZVA. Callers supply ordinary readable/writable
// Normal memory with the standard memcpy/memmove extent/lifetime contract.
// SCTLR.A is disabled by the admitted platform; no MMIO access is permitted.
core::arch::global_asm!(
    ".pushsection .text.aluminos_arm_copy,\"ax\",%progbits",
    include_str!("memory-routines/candidate.s"),
    ".global memcpy",
    ".type memcpy,%function",
    ".set memcpy,aluminos_arm_copy_candidate",
    ".global memmove",
    ".type memmove,%function",
    ".set memmove,aluminos_arm_move_candidate",
    ".popsection",
);

// General fill: SIMD/DC ZVA premises and early instruction admission are
// reviewed in ADR0101. The leaf retains its per-call capability fallback.
core::arch::global_asm!(
    ".pushsection .text.aluminos_arm_fill,\"ax\",%progbits",
    include_str!("memory-routines/fill-candidate.s"),
    ".global memset",
    ".type memset,%function",
    ".set memset,aluminos_arm_fill_candidate",
    ".popsection",
);
