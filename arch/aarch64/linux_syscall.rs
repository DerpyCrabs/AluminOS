//! Linux AArch64 SVC and same-EL data aborts. AluminOS TLS stays in TPIDR_EL1.
use core::{
    arch::{asm, global_asm},
    mem::{offset_of, size_of},
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
};

const ENTRY_BYTES: usize = 128 * 1024;
#[repr(C, align(4096))]
struct EntryStacks([[u8; ENTRY_BYTES]; super::CPU_CAPACITY]);
static mut ENTRY_STACKS: EntryStacks = EntryStacks([[0; ENTRY_BYTES]; super::CPU_CAPACITY]);

pub(super) fn entry_top(cpu: usize) -> usize {
    assert!(cpu < super::CPU_CAPACITY);
    core::ptr::addr_of_mut!(ENTRY_STACKS) as usize + (cpu + 1) * ENTRY_BYTES
}

pub(super) static ALUMINOS_LINUX_SYSCALL_HANDLER: AtomicUsize = AtomicUsize::new(0);
pub(super) static ALUMINOS_LINUX_PF_HANDLER: AtomicUsize = AtomicUsize::new(0);
static ALUMINOS_LINUX_KSTACK_LOOKUP: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

#[repr(align(64))]
struct FastSyscallCache {
    fs_base: AtomicU64,
    stack_lo: AtomicU64,
    stack_hi: AtomicU64,
    kstack_top: AtomicU64,
    pid: AtomicU64,
    tid: AtomicU64,
}

static FAST_CACHE: [FastSyscallCache; super::CPU_CAPACITY] = [const {
    FastSyscallCache {
        fs_base: AtomicU64::new(0),
        stack_lo: AtomicU64::new(0),
        stack_hi: AtomicU64::new(0),
        kstack_top: AtomicU64::new(0),
        pid: AtomicU64::new(0),
        tid: AtomicU64::new(0),
    }
}; super::CPU_CAPACITY];

pub fn update_fast_cache(
    cpu: usize,
    fs_base: u64,
    stack_lo: u64,
    stack_hi: u64,
    kstack_top: u64,
    pid: i32,
    tid: i32,
) {
    if fs_base == 0 || stack_lo == 0 || stack_hi <= stack_lo || kstack_top == 0 {
        return;
    }
    // Only the owning CPU writes payload fields. A migration between finding
    // the slot and masking IRQs must never publish to the old CPU.
    super::runtime::with_local_interrupts_masked(|| {
        if super::runtime::current_cpu_index() != Some(cpu) {
            return;
        }
        let c = &FAST_CACHE[cpu];
        c.fs_base.store(0, Ordering::Release);
        c.stack_lo.store(stack_lo, Ordering::Relaxed);
        c.stack_hi.store(stack_hi, Ordering::Relaxed);
        c.kstack_top.store(kstack_top, Ordering::Relaxed);
        c.pid.store(pid as u64, Ordering::Relaxed);
        c.tid.store(tid as u64, Ordering::Relaxed);
        c.fs_base.store(fs_base, Ordering::Release);
    });
}

pub fn invalidate_fast_cache(fs_base: u64, stack_lo: u64) {
    for c in &FAST_CACHE {
        let fs = c.fs_base.load(Ordering::Acquire);
        if fs != 0
            && (fs == fs_base || (stack_lo != 0 && c.stack_lo.load(Ordering::Relaxed) == stack_lo))
        {
            c.fs_base.store(0, Ordering::Release);
        }
    }
}

pub fn clear_fast_cache() {
    for c in &FAST_CACHE {
        c.fs_base.store(0, Ordering::Release);
    }
}

// AAPCS64 returns the pair in x0 and x1. A zero stack is a miss. A positive
// identity satisfies getpid/gettid without entering the scheduler.
#[repr(C)]
struct Cached {
    stack: u64,
    identity: u64,
}

extern "C" fn cached(cpu: usize, fs: u64, sp: u64, nr: u64) -> Cached {
    let c = &FAST_CACHE[cpu];
    if fs == 0
        || fs != c.fs_base.load(Ordering::Acquire)
        || sp < c.stack_lo.load(Ordering::Relaxed)
        || sp > c.stack_hi.load(Ordering::Relaxed)
    {
        return Cached {
            stack: 0,
            identity: 0,
        };
    }
    Cached {
        stack: c.kstack_top.load(Ordering::Relaxed),
        identity: match nr {
            172 => c.pid.load(Ordering::Relaxed),
            178 => c.tid.load(Ordering::Relaxed),
            _ => 0,
        },
    }
}

// The first 400 bytes retain the shared field layout. The remaining bytes
// complete the vector bank and integer state for clone and exception return.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
pub struct LinuxSyscallFrame {
    pub rax: u64, // x8
    pub rdi: u64, // x0
    pub rsi: u64, // x1
    pub rdx: u64, // x2
    pub r10: u64, // x3
    pub r8: u64,  // x4
    pub r9: u64,  // x5
    pub rcx: u64, // ELR_EL1
    pub r11: u64, // SPSR_EL1
    pub rsp: u64,
    pub rbp: u64,   // x29
    pub rbx: u64,   // x19
    pub r12: u64,   // x20
    pub r13: u64,   // x21
    pub r14: u64,   // x22
    pub r15: u64,   // x23
    pub mxcsr: u32, // FPCR
    pub _pad: u32,
    pub _pad2: u64, // FPSR
    pub xmm: [[u64; 2]; 16],
    pub q16_31: [[u64; 2]; 16],
    pub x6_7: [u64; 2],
    pub x9_18: [u64; 10],
    pub x24_28: [u64; 5],
    pub x30: u64,
}

const _: () = {
    assert!(size_of::<LinuxSyscallFrame>() == 800);
    assert!(offset_of!(LinuxSyscallFrame, rcx) == 56);
    assert!(offset_of!(LinuxSyscallFrame, r11) == 64);
    assert!(offset_of!(LinuxSyscallFrame, rsp) == 72);
    assert!(offset_of!(LinuxSyscallFrame, rbp) == 80);
    assert!(offset_of!(LinuxSyscallFrame, mxcsr) == 128);
    assert!(offset_of!(LinuxSyscallFrame, xmm) == 144);
    assert!(offset_of!(LinuxSyscallFrame, q16_31) == 400);
    assert!(offset_of!(LinuxSyscallFrame, x6_7) == 656);
    assert!(offset_of!(LinuxSyscallFrame, x9_18) == 672);
    assert!(offset_of!(LinuxSyscallFrame, x24_28) == 752);
    assert!(offset_of!(LinuxSyscallFrame, x30) == 792);
};

pub fn is_supported() -> bool {
    true
}

pub fn install_handlers(
    dispatch: extern "C" fn(&mut LinuxSyscallFrame) -> i64,
    lookup_kstack: extern "C" fn(u64, u64) -> u64,
    lookup_preempt_kstack: extern "C" fn(u64, u64) -> u64,
) {
    ALUMINOS_LINUX_KSTACK_LOOKUP[0].store(lookup_kstack as usize, Ordering::Release);
    ALUMINOS_LINUX_KSTACK_LOOKUP[1].store(lookup_preempt_kstack as usize, Ordering::Release);
    ALUMINOS_LINUX_SYSCALL_HANDLER.store(dispatch as usize, Ordering::Release);
}

pub fn clear_handlers() {
    ALUMINOS_LINUX_SYSCALL_HANDLER.store(0, Ordering::Release);
    ALUMINOS_LINUX_KSTACK_LOOKUP[1].store(0, Ordering::Release);
    ALUMINOS_LINUX_KSTACK_LOOKUP[0].store(0, Ordering::Release);
    clear_fast_cache();
}

pub fn install_pf_handler(handler: extern "C" fn(u64, u64, u64, u64, u64, u64) -> u64) {
    ALUMINOS_LINUX_PF_HANDLER.store(handler as usize, Ordering::Release);
}

pub fn clear_pf_handler() {
    ALUMINOS_LINUX_PF_HANDLER.store(0, Ordering::Release);
}

pub fn read_fs_base() -> u64 {
    let value;
    // SAFETY: Linux TLS is independent of the kernel thread pointer.
    unsafe { asm!("mrs {}, tpidr_el0", out(reg) value, options(nostack, preserves_flags)) }
    value
}

pub fn write_fs_base(val: u64) {
    // SAFETY: only changes the current thread's Linux TLS register.
    unsafe { asm!("msr tpidr_el0, {}", "isb", in(reg) val, options(nostack, preserves_flags)) }
}

/// # Safety
/// The ELF entry and aligned stack are live and the slot belongs to this thread.
pub unsafe fn enter_entry(
    entry: u64,
    user_sp: u64,
    fs_base: u64,
    enter_rsp_slot: &AtomicU64,
) -> i32 {
    unsafe { aluminos_linux_enter(entry, user_sp, fs_base, enter_rsp_slot.as_ptr()) }
}

/// # Safety
/// The saved PC, PSTATE and stack describe a runnable EL1 child on this thread.
pub unsafe fn enter_clone_child(
    frame: &LinuxSyscallFrame,
    fs_base: u64,
    enter_rsp_slot: &AtomicU64,
) -> i32 {
    unsafe { aluminos_linux_enter_clone(frame, fs_base, enter_rsp_slot.as_ptr()) }
}

/// # Safety
/// The live entry record must belong to this thread. Release all guards first.
pub unsafe fn exit_thread(exit_code: i32, enter_rsp: u64) -> ! {
    unsafe { aluminos_linux_exit(exit_code, enter_rsp) }
}

unsafe extern "C" {
    fn aluminos_linux_enter(entry: u64, sp: u64, tls: u64, slot: *mut u64) -> i32;
    fn aluminos_linux_enter_clone(frame: *const LinuxSyscallFrame, tls: u64, slot: *mut u64)
    -> i32;
    fn aluminos_linux_exit(code: i32, saved_sp: u64) -> !;
}

global_asm!(
    r#"
.text
// x0 holds the acquired callback. The vector saved x0,x1 on SP_EL1.
// Keep the original exception SP, FAR and syndrome above the 800-byte frame.
.global aluminos_linux_svc_entry
.global aluminos_linux_pf_entry
aluminos_linux_svc_entry:
aluminos_linux_pf_entry:
    mrs x1,tpidrro_el0
    add x1,x1,#192
    ldar x1,[x1]
    // A nested exception on this stack must never overwrite the live frame.
    cmp sp,x1
    b.hs 1f
    sub x1,x1,#{entry_bytes}
    cmp sp,x1
    b.lo 2f
    ldp x0,x1,[sp],#16
    b aluminos_irq_fatal
2:  add x1,x1,#{entry_bytes}
1:  sub x1,x1,#832
    stp x2,x3,[x1,#24]
    mov x3,sp
    mov sp,x1
    add x2,sp,#800
    add x1,x3,#16
    stp x0,x1,[x2]
    ldp x0,x1,[x3]
    stp x8,x0,[sp]
    str x1,[sp,#16]
    stp x4,x5,[sp,#40]
    mrs x0,far_el1
    mrs x1,esr_el1
    stp x0,x1,[x2,#16]
    mrs x0,elr_el1
    mrs x1,spsr_el1
    str x0,[sp,#56]
    add x3,x3,#16
    tbnz x1,#0,3f
    mrs x3,sp_el0
3:  stp x1,x3,[sp,#64]
    stp x29,x19,[sp,#80]
    stp x20,x21,[sp,#96]
    stp x22,x23,[sp,#112]
    mrs x0,fpcr
    mrs x1,fpsr
    stp x0,x1,[sp,#128]
    msr fpcr,xzr
    msr fpsr,xzr
    add x0,sp,#656
    stp x6,x7,[x0]
    stp x9,x10,[x0,#16]
    stp x11,x12,[x0,#32]
    stp x13,x14,[x0,#48]
    stp x15,x16,[x0,#64]
    stp x17,x18,[x0,#80]
    stp x24,x25,[x0,#96]
    stp x26,x27,[x0,#112]
    stp x28,x30,[x0,#128]
    stp q0,q1,[sp,#144]
    stp q2,q3,[sp,#176]
    stp q4,q5,[sp,#208]
    stp q6,q7,[sp,#240]
    stp q8,q9,[sp,#272]
    stp q10,q11,[sp,#304]
    stp q12,q13,[sp,#336]
    stp q14,q15,[sp,#368]
    stp q16,q17,[sp,#400]
    stp q18,q19,[sp,#432]
    stp q20,q21,[sp,#464]
    stp q22,q23,[sp,#496]
    stp q24,q25,[sp,#528]
    stp q26,q27,[sp,#560]
    stp q28,q29,[sp,#592]
    stp q30,q31,[sp,#624]
    mov x19,sp
    mov x20,x2
    ldp x21,x22,[x20]
    ldp x0,x1,[x20,#16]
    ubfx x2,x1,#26,#6
    cmp x2,#0x25
    b.eq .Ldata_abort

    // The aligned stack array maps each entry frame to its admitted CPU.
    adrp x0,{stacks}
    add x0,x0,:lo12:{stacks}
    sub x0,x19,x0
    lsr x0,x0,#{entry_shift}
    mrs x1,tpidr_el0
    ldr x2,[x19,#72]
    ldr x3,[x19]
    bl {cached}
    cbnz x1,.Lidentity
    cbnz x0,.Ldispatch
    adrp x2,{lookup}
    add x2,x2,:lo12:{lookup}
    ldar x2,[x2]
    cbz x2,.Ldecline
    mrs x0,tpidr_el0
    ldr x1,[x19,#72]
    blr x2
    cbz x0,.Ldecline

.Ldispatch:
    and x0,x0,#-16
    sub x0,x0,#800
    mov x1,x19
    mov x2,x0
    mov x3,#25
4:  ldp q0,q1,[x1],#32
    stp q0,q1,[x2],#32
    subs x3,x3,#1
    b.ne 4b
    // Release SP_EL1 before enabling IRQs. Dispatch runs in the foreground
    // bank, just like any other task which can block, migrate or be preempted.
    ldr x1,[x19,#64]
    mov sp,x22
    tbnz x1,#0,5f
    msr spsel,#0
5:  mov sp,x0
    msr daifclr,#2
    blr x21
    msr daifset,#2
    mov x16,sp
    b .Lthread_return

.Lidentity:
    mov x0,x1
    mov sp,x22
    mov x16,x19
    ldr x2,[x16,#64]
    b .Lresume

.Ldata_abort:
    // FAR, WnR, PC, interrupted SP, Linux TLS, saved PSTATE.
    ubfx x1,x1,#6,#1
    ldr x2,[x19,#56]
    ldr x3,[x19,#72]
    mrs x4,tpidr_el0
    ldr x5,[x19,#64]
    blr x21
    msr daifset,#15
    cbnz x0,.Lfault_result
.Ldecline:
    mov x0,xzr
    ldp x1,x2,[x20,#16]
    msr far_el1,x1
    msr esr_el1,x2
.Lfault_result:
    // Keep Z set only for a declined exception, through the common restore.
    cmp x0,#0
    mov sp,x22
    mov x16,x19
    ldr x0,[x16,#8]
    ldr x2,[x16,#64]
    b .Lrestore_state

.Lthread_return:
    // A task can move between EL1t and EL1h CPUs while in the dispatcher.
    mrs x1,spsel
    ldp x2,x3,[x16,#64]
    bfi x2,x1,#0,#1
    mov sp,x3
.Lresume:
    // The non-null frame address clears Z for syscall and clone returns.
    cmp x16,#0
.Lrestore_state:
    ldr x1,[x16,#56]
    msr elr_el1,x1
    msr spsr_el1,x2
    ldp x1,x2,[x16,#128]
    msr fpcr,x1
    msr fpsr,x2
    ldp q0,q1,[x16,#144]
    ldp q2,q3,[x16,#176]
    ldp q4,q5,[x16,#208]
    ldp q6,q7,[x16,#240]
    ldp q8,q9,[x16,#272]
    ldp q10,q11,[x16,#304]
    ldp q12,q13,[x16,#336]
    ldp q14,q15,[x16,#368]
    ldp q16,q17,[x16,#400]
    ldp q18,q19,[x16,#432]
    ldp q20,q21,[x16,#464]
    ldp q22,q23,[x16,#496]
    ldp q24,q25,[x16,#528]
    ldp q26,q27,[x16,#560]
    ldp q28,q29,[x16,#592]
    ldp q30,q31,[x16,#624]
    ldp x29,x19,[x16,#80]
    ldp x20,x21,[x16,#96]
    ldp x22,x23,[x16,#112]
    ldr x8,[x16]
    ldp x4,x5,[x16,#40]
    add x1,x16,#656
    ldp x6,x7,[x1]
    ldp x9,x10,[x1,#16]
    ldp x11,x12,[x1,#32]
    ldp x13,x14,[x1,#48]
    ldp x17,x18,[x1,#80]
    ldp x24,x25,[x1,#96]
    ldp x26,x27,[x1,#112]
    ldp x28,x30,[x1,#128]
    ldp x2,x3,[x16,#24]
    ldr x1,[x16,#16]
    add x16,x16,#720
    ldp x15,x16,[x16]
    b.ne 6f
    b aluminos_irq_fatal
6:  eret

.macro linux_save_kernel slot,tls
    mrs x9,daif
    msr daifset,#15
    sub sp,sp,#192
    stp x19,x20,[sp]
    stp x21,x22,[sp,#16]
    stp x23,x24,[sp,#32]
    stp x25,x26,[sp,#48]
    stp x27,x28,[sp,#64]
    stp x29,x30,[sp,#80]
    stp d8,d9,[sp,#96]
    stp d10,d11,[sp,#112]
    stp d12,d13,[sp,#128]
    stp d14,d15,[sp,#144]
    mrs x10,fpcr
    mrs x11,fpsr
    stp x10,x11,[sp,#160]
    mrs x10,tpidr_el0
    stp x9,x10,[sp,#176]
    mov x10,sp
    stlr x10,[\slot]
    msr tpidr_el0,\tls
    isb
.endm

.global aluminos_linux_enter
aluminos_linux_enter:
    linux_save_kernel x3,x2
    msr fpcr,xzr
    msr fpsr,xzr
    msr elr_el1,x0
    mrs x10,spsel
    bic x9,x9,#128
    orr x9,x9,#4
    orr x9,x9,x10
    msr spsr_el1,x9
    mov sp,x1
    mov x0,xzr
    mov x1,xzr
    mov x2,xzr
    mov x3,xzr
    mov x4,xzr
    mov x5,xzr
    mov x6,xzr
    mov x7,xzr
    mov x8,xzr
    mov x29,xzr
    mov x30,xzr
    eret

.global aluminos_linux_enter_clone
aluminos_linux_enter_clone:
    linux_save_kernel x2,x1
    mov x16,x0
    mov x0,xzr
    b .Lthread_return

.global aluminos_linux_exit
aluminos_linux_exit:
    msr daifset,#15
    mov sp,x1
    ldp x9,x10,[sp,#176]
    msr tpidr_el0,x10
    isb
    ldp x10,x11,[sp,#160]
    msr fpcr,x10
    msr fpsr,x11
    ldp d8,d9,[sp,#96]
    ldp d10,d11,[sp,#112]
    ldp d12,d13,[sp,#128]
    ldp d14,d15,[sp,#144]
    ldp x19,x20,[sp]
    ldp x21,x22,[sp,#16]
    ldp x23,x24,[sp,#32]
    ldp x25,x26,[sp,#48]
    ldp x27,x28,[sp,#64]
    ldp x29,x30,[sp,#80]
    add sp,sp,#192
    msr daif,x9
    ret
"#,
    stacks = sym ENTRY_STACKS,
    entry_bytes = const ENTRY_BYTES,
    entry_shift = const ENTRY_BYTES.trailing_zeros(),
    cached = sym cached,
    lookup = sym ALUMINOS_LINUX_KSTACK_LOOKUP,
);
