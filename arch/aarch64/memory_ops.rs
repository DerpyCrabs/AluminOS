//! Pinned ARM scalar copy implementation. ADR0100; strong C ABI overrides.
// No SIMD, stack, sysregs or DC ZVA. Callers supply ordinary readable/writable
// Normal memory with the standard memcpy/memmove extent/lifetime contract.
// SCTLR.A is disabled by the admitted platform; no MMIO access is permitted.
const SHORT_COPY_TRIAL: bool = false;
core::arch::global_asm!(
    ".pushsection .text.aluminos_arm_copy_short,\"ax\",%progbits",
    include_str!("memory-routines/short-copy-candidate.s"),
    ".popsection",
);
core::arch::global_asm!(
    ".pushsection .text.aluminos_arm_copy,\"ax\",%progbits",
    include_str!("memory-routines/candidate.s"),
    include_str!("memory-routines/copy-profile.s"),
    ".global memcpy",
    ".type memcpy,%function",
    ".if {copy_profile}",
    ".set memcpy,aluminos_arm_copy_profile",
    ".elseif {short_copy}",
    ".set memcpy,aluminos_arm_copy_short_candidate",
    ".else",
    ".set memcpy,aluminos_arm_copy_candidate",
    ".endif",
    ".global memmove",
    ".type memmove,%function",
    ".if {copy_profile}",
    ".set memmove,aluminos_arm_copy_profile",
    ".elseif {short_copy}",
    ".set memmove,aluminos_arm_move_short_candidate",
    ".else",
    ".set memmove,aluminos_arm_move_candidate",
    ".endif",
    ".popsection",
    copy_profile = const crate::copy_profile::ENABLED as u8,
    short_copy = const SHORT_COPY_TRIAL as u8,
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

// Private comparison candidate. Same admitted Normal-RAM/FP/ASIMD execution
// contract as fill; uses caller-saved V0..V5 and no stack or system registers.
// Production memcmp remains unchanged until the focused guest comparison passes.
core::arch::global_asm!(
    ".pushsection .text.aluminos_arm_compare,\"ax\",%progbits",
    include_str!("memory-routines/compare-candidate.s"),
    ".popsection",
);

unsafe extern "C" {
    pub(super) fn aluminos_arm_compare_candidate(a: *const core::ffi::c_void, b: *const core::ffi::c_void, n: usize) -> i32;
    pub(super) fn aluminos_arm_copy_candidate(dst: *mut core::ffi::c_void, src: *const core::ffi::c_void, n: usize) -> *mut core::ffi::c_void;
    pub(super) fn aluminos_arm_fill_candidate(dst: *mut core::ffi::c_void, value: core::ffi::c_int, n: usize) -> *mut core::ffi::c_void;
}
