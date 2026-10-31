//! Native C ABI memcpy: exact small scalar copies and bounded REP bulk copies.
//! Callers retain disjoint ordinary readable/writable RAM extents; no MMIO.
//! SysV supplies DF=0. No SIMD/x87, stack, TLS, heap or privileged state is used.

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    include_str!("copy.S"),
    ".global memcpy",
    ".type memcpy,@function",
    ".set memcpy,aluminos_x86_memcpy",
    options(att_syntax),
);

#[cfg(target_arch = "x86_64")]
unsafe extern "C" {
    /// Standard memcpy extent, lifetime, nonoverlap and SysV DF obligations.
    pub fn aluminos_x86_memcpy(dst: *mut u8, src: *const u8, bytes: usize) -> *mut u8;
}
