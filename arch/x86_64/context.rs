//! SysV AMD64 cooperative context with FS base, FP controls and XMM6–XMM15.
#[repr(C, align(16))]
#[derive(Default)]
pub struct Context {
    pub registers: [u64; 8], // rsp, rbx, rbp, r12..r15, FS base
    pub mxcsr: u32,
    pub x87_control: u16,
    reserved: u16,
    _pad: u64,
    pub xmm: [[u64; 2]; 10],
}
impl Context {
    /// # Safety
    /// [bottom, top) is an exclusively owned writable stack retained until this
    /// context has stopped. TLS is valid until then. Entry must never unwind.
    pub unsafe fn initialize(
        bottom: usize,
        top: usize,
        tls: usize,
        entry: extern "C" fn(usize) -> !,
        argument: usize,
    ) -> Self {
        assert!(top.checked_sub(bottom).is_some_and(|n| n >= 4096));
        let sp = (top & !15) - 8;
        unsafe {
            (sp as *mut usize).write(aluminos_thread_start_x86 as *const () as usize);
        }
        Self {
            registers: [
                sp as u64,
                0,
                0,
                argument as u64,
                entry as *const () as u64,
                0,
                0,
                tls as u64,
            ],
            mxcsr: 0x1f80,
            x87_control: 0x037f,
            reserved: 0,
            _pad: 0,
            xmm: [[0; 2]; 10],
        }
    }
}
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    r#"
.text
.global aluminos_context_switch_x86
.type aluminos_context_switch_x86,@function
aluminos_context_switch_x86:
    mov [rdi], rsp
    mov [rdi+8], rbx
    mov [rdi+16], rbp
    mov [rdi+24], r12
    mov [rdi+32], r13
    mov [rdi+40], r14
    mov [rdi+48], r15
    stmxcsr [rdi+64]
    fnstcw [rdi+68]
    movdqa [rdi+80], xmm6
    movdqa [rdi+96], xmm7
    movdqa [rdi+112], xmm8
    movdqa [rdi+128], xmm9
    movdqa [rdi+144], xmm10
    movdqa [rdi+160], xmm11
    movdqa [rdi+176], xmm12
    movdqa [rdi+192], xmm13
    movdqa [rdi+208], xmm14
    movdqa [rdi+224], xmm15
    cmp byte ptr [rip + {fast_base}], 0
    jz 2f
    rdfsbase rax
    mov [rdi+56], rax
    mov rax, [rsi+56]
    wrfsbase rax
    jmp 3f
2:
    mov ecx, 0xc0000100
    rdmsr
    shl rdx, 32
    or rax, rdx
    mov [rdi+56], rax
    mov rax, [rsi+56]
    mov rdx, rax
    shr rdx, 32
    wrmsr
3:
    movdqa xmm6, [rsi+80]
    movdqa xmm7, [rsi+96]
    movdqa xmm8, [rsi+112]
    movdqa xmm9, [rsi+128]
    movdqa xmm10, [rsi+144]
    movdqa xmm11, [rsi+160]
    movdqa xmm12, [rsi+176]
    movdqa xmm13, [rsi+192]
    movdqa xmm14, [rsi+208]
    movdqa xmm15, [rsi+224]
    ldmxcsr [rsi+64]
    fldcw [rsi+68]
    mov rsp, [rsi]
    mov rbx, [rsi+8]
    mov rbp, [rsi+16]
    mov r12, [rsi+24]
    mov r13, [rsi+32]
    mov r14, [rsi+40]
    mov r15, [rsi+48]
    ret
.size aluminos_context_switch_x86, .-aluminos_context_switch_x86
.global aluminos_thread_start_x86
.type aluminos_thread_start_x86,@function
aluminos_thread_start_x86:
    mov rdi, r12
    call r13
    ud2
.size aluminos_thread_start_x86, .-aluminos_thread_start_x86
"#,
    fast_base = sym FAST_BASE_READS,
);
unsafe extern "C" {
    fn aluminos_thread_start_x86();
    /// # Safety
    /// Both contexts are live/disjoint; outgoing is current, incoming was
    /// initialized or saved here. Same CPU, IRQs masked, no borrowed mutable
    /// scheduler state across this call. Kernel stacks must disable red zone.
    #[link_name = "aluminos_context_switch_x86"]
    pub fn switch(outgoing: *mut Context, incoming: *const Context);
}

/// Install a raw canonical FS base using the admitted base-access mechanism.
/// # Safety
/// Ring 0, sole foreground CPU; backing is valid and retained for this thread,
/// no live code relies on the old TLS, and IRQ code does not use component TLS.
#[cfg(target_arch = "x86_64")]
pub unsafe fn install_thread_pointer(pointer: usize) {
    unsafe {
        if FAST_BASE_READS.0.load(core::sync::atomic::Ordering::Acquire) {
            core::arch::asm!("wrfsbase {}", in(reg) pointer, options(nostack, preserves_flags));
            return;
        }
        core::arch::asm!("wrmsr", in("ecx") 0xc0000100u32,
        in("eax") pointer as u32, in("edx") (pointer >> 32) as u32, options(nostack));
    }
}

// Published only after every CPU has completed its final root transition.
#[repr(transparent)]
pub struct BaseReadAdmission(core::sync::atomic::AtomicBool);
// Assembly consumers may read the byte. Only publish_base_reads may enable it.
pub static FAST_BASE_READS: BaseReadAdmission = BaseReadAdmission(core::sync::atomic::AtomicBool::new(false));
pub const FSGSBASE: u64 = 1 << 16;
pub const OSXSAVE: u64 = 1 << 18;

/// Non-paging controls owned by FP setup and base-read admission. Existing
/// enabled controls cannot be cleared; every other bit remains immutable.
pub fn controls_preserved(before: u64, after: u64) -> bool {
    let owned = (1 << 9) | FSGSBASE | OSXSAVE;
    before & !owned == after & !owned && before & owned & !after == 0
}

/// # Safety
/// CPL0, final root transition complete; no subsequent CR4 restoration.
#[cfg(target_arch="x86_64")]
pub unsafe fn admit_base_reads() -> bool {
    // SAFETY: CPUID is available on the admitted x86-64 CPU; query leaf only
    // when supported. CR4 changes only the explicitly owned non-paging bit.
    unsafe {
        if core::arch::x86_64::__cpuid(0).eax < 7
            || core::arch::x86_64::__cpuid_count(7, 0).ebx & 1 == 0 { return false; }
        let mut control: u64;
        core::arch::asm!("mov {}, cr4", out(reg) control, options(nomem, nostack, preserves_flags));
        control |= FSGSBASE;
        core::arch::asm!("mov cr4, {}", in(reg) control, options(nostack, preserves_flags));
        core::arch::asm!("mov {}, cr4", out(reg) control, options(nomem, nostack, preserves_flags));
        control & FSGSBASE != 0
    }
}

/// Enable the supported x87, SSE and AVX user state on this CPU.
/// # Safety
/// CPL0 on the current CPU, before task execution. All executable CPUs
/// must use the same permanent XCR0 configuration for preemption.
#[cfg(target_arch = "x86_64")]
pub unsafe fn admit_xsave() -> Option<(u32, u64)> {
    use core::arch::x86_64::{__cpuid, __cpuid_count};
    unsafe {
        if __cpuid(1).ecx & (1 << 26) == 0 {
            return None;
        }
        let mut control: u64;
        core::arch::asm!("mov {}, cr4", out(reg) control, options(nomem, nostack, preserves_flags));
        core::arch::asm!("mov cr4, {}", in(reg) control | OSXSAVE, options(nostack, preserves_flags));
        core::arch::asm!("mov {}, cr4", out(reg) control, options(nomem, nostack, preserves_flags));
        if control & OSXSAVE == 0 {
            return None;
        }
        let features = __cpuid_count(0xD, 0);
        let supported = ((features.edx as u64) << 32) | features.eax as u64;
        let mask = supported & 0x7;
        if mask & 0x3 != 0x3 {
            return None;
        }
        core::arch::asm!("xsetbv", in("ecx") 0u32, in("eax") mask as u32,
            in("edx") (mask >> 32) as u32, options(nostack));
        let size = __cpuid_count(0xD, 0).ebx;
        (512..=4096).contains(&size).then_some((size, mask))
    }
}

pub fn all_base_reads_admitted(cpus:impl Iterator<Item=(bool,bool)>)->bool {
    let mut any=false;
    for (ready,enabled) in cpus {if !ready||!enabled{return false}any=true;}
    any
}

/// # Safety
/// all_enabled certifies permanent CPUID/CR4 admission on every executable CPU.
pub unsafe fn publish_base_reads(all_enabled: bool) {
    if all_enabled { FAST_BASE_READS.0.store(true, core::sync::atomic::Ordering::Release); }
}

/// # Safety
/// CPL0 with the baseline FS/GS MSRs available. Admission is permanent.
#[cfg(target_arch="x86_64")]
pub unsafe fn base_read<const GS: bool>() -> usize {
    if FAST_BASE_READS.0.load(core::sync::atomic::Ordering::Acquire) {
        let value: usize;
        // SAFETY: publication covers all executable CPUs after CPUID + CR4.
        unsafe {
            if GS { core::arch::asm!("rdgsbase {}", out(reg) value, options(nomem, nostack, preserves_flags)); }
            else { core::arch::asm!("rdfsbase {}", out(reg) value, options(nomem, nostack, preserves_flags)); }
        }
        value
    } else {
        let (low, high): (u32, u32);
        // SAFETY: baseline architectural MSRs, actual numeric hardware value.
        unsafe { core::arch::asm!("rdmsr", in("ecx") if GS { 0xc0000101u32 } else { 0xc0000100u32 },
            out("eax") low, out("edx") high, options(nostack)); }
        ((high as u64) << 32 | low as u64) as usize
    }
}

/// Current hardware TLS base; ring 0 only, never a synthetic thread identity.
/// # Safety
/// The FS-base MSR must be available at CPL0 on the current CPU.
#[cfg(target_arch = "x86_64")]
pub unsafe fn thread_pointer() -> usize {
    // SAFETY: caller supplies CPL0/MSR preconditions.
    unsafe { base_read::<false>() }
}

/// ABI-preserved floating-point controls, distinct from caller-saved FP data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controls {
    pub mxcsr: u32,
    pub x87: u16,
}
#[cfg(target_arch = "x86_64")]
impl Controls {
    /// Distinct rounding modes for the cooperative context-switch diagnostic.
    pub const fn diagnostic_pair() -> [Self; 2] {
        [Self { mxcsr: 0x3f80, x87: 0x077f }, Self { mxcsr: 0x5f80, x87: 0x0b7f }]
    }
    /// # Safety
    /// x87/SSE control access is enabled on this CPU.
    pub unsafe fn read() -> Self {
        let mut value = Self { mxcsr: 0, x87: 0 };
        unsafe {
            core::arch::asm!("stmxcsr [{}]", "fnstcw [{}]",
                in(reg) &mut value.mxcsr, in(reg) &mut value.x87,
                options(nostack));
        }
        value
    }
    /// # Safety
    /// x87/SSE enabled; values contain no reserved bits and mask exceptions.
    /// Caller accepts these controls for subsequent code on this thread.
    pub unsafe fn install(self) {
        unsafe {
            core::arch::asm!("ldmxcsr [{}]", "fldcw [{}]",
                in(reg) &self.mxcsr, in(reg) &self.x87,
                options(nostack));
        }
    }
}

/// Read the first word of native probe TLS through the actual FS segment.
/// # Safety
/// FS base points to an owned, initialized, readable usize on the current CPU.
/// This helper defines no personality TCB layout.
#[cfg(target_arch = "x86_64")]
pub unsafe fn tls_word() -> usize {
    let word;
    unsafe { core::arch::asm!("mov {}, fs:[0]", out(reg) word, options(nostack, readonly)); }
    word
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
use super::*;
#[test]

fn x86_initial_frame_has_sysv_alignment_and_safe_fp_defaults() {
    #[repr(align(16))]
    struct Stack([u8; 4096]);
    let mut stack = Stack([0; 4096]);
    extern "C" fn entry(_: usize) -> ! { panic!("layout test must not enter") }
    let bottom = stack.0.as_mut_ptr() as usize;
    // SAFETY: owned writable aligned stack; no switch occurs in this test.
    let context = unsafe { Context::initialize(bottom, bottom + 4096, 0x1000, entry, 7) };
    assert_eq!(context.registers[0] as usize, bottom + 4096 - 8);
    assert_eq!(context.registers[0] % 16, 8);
    assert_eq!(context.registers[3], 7);
    assert_eq!(context.registers[4], entry as *const () as u64);
    assert_eq!(context.registers[7], 0x1000);
    assert_eq!(context.mxcsr, 0x1f80);
    assert_eq!(context.x87_control, 0x037f);
}

}

/// Sample the current stack pointer. This numeric observation grants no stack
/// ownership, extent, or mapping authority; callers authenticate bounds separately.
#[inline(always)]
pub fn stack_pointer() -> usize {
    let pointer: usize;
    // SAFETY: read-only architectural register observation, no memory or flags changed.
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) pointer, options(nomem, nostack, preserves_flags)); }
    pointer
}

#[cfg(test)]
mod base_policy_tests {
    #[test]
    fn context_xmm_layout() {
        assert_eq!(core::mem::offset_of!(super::Context, xmm), 80);
        assert_eq!(core::mem::align_of::<super::Context>(), 16);
    }
    #[test]
    fn fast_reads_require_a_complete_nonempty_cpu_set() {
        use super::all_base_reads_admitted as admitted;
        assert!(!admitted([].into_iter()));
        assert!(!admitted([(true,true),(false,true)].into_iter()));
        assert!(!admitted([(true,true),(true,false)].into_iter()));
        assert!(admitted([(true,true),(true,true)].into_iter()));
    }
    #[test]
    fn owned_controls_only_and_monotonic() {
        use super::*;
        assert!(controls_preserved(0x20, 0x20 | FSGSBASE | OSXSAVE | (1 << 9)));
        assert!(!controls_preserved(0x20 | FSGSBASE, 0x20));
        assert!(!controls_preserved(0x20 | OSXSAVE, 0x20));
        for bit in [7, 12, 17, 20, 21, 22, 23, 24, 27] {
            assert!(!controls_preserved(0x20, 0x20 | (1 << bit)));
        }
    }
}
