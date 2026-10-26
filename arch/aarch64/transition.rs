//! One-shot EL1 root replacement; deliberately not wired into bootstrap yet.
//! See TRANSITION.md for the state proof and the parent integration gates.
use core::arch::global_asm;

unsafe extern "C" {
    /// Replace both translation roots through an owned empty root and low alias.
    /// Returns at the original high LR/SP, with DAIF masked and image-owned
    /// high fault-halt vectors installed. Does not restore the inherited VBAR.
    ///
    /// # Safety
    /// Caller must establish every condition in TRANSITION.md before entry:
    /// sole running PE, supported EL1 controls, stable ASID-zero regime, genuine
    /// permanently owned physical table identities, published compatible tables,
    /// exact RX aliases of this linked code, and retained high return/stack/data.
    /// Roots are raw 4-KiB-aligned PAs, not virtual pointers or encoded TTBRs.
    /// `empty_root_pa` names a real all-invalid page, never an assumed PA zero.
    /// `low_entry_va` and `low_vectors_va` must be exact corresponding aliases
    /// of the exported symbols, not independently supplied executable code.
    /// This function validates nothing and conveys no safe activation authority.
    /// Parent must read back actual TTBR0/1 and controls and walk those roots.
    #[link_name = "__aluminos_switch_roots"]
    pub fn switch_roots(
        empty_root_pa: u64,
        temporary_lower_root_pa: u64,
        final_upper_root_pa: u64,
        final_lower_root_pa: u64,
        low_entry_va: u64,
        low_vectors_va: u64,
    );

    /// Half-open, page-aligned linked text extent to alias RX in temporary TTBR0.
    pub static __aluminos_transition_start: u8;
    pub static __aluminos_transition_end: u8;
    /// Address-only symbols; never call the low entry using the Rust/C ABI.
    pub static __aluminos_transition_low_entry: u8;
    pub static __aluminos_transition_vectors: u8;
}

// This is the entire function body, not inline assembly in a compiler frame.
// x0..x5 are arguments; x6/x7 hold high continuation/vector addresses. Nothing
// touches x18, x19..x30, SP, SIMD, memory, a literal pool, or an external symbol.
global_asm!(
    r#"
    .pushsection .text.aluminos_transition, "ax", @progbits
    .balign 4096
    .global __aluminos_transition_start
    .global __aluminos_switch_roots
    .type __aluminos_switch_roots, %function
__aluminos_transition_start:
__aluminos_switch_roots:
    msr daifset, #15
    adr x6, .Ltransition_high_return
    adr x7, .Ltransition_vectors
    msr vbar_el1, x7
    isb

    // Break inherited lower half while instruction/vector fetches remain high.
    dsb ish
    msr ttbr0_el1, x0
    isb
    tlbi vmalle1is
    dsb ish
    isb
    // Make the prepared temporary lower half, then enter its exact code alias.
    dsb ish
    msr ttbr0_el1, x1
    isb
    br x4

    .global __aluminos_transition_low_entry
__aluminos_transition_low_entry:
    msr vbar_el1, x5
    isb
    // All fetches (including exception entry) now use TTBR0; no data accesses.
    dsb ish
    msr ttbr1_el1, x0
    isb
    tlbi vmalle1is
    dsb ish
    isb
    dsb ish
    msr ttbr1_el1, x2
    isb
    // High vectors are now reachable. Keep the saved high address in x7.
    msr vbar_el1, x7
    isb
    br x6

.Ltransition_high_return:
    // Retire the complete temporary lower environment before returning to Rust.
    dsb ish
    msr ttbr0_el1, x0
    isb
    tlbi vmalle1is
    dsb ish
    isb
    dsb ish
    msr ttbr0_el1, x3
    isb
    ret
    .size __aluminos_switch_roots, . - __aluminos_switch_roots

    // All 16 architectural vector slots have their own stackless fatal loop.
    // Branches stay in the slot at either alias. No WFE/WFI trapping dependency.
    .balign 2048
    .global __aluminos_transition_vectors
__aluminos_transition_vectors:
.Ltransition_vectors:
    .rept 16
    msr daifset, #15
    b .
    .balign 128
    .endr
    .balign 4096
    .global __aluminos_transition_end
__aluminos_transition_end:
    .popsection
"#
);
