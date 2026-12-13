//! Reschedule only after IRET leaves the IRQ/IST stack. The interrupted task
//! retains its complete integer and enabled FP/vector state on its own stack.
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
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

pub(crate) static XSAVE_SIZE: AtomicU32 = AtomicU32::new(0);
pub(crate) static XSAVE_MASK_LO: AtomicU32 = AtomicU32::new(0);
pub(crate) static XSAVE_MASK_HI: AtomicU32 = AtomicU32::new(0);
static XSAVE_CHECK_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static XSAVE_RECORDED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static MIGRATION_ADMITTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);
static LAST_WIN64_RIP: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static LAST_PREEMPT_RIP: [core::sync::atomic::AtomicU64; 64] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 64];

pub fn last_win64_rip() -> u64 {
    LAST_WIN64_RIP.load(Ordering::Relaxed)
}

pub fn last_preempt_rip(cpu: usize) -> u64 {
    LAST_PREEMPT_RIP.get(cpu).map_or(0, |a| a.load(Ordering::Relaxed))
}

extern "C" fn record_preempt_rip(rip: u64) {
    if let Some(cpu) = crate::arch::runtime::current_cpu_index() {
        if let Some(slot) = LAST_PREEMPT_RIP.get(cpu) {
            slot.store(rip, Ordering::Relaxed);
        }
    }
}

/// Whether all online CPUs verified identical XSAVE/FP save layout.
/// (Invariant TSC parity across CPUs is separately enforced by `smp.rs` / `time.rs`.)
pub fn migration_admitted() -> bool {
    MIGRATION_ADMITTED.load(Ordering::Acquire)
}

/// # Safety
/// Permanent non-unwinding callbacks authenticate the current home scheduler.
/// prepare/finish run with raw IF=0 and no Host mask; suspend runs with IF=1.
/// prepare must exclude dispatcher and nested task tails. All CPUs use the same
/// permanent FP configuration before any tail can run. Task stacks disable the
/// red zone and have headroom for the enabled save area and callback frames.
pub unsafe fn install(hooks: &'static Hooks) {
    let control: u64;
    unsafe {
        core::arch::asm!("mov {}, cr4", out(reg) control, options(nomem, nostack, preserves_flags));
    }
    while XSAVE_CHECK_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    let (cur_size, cur_lo, cur_hi) = if control & (1 << 18) != 0 {
        let (lo, hi): (u32, u32);
        let size = unsafe {
            core::arch::asm!("xgetbv", in("ecx") 0u32, out("eax") lo, out("edx") hi,
                options(nomem, nostack, preserves_flags));
            core::arch::x86_64::__cpuid_count(0xD, 0).ebx
        };
        assert!((512..=4096).contains(&size));
        ((size + 63) & !63, lo, hi)
    } else {
        (0, 0, 0)
    };
    if !XSAVE_RECORDED.swap(true, Ordering::AcqRel) {
        XSAVE_MASK_LO.store(cur_lo, Ordering::Relaxed);
        XSAVE_MASK_HI.store(cur_hi, Ordering::Relaxed);
        XSAVE_SIZE.store(cur_size, Ordering::Release);
    } else if XSAVE_SIZE.load(Ordering::Acquire) != cur_size
        || XSAVE_MASK_LO.load(Ordering::Acquire) != cur_lo
        || XSAVE_MASK_HI.load(Ordering::Acquire) != cur_hi
    {
        MIGRATION_ADMITTED.store(false, Ordering::Release);
    }
    XSAVE_CHECK_LOCK.store(false, Ordering::Release);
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
    test rax,rax
    js 8f
    cmp qword ptr [rip+ALUMINOS_LINUX_KSTACK_LOOKUP+8],0
    je 8f
    cmp qword ptr [rip+ALUMINOS_WIN64_GS_ACTIVE],0
    jne 8f
    mov rax,qword ptr gs:[712]
    test rax,rax
    jz 8f
    // Linux userland stack (bit 63 == 0): never write onto a user or Go
    // goroutine stack. Stage the 5-qword IRET frame on this CPU's private
    // 8 KiB entry stack (guaranteed free because IF=1 was set on entry) with
    // IF=0 until relocated onto the thread's exclusive 4 MiB kernel stack.
    sub rax,40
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
    lea rcx,[rip+aluminos_preempt_tail_linux_x86]
    mov [rdx],rcx
    and qword ptr [rdx+16],-513
    ret
8:  mov rax,[rdx+24]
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
    // The full interrupted frame above keeps the original privilege
    // level. The scheduler tail itself always runs on kernel selectors.
    test byte ptr [rdx+8],3
    jz 10f
    xor ecx,ecx
    mov cx,cs
    mov [rdx+8],rcx
    mov ecx,{kernel_data}
    mov ds,cx
    mov es,cx
    mov [rdx+32],rcx
10: lea rcx,[rip+aluminos_preempt_tail_x86]
    mov [rdx],rcx
    and qword ptr [rdx+16],-513
9:  ret
.size aluminos_preempt_redirect_x86,.-aluminos_preempt_redirect_x86

.type aluminos_preempt_tail_linux_x86,@function
aluminos_preempt_tail_linux_x86:
    // Entered with IF=0 on this CPU's private 8 KiB ENTRY_STACKS[cpu] - 40.
    // Save all 15 GPRs and full XSAVE/FXSAVE state before any Rust lookup.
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
    xor r14d,r14d
    mov r12,rsp
    mov ecx, dword ptr [rip + {xsave_size}]
    test ecx, ecx
    jnz 24f
    and rsp,-16
    sub rsp,512
    fxsave64 [rsp]
    mov r15d,512
    jmp 25f
24: and rsp,-64
    sub rsp,rcx
    xor eax,eax
    mov [rsp+512],rax
    mov [rsp+520],rax
    mov [rsp+528],rax
    mov [rsp+536],rax
    mov [rsp+544],rax
    mov [rsp+552],rax
    mov [rsp+560],rax
    mov [rsp+568],rax
    mov eax, dword ptr [rip + {xsave_lo}]
    mov edx, dword ptr [rip + {xsave_hi}]
    xsave64 [rsp]
    mov r15d, dword ptr [rip + {xsave_size}]
25: fninit
    ldmxcsr [rip+aluminos_preempt_mxcsr]
    cld
    mov rbx,rsp
    call aluminos_linux_read_fs
    mov rdi,rax
    mov rsi,[r12+144]
    mov rax,[rip+ALUMINOS_LINUX_KSTACK_LOOKUP+8]
    test rax,rax
    jz 26f
    call rax
    test rax,rax
    jnz 27f
26: // Not a Linux userland thread (e.g. browser thread or Linux thread already
    // on its 4 MiB kernel stack): relocate onto interrupted_rsp - 256 so
    // ENTRY_STACKS[cpu] is freed before enabling interrupts.
    mov rax,[r12+144]
    sub rax,256
27: // Relocate 160-byte (15 GPRs + 5-qword IRET) frame and XSAVE/FXSAVE state
    // onto target stack before enabling IF.
    sub rax,160
    and rax,-16
    mov r13,rax
    mov rdi,r13
    mov rsi,r12
    mov rcx,20
    cld
    rep movsq
    mov rdx,r13
    sub rdx,r15
    and rdx,-64
    mov rdi,rdx
    mov rsi,rbx
    mov rcx,r15
    shr rcx,3
    rep movsq
    mov r12,r13
    mov rsp,rdx
    jmp .Lpreempt_body
.size aluminos_preempt_tail_linux_x86,.-aluminos_preempt_tail_linux_x86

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
    xor r14d,r14d
    cmp qword ptr [rip+ALUMINOS_WIN64_GS_ACTIVE],0
    je 10f
    call aluminos_win64_read_teb
    mov r14,rax
    test rax,rax
    jz 10f
    mov rcx,[rsp+120]
    mov [rip + {last_win64_rip}],rcx
    call aluminos_win64_kernel_gs
10: mov r12,rsp
    mov ecx, dword ptr [rip + {xsave_size}]
    test ecx, ecx
    jnz 4f
    and rsp,-16
    sub rsp,512
    fxsave64 [rsp]
    jmp 5f
4:  and rsp, -64
    sub rsp, rcx
    xor eax, eax
    mov [rsp+512], rax
    mov [rsp+520], rax
    mov [rsp+528], rax
    mov [rsp+536], rax
    mov [rsp+544], rax
    mov [rsp+552], rax
    mov [rsp+560], rax
    mov [rsp+568], rax
    mov eax, dword ptr [rip + {xsave_lo}]
    mov edx, dword ptr [rip + {xsave_hi}]
    xsave64 [rsp]
5:  fninit
    ldmxcsr [rip+aluminos_preempt_mxcsr]
    cld
.Lpreempt_body:
    mov rdi,[r12+120]
    call {record_preempt_rip}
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
1:
.Lpreempt_restore:
    mov ecx, dword ptr [rip + {xsave_size}]
    test ecx, ecx
    jnz 6f
    fxrstor64 [rsp]
    jmp 7f
6:  mov eax, dword ptr [rip + {xsave_lo}]
    mov edx, dword ptr [rip + {xsave_hi}]
    xrstor64 [rsp]
7:  test r14,r14
    jz 11f
    mov rax,r14
    call aluminos_win64_write_gs
11: mov rsp,r12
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
"#,
    kernel_data = const super::super::faults::DATA,
    xsave_size = sym XSAVE_SIZE,
    xsave_lo = sym XSAVE_MASK_LO,
    xsave_hi = sym XSAVE_MASK_HI,
    last_win64_rip = sym LAST_WIN64_RIP,
    record_preempt_rip = sym record_preempt_rip,
);
