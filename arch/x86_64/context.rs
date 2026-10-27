//! SysV AMD64 cooperative context. Ring 0, FS-base MSR, SSE enabled.
//! No interrupt frame, preemption, AVX caller state, or Windows ABI.
#[repr(C, align(16))]
#[derive(Default)]
pub struct Context {
    pub registers: [u64; 8], // rsp, rbx, rbp, r12..r15, FS base
    pub mxcsr: u32,
    pub x87_control: u16,
    reserved: u16,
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
    mov ecx, 0xc0000100
    rdmsr
    shl rdx, 32
    or rax, rdx
    mov [rdi+56], rax
    mov rax, [rsi+56]
    mov rdx, rax
    shr rdx, 32
    wrmsr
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
"#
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

/// Install a raw canonical FS base with the baseline MSR facility (no FSGSBASE
/// CPU feature or CR4 enablement dependency).
/// # Safety
/// Ring 0, sole foreground CPU; backing is valid and retained for this thread,
/// no live code relies on the old TLS, and IRQ code does not use component TLS.
#[cfg(target_arch = "x86_64")]
pub unsafe fn install_thread_pointer(pointer: usize) {
    unsafe {
        core::arch::asm!("wrmsr", in("ecx") 0xc0000100u32,
        in("eax") pointer as u32, in("edx") (pointer >> 32) as u32, options(nostack));
    }
}

/// Current hardware TLS base; ring 0 only, never a synthetic thread identity.
/// # Safety
/// The FS-base MSR must be available at CPL0 on the current CPU.
#[cfg(target_arch = "x86_64")]
pub unsafe fn thread_pointer() -> usize {
    let (low, high): (u32, u32);
    unsafe {
        core::arch::asm!("rdmsr", in("ecx") 0xc0000100u32,
            out("eax") low, out("edx") high, options(nostack));
    }
    ((high as u64) << 32 | low as u64) as usize
}

/// ABI-preserved floating-point controls, distinct from caller-saved FP data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controls {
    pub mxcsr: u32,
    pub x87: u16,
}
#[cfg(target_arch = "x86_64")]
impl Controls {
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
