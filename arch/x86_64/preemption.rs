//! Reschedule only after IRET leaves the IRQ/IST stack. The interrupted task
//! retains its complete integer and baseline x87/SSE state on its own stack.
use core::sync::atomic::{AtomicPtr, Ordering};
core::arch::global_asm!(include_str!("preemption_probe.S"));
unsafe extern "C" {
    fn aluminos_preemption_probe_x86(flag:*const core::sync::atomic::AtomicU64,deadline:u64)->u64;
    fn aluminos_preemption_clobber_x86();
}
/// Finite native qualification: no function call or yield inside the busy loop.
pub fn probe(flag:&core::sync::atomic::AtomicU64,deadline:u64)->u64 {
    // SAFETY: the assembly only atomically reads the retained flag and counter,
    // preserves its SysV callee state, and returns no borrowed storage.
    unsafe {aluminos_preemption_probe_x86(flag,deadline)}
}
pub fn clobber_probe_registers() {
    // SAFETY: the assembly changes only caller-saved register data.
    unsafe {aluminos_preemption_clobber_x86();}
}

#[repr(C)]
pub struct Hooks {
    pub prepare: extern "C" fn() -> u32,
    pub suspend: extern "C" fn(),
    /// Return nonzero to retry on the same saved frame before restoring IRQs.
    pub finish: extern "C" fn() -> u32,
}
#[unsafe(no_mangle)]
static ALUMINOS_PREEMPT_HOOKS: AtomicPtr<Hooks> = AtomicPtr::new(core::ptr::null_mut());

/// # Safety
/// Permanent non-unwinding callbacks authenticate the current home scheduler.
/// prepare/finish run with raw IF=0 and no Host mask; suspend runs with IF=1.
/// prepare must exclude dispatcher and nested task tails. Baseline x87/SSE is
/// enabled; AVX/XSAVE state is not enabled in this kernel ABI. All task code uses
/// no red zone and owned stacks with interrupt/call headroom.
pub unsafe fn install(hooks: &'static Hooks) {
    let control:u64;
    // SAFETY: caller admits ring 0. Reject extended state rather than silently
    // truncate an enabled XSAVE/AVX context to the baseline FXSAVE layout.
    unsafe {core::arch::asm!("mov {}, cr4",out(reg)control,options(nomem,nostack,preserves_flags));}
    assert_eq!(control & (1<<18),0,"extended state requires an XSAVE context backend");
    let pointer=core::ptr::from_ref(hooks).cast_mut();
    if let Err(previous)=ALUMINOS_PREEMPT_HOOKS.compare_exchange(
        core::ptr::null_mut(),pointer,Ordering::Release,Ordering::Acquire) {
        assert_eq!(previous,pointer,"preemption callbacks changed");
    }
}

core::arch::global_asm!(r#"
.text
// IRQ-only helper: RDX points at RIP,CS,RFLAGS,RSP,SS. RAX/RCX/RDX have
// already been saved by the IRQ stub. No Rust, TLS or allocator runs here.
.global aluminos_preempt_redirect_x86
.type aluminos_preempt_redirect_x86,@function
aluminos_preempt_redirect_x86:
    cmp qword ptr [rip+ALUMINOS_PREEMPT_HOOKS],0
    je 9f
    test qword ptr [rdx+16],512
    jz 9f
    mov rax,[rdx+24]
    sub rax,256
    // This return frame is below both the old task SP and the same-stack IRQ
    // frame. The latter can also be on IST4; never retain that shared stack.
    mov rcx,[rdx]
    mov [rax],rcx
    mov rcx,[rdx+8]
    mov [rax+8],rcx
    mov rcx,[rdx+16]
    mov [rax+16],rcx
    mov rcx,[rdx+24]
    mov [rax+24],rcx
    mov rcx,[rdx+32]
    mov [rax+32],rcx
    mov [rdx+24],rax
    lea rcx,[rip+aluminos_preempt_tail_x86]
    mov [rdx],rcx
    and qword ptr [rdx+16],-513
9:  ret
.size aluminos_preempt_redirect_x86,.-aluminos_preempt_redirect_x86

.type aluminos_preempt_tail_x86,@function
aluminos_preempt_tail_x86:
    // IRET restored the interrupted GPRs. Preserve caller-saved registers too:
    // this is asynchronous, not a cooperative SysV function call.
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov r12,rsp
    and rsp,-16
    sub rsp,512
    fxsave64 [rsp]
    fninit
    ldmxcsr [rip+aluminos_preempt_mxcsr]
    cld
    mov r13,[rip+ALUMINOS_PREEMPT_HOOKS]
2:  call qword ptr [r13]
    test eax,eax
    jz 1f
    sti
    call qword ptr [r13+8]
    cli
    call qword ptr [r13+16]
    // A coalesced request received while this tail was excluded retries on
    // this same full-state frame, with IRQs masked and no recursive tail.
    test eax,eax
    jnz 2b
1:  fxrstor64 [rsp]
    mov rsp,r12
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    // Atomically restore the original RIP/flags/SP. In particular no interrupt
    // can observe a half-restored register image or an enabled-IF return gap.
    iretq
.size aluminos_preempt_tail_x86,.-aluminos_preempt_tail_x86
.section .rodata
.balign 4
aluminos_preempt_mxcsr:
    .long 0x1f80
"#);
