//! CPL0 x86_64 IA32_LSTAR SYSCALL trampoline and Linux ELF64 thread entry/exit.
//!
//! Linux x86_64 user binaries execute in AluminOS's single CPL0 address space
//! using FS_BASE for Linux TLS while GS_BASE remains AluminOS's per-CPU `Cpu`.
//! SYSCALL enters `aluminos_linux_syscall_entry` with IF=0, switches onto the
//! thread's exclusive AluminOS kernel PageStack (preserving 100% of the Linux
//! stack and 128-byte red zone), saves all GPRs + MXCSR + XMM0..15, re-enables
//! interrupts, invokes the Rust handler, and returns in CPL0 via `popfq` +
//! `mov rsp, saved_rsp` + `jmp rcx` (never SYSRET, which would drop to CPL3).

use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const ENTRY_STACK_BYTES: usize = 8192;
#[repr(C, align(4096))]
struct EntryStacks([[u8; ENTRY_STACK_BYTES]; super::CPU_CAPACITY]);
static mut ENTRY_STACKS: EntryStacks = EntryStacks([[0u8; ENTRY_STACK_BYTES]; super::CPU_CAPACITY]);

#[repr(C, align(64))]
struct FastSyscallCache {
    fs_base: AtomicU64,    // +0
    stack_lo: AtomicU64,   // +8
    stack_hi: AtomicU64,   // +16
    kstack_top: AtomicU64, // +24
    pid: AtomicU64,        // +32
    tid: AtomicU64,        // +40
    _pad: [u64; 2],        // +48..64
}

impl FastSyscallCache {
    const fn empty() -> Self {
        Self {
            fs_base: AtomicU64::new(0),
            stack_lo: AtomicU64::new(0),
            stack_hi: AtomicU64::new(0),
            kstack_top: AtomicU64::new(0),
            pid: AtomicU64::new(0),
            tid: AtomicU64::new(0),
            _pad: [0; 2],
        }
    }
}

const _: () = {
    assert!(core::mem::size_of::<FastSyscallCache>() == 64);
    assert!(core::mem::offset_of!(FastSyscallCache, fs_base) == 0);
    assert!(core::mem::offset_of!(FastSyscallCache, stack_lo) == 8);
    assert!(core::mem::offset_of!(FastSyscallCache, stack_hi) == 16);
    assert!(core::mem::offset_of!(FastSyscallCache, kstack_top) == 24);
    assert!(core::mem::offset_of!(FastSyscallCache, pid) == 32);
    assert!(core::mem::offset_of!(FastSyscallCache, tid) == 40);
};

static ALUMINOS_LINUX_FAST_CACHE: [FastSyscallCache; super::CPU_CAPACITY] =
    [const { FastSyscallCache::empty() }; super::CPU_CAPACITY];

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
    if let Some(c) = ALUMINOS_LINUX_FAST_CACHE.get(cpu) {
        c.fs_base.store(0, Ordering::Release);
        c.stack_lo.store(stack_lo, Ordering::Relaxed);
        c.stack_hi.store(stack_hi, Ordering::Relaxed);
        c.kstack_top.store(kstack_top, Ordering::Relaxed);
        c.pid.store(pid as i64 as u64, Ordering::Relaxed);
        c.tid.store(tid as i64 as u64, Ordering::Relaxed);
        c.fs_base.store(fs_base, Ordering::Release);
    }
}

pub fn invalidate_fast_cache(fs_base: u64, stack_lo: u64) {
    for c in &ALUMINOS_LINUX_FAST_CACHE {
        let cur_fs = c.fs_base.load(Ordering::Acquire);
        if cur_fs != 0 && (cur_fs == fs_base || (stack_lo != 0 && c.stack_lo.load(Ordering::Relaxed) == stack_lo)) {
            c.fs_base.store(0, Ordering::Release);
        }
    }
}

pub fn clear_fast_cache() {
    for c in &ALUMINOS_LINUX_FAST_CACHE {
        c.fs_base.store(0, Ordering::Release);
    }
}

#[unsafe(no_mangle)]
static ALUMINOS_LINUX_SYSCALL_HANDLER: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static ALUMINOS_LINUX_PF_HANDLER: AtomicUsize = AtomicUsize::new(0);
// [0] = syscall kstack lookup, [1] = preempt kstack lookup (+8 bytes)
#[unsafe(no_mangle)]
static ALUMINOS_LINUX_KSTACK_LOOKUP: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct LinuxSyscallFrame {
    pub rax: u64,   // 0
    pub rdi: u64,   // 8
    pub rsi: u64,   // 16
    pub rdx: u64,   // 24
    pub r10: u64,   // 32
    pub r8: u64,    // 40
    pub r9: u64,    // 48
    pub rcx: u64,   // 56 (return RIP)
    pub r11: u64,   // 64 (saved RFLAGS)
    pub rsp: u64,   // 72 (Linux user RSP)
    pub rbp: u64,   // 80
    pub rbx: u64,   // 88
    pub r12: u64,   // 96
    pub r13: u64,   // 104
    pub r14: u64,   // 112
    pub r15: u64,   // 120
    pub mxcsr: u32, // 128
    pub _pad: u32,  // 132
    pub _pad2: u64, // 136
    pub xmm: [[u64; 2]; 16], // 144..400
}

const _: () = {
    assert!(core::mem::size_of::<LinuxSyscallFrame>() == 400);
    assert!(core::mem::offset_of!(LinuxSyscallFrame, rcx) == 56);
    assert!(core::mem::offset_of!(LinuxSyscallFrame, r11) == 64);
    assert!(core::mem::offset_of!(LinuxSyscallFrame, rsp) == 72);
    assert!(core::mem::offset_of!(LinuxSyscallFrame, mxcsr) == 128);
    assert!(core::mem::offset_of!(LinuxSyscallFrame, xmm) == 144);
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
    clear_fast_cache();
    ALUMINOS_LINUX_SYSCALL_HANDLER.store(0, Ordering::Release);
    ALUMINOS_LINUX_KSTACK_LOOKUP[1].store(0, Ordering::Release);
    ALUMINOS_LINUX_KSTACK_LOOKUP[0].store(0, Ordering::Release);
}

pub fn install_pf_handler(
    handler: extern "C" fn(u64, u64, u64, u64, u64, u64) -> u64,
) {
    ALUMINOS_LINUX_PF_HANDLER.store(handler as usize, Ordering::Release);
}

pub fn clear_pf_handler() {
    ALUMINOS_LINUX_PF_HANDLER.store(0, Ordering::Release);
}

/// Configure IA32_EFER.SCE, IA32_STAR, IA32_LSTAR and IA32_FMASK on `cpu`
/// and return the top of this CPU's private 4 KiB syscall entry stack.
///
/// # Safety
/// Must be called once per admitted CPU in CPL0 with IF=0 after final GDT/IDT install.
#[cfg(not(test))]
pub(super) unsafe fn init_cpu(cpu: usize, cs: u16) -> u64 {
    let efer = unsafe { super::interrupt::read_msr(0xC000_0080) };
    unsafe {
        super::interrupt::write_msr(0xC000_0080, efer | 1); // EFER.SCE = 1
        // STAR[47:32] = CPL0 CS; hardware loads SS = CS + 8 (valid DATA_DESCRIPTOR in GDT).
        super::interrupt::write_msr(0xC000_0081, u64::from(cs) << 32);
        super::interrupt::write_msr(
            0xC000_0082,
            aluminos_linux_syscall_entry as *const () as usize as u64,
        );
        // Clear TF (0x100), IF (0x200), DF (0x400), NT (0x4000) on SYSCALL entry.
        super::interrupt::write_msr(0xC000_0084, 0x4700);
    }
    let base = core::ptr::addr_of_mut!(ENTRY_STACKS) as usize;
    (base + (cpu + 1) * ENTRY_STACK_BYTES) as u64
}

#[cfg(test)]
pub(super) unsafe fn init_cpu(_cpu: usize, _cs: u16) -> u64 {
    0
}

pub fn read_fs_base() -> u64 {
    unsafe { aluminos_linux_read_fs() }
}

pub fn write_fs_base(val: u64) {
    unsafe { aluminos_linux_write_fs(val) }
}

/// Enter a Linux ELF64 `_start` entry point on `user_sp`, recording the kernel
/// unwind RSP into `enter_rsp_slot` before switching stacks. Returns the exit
/// code passed to `exit_thread`.
///
/// # Safety
/// `entry` and `user_sp` must be valid mapped addresses in the active address space.
pub unsafe fn enter_entry(
    entry: u64,
    user_sp: u64,
    fs_base: u64,
    enter_rsp_slot: &core::sync::atomic::AtomicU64,
) -> i32 {
    unsafe { aluminos_linux_enter(entry, user_sp, fs_base, enter_rsp_slot.as_ptr()) }
}

/// Enter a cloned Linux thread by resuming from `frame` with `fs_base`.
///
/// # Safety
/// `frame.rcx` and `frame.rsp` must be valid mapped addresses.
pub unsafe fn enter_clone_child(
    frame: &LinuxSyscallFrame,
    fs_base: u64,
    enter_rsp_slot: &core::sync::atomic::AtomicU64,
) -> i32 {
    unsafe {
        aluminos_linux_enter_clone(
            frame as *const LinuxSyscallFrame,
            fs_base,
            enter_rsp_slot.as_ptr(),
        )
    }
}

/// Unwind the current Linux thread back to its `enter_entry` / `enter_clone_child` caller.
///
/// # Safety
/// `enter_rsp` must be the exact value previously recorded by `enter_entry` or `enter_clone_child`
/// on the currently executing AluminOS kernel thread.
pub unsafe fn exit_thread(exit_code: i32, enter_rsp: u64) -> ! {
    unsafe { aluminos_linux_exit(exit_code, enter_rsp) }
}

#[cfg(not(test))]
core::arch::global_asm!(
    r#"
.text
.global aluminos_linux_read_fs
aluminos_linux_read_fs:
    cmp byte ptr [rip+{fast_base}], 0
    je 2f
    rdfsbase rax
    ret
2:  mov ecx, 0xc0000100
    rdmsr
    shl rdx, 32
    or rax, rdx
    ret

.global aluminos_linux_write_fs
aluminos_linux_write_fs:
    cmp byte ptr [rip+{fast_base}], 0
    je 2f
    wrfsbase rdi
    ret
2:  mov eax, edi
    mov rdx, rdi
    shr rdx, 32
    mov ecx, 0xc0000100
    wrmsr
    ret

.global aluminos_linux_syscall_entry
aluminos_linux_syscall_entry:
    // Entered in CPL0 with IF=0, DF=0 (IA32_FMASK=0x4700).
    // GS_BASE = &CPUS[cpu]: offset 104 = linux_scratch_rsp, offset 712 = linux_entry_sp.
    mov gs:[104], rsp
    mov rsp, gs:[712]
    // Stage 4 fast path: check per-CPU FastSyscallCache before saving XMM or touching kstack lookup.
    cmp byte ptr [rip+{fast_base}], 0
    je .Lslow_entry
    push r11
    push r10
    push rdx
    lea r11, [rip + {entry_stacks}]
    mov r10, gs:[712]
    sub r10, r11
    sub r10, 8192
    shr r10, 7              // (cpu * 8192) >> 7 == cpu * 64 == sizeof(FastSyscallCache)
    lea r11, [rip + {fast_cache}]
    add r10, r11
    rdfsbase rdx
    test rdx, rdx
    jz .Lslow_pop
    cmp rdx, [r10 + 0]      // fs_base match?
    jne .Lslow_pop
    mov r11, gs:[104]       // user_rsp
    cmp r11, [r10 + 8]      // >= stack_lo?
    jb .Lslow_pop
    cmp r11, [r10 + 16]     // <= stack_hi?
    ja .Lslow_pop
    cmp rax, 39             // SYS_GETPID
    je .Lfast_getpid
    cmp rax, 186            // SYS_GETTID
    je .Lfast_gettid
    mov r11, [r10 + 24]     // kstack_top
    test r11, r11
    jz .Lslow_pop
    sub r11, 400
    and r11, -16
    pop rdx
    pop r10
    mov [r11 + 0], rax
    mov eax, 488
    mov ss, ax
    pop rax                 // original r11 (saved RFLAGS)
    mov [r11 + 64], rax
    mov rsp, r11            // build LinuxSyscallFrame ONCE directly on exclusive kstack (0 rep movsq!)
    mov [rsp + 8], rdi
    mov [rsp + 16], rsi
    mov [rsp + 24], rdx
    mov [rsp + 32], r10
    mov [rsp + 40], r8
    mov [rsp + 48], r9
    mov [rsp + 56], rcx
    mov rax, gs:[104]
    mov [rsp + 72], rax
    mov [rsp + 80], rbp
    mov [rsp + 88], rbx
    mov [rsp + 96], r12
    mov [rsp + 104], r13
    mov [rsp + 112], r14
    mov [rsp + 120], r15
    stmxcsr [rsp + 128]
    movaps [rsp + 144], xmm0
    movaps [rsp + 160], xmm1
    movaps [rsp + 176], xmm2
    movaps [rsp + 192], xmm3
    movaps [rsp + 208], xmm4
    movaps [rsp + 224], xmm5
    movaps [rsp + 240], xmm6
    movaps [rsp + 256], xmm7
    movaps [rsp + 272], xmm8
    movaps [rsp + 288], xmm9
    movaps [rsp + 304], xmm10
    movaps [rsp + 320], xmm11
    movaps [rsp + 336], xmm12
    movaps [rsp + 352], xmm13
    movaps [rsp + 368], xmm14
    movaps [rsp + 384], xmm15
    ldmxcsr [rip + aluminos_linux_default_mxcsr]
    jmp .Ldispatch_on_kstack

.Lfast_getpid:
    mov rax, [r10 + 32]
    jmp .Lfast_leaf_ret
.Lfast_gettid:
    mov rax, [r10 + 40]
.Lfast_leaf_ret:
    // SYSCALL loaded SS = STAR[47:32] + 8 (0x30); restore kernel DATA (488 = 0x1e8)
    // so subsequent interrupts / #PF MappingGuard::enter() always observe SS == DATA.
    mov r10d, 488
    mov ss, r10w
    pop rdx
    pop r10
    pop r11
    mov rsp, gs:[104]
    test r11, 0x200
    jz 9f
    sti
9:  jmp rcx

.Lslow_pop:
    pop rdx
    pop r10
    pop r11
.Lslow_entry:
    // Build a 400-byte LinuxSyscallFrame on this CPU's private 8 KiB entry stack.
    sub rsp, 400
    mov [rsp + 0], rax
    // Restore kernel DATA selector (61*8 = 488) into SS so faults::verify_current() passes during syscalls.
    mov eax, 488
    mov ss, ax
    mov [rsp + 8], rdi
    mov [rsp + 16], rsi
    mov [rsp + 24], rdx
    mov [rsp + 32], r10
    mov [rsp + 40], r8
    mov [rsp + 48], r9
    mov [rsp + 56], rcx
    mov [rsp + 64], r11
    mov rax, gs:[104]
    mov [rsp + 72], rax
    mov [rsp + 80], rbp
    mov [rsp + 88], rbx
    mov [rsp + 96], r12
    mov [rsp + 104], r13
    mov [rsp + 112], r14
    mov [rsp + 120], r15
    stmxcsr [rsp + 128]
    movaps [rsp + 144], xmm0
    movaps [rsp + 160], xmm1
    movaps [rsp + 176], xmm2
    movaps [rsp + 192], xmm3
    movaps [rsp + 208], xmm4
    movaps [rsp + 224], xmm5
    movaps [rsp + 240], xmm6
    movaps [rsp + 256], xmm7
    movaps [rsp + 272], xmm8
    movaps [rsp + 288], xmm9
    movaps [rsp + 304], xmm10
    movaps [rsp + 320], xmm11
    movaps [rsp + 336], xmm12
    movaps [rsp + 352], xmm13
    movaps [rsp + 368], xmm14
    movaps [rsp + 384], xmm15
    ldmxcsr [rip + aluminos_linux_default_mxcsr]

    // Look up this thread's exclusive 64 KiB kernel PageStack (still IF=0).
    mov r12, rsp            // r12 = source frame on per-CPU entry stack
    call aluminos_linux_read_fs
    mov rdi, rax            // arg0 = fs_base
    mov rsi, [r12 + 72]     // arg1 = user_rsp
    mov rax, [rip + ALUMINOS_LINUX_KSTACK_LOOKUP]
    test rax, rax
    jz .Lfallback_kstack
    call rax                // returns kstack_top (16-byte aligned) or 0
    test rax, rax
    jnz .Lhave_kstack
.Lfallback_kstack:
    mov rax, [r12 + 72]
    sub rax, 128
    and rax, -16
.Lhave_kstack:
    sub rax, 400
    and rax, -16
    // Copy 400-byte frame (50 qwords) from entry stack to thread's exclusive kstack.
    mov rdi, rax
    mov rsi, r12
    mov rcx, 50
    cld
    rep movsq
    // Switch RSP onto thread's exclusive kstack; entry stack is now completely free!
    mov rsp, rax
.Ldispatch_on_kstack:
    // Restore interrupts if caller had IF=1.
    test qword ptr [rsp + 64], 0x200
    jz .Lskip_sti
    sti
.Lskip_sti:
    mov rdi, rsp
    mov rax, [rip + ALUMINOS_LINUX_SYSCALL_HANDLER]
    test rax, rax
    jz .Lno_handler
    call rax
    mov [rsp + 0], rax
    jmp aluminos_linux_return_from_frame
.Lno_handler:
    mov qword ptr [rsp + 0], -38 // -ENOSYS

.global aluminos_linux_return_from_frame
aluminos_linux_return_from_frame:
    ldmxcsr [rsp + 128]
    movaps xmm0,  [rsp + 144]
    movaps xmm1,  [rsp + 160]
    movaps xmm2,  [rsp + 176]
    movaps xmm3,  [rsp + 192]
    movaps xmm4,  [rsp + 208]
    movaps xmm5,  [rsp + 224]
    movaps xmm6,  [rsp + 240]
    movaps xmm7,  [rsp + 256]
    movaps xmm8,  [rsp + 272]
    movaps xmm9,  [rsp + 288]
    movaps xmm10, [rsp + 304]
    movaps xmm11, [rsp + 320]
    movaps xmm12, [rsp + 336]
    movaps xmm13, [rsp + 352]
    movaps xmm14, [rsp + 368]
    movaps xmm15, [rsp + 384]
    mov rax, [rsp + 0]
    mov rdi, [rsp + 8]
    mov rsi, [rsp + 16]
    mov rdx, [rsp + 24]
    mov r10, [rsp + 32]
    mov r8,  [rsp + 40]
    mov r9,  [rsp + 48]
    mov rcx, [rsp + 56]
    mov r11, [rsp + 64]
    mov rbp, [rsp + 80]
    mov rbx, [rsp + 88]
    mov r12, [rsp + 96]
    mov r13, [rsp + 104]
    mov r14, [rsp + 112]
    mov r15, [rsp + 120]
    push r11
    popfq
    mov rsp, [rsp + 72]
    jmp rcx

// extern "C" fn aluminos_linux_enter(entry: u64, user_sp: u64, fs_base: u64, enter_rsp_out: *mut u64) -> i32
.global aluminos_linux_enter
aluminos_linux_enter:
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    sub rsp, 24
    stmxcsr [rsp]
    fnstcw [rsp + 4]
    pushfq
    pop qword ptr [rsp + 8]
    mov [rcx], rsp
    mov r12, rdi
    mov r13, rsi
    mov r14, rdx
    call aluminos_linux_read_fs
    mov [rsp + 16], rax     // save original kernel/mlibc FS_BASE for clean return
    mov rdi, r14
    call aluminos_linux_write_fs
    xor eax, eax
    xor ebx, ebx
    xor ecx, ecx
    xor edx, edx
    xor esi, esi
    xor edi, edi
    xor ebp, ebp
    xor r8d, r8d
    xor r9d, r9d
    xor r10d, r10d
    xor r11d, r11d
    xor r14d, r14d
    xor r15d, r15d
    mov rsp, r13
    mov r13, r12
    xor r12d, r12d
    sti
    jmp r13

// extern "C" fn aluminos_linux_enter_clone(frame: *const LinuxSyscallFrame, fs_base: u64, enter_rsp_out: *mut u64) -> i32
.global aluminos_linux_enter_clone
aluminos_linux_enter_clone:
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    sub rsp, 24
    stmxcsr [rsp]
    fnstcw [rsp + 4]
    pushfq
    pop qword ptr [rsp + 8]
    mov [rdx], rsp
    mov r12, rdi            // frame ptr
    mov r13, rsi            // fs_base
    call aluminos_linux_read_fs
    mov [rsp + 16], rax     // save original kernel/mlibc FS_BASE
    mov rdi, r13
    call aluminos_linux_write_fs
    // Place frame copy 64 bytes below enter_rsp on this thread's kernel PageStack.
    sub rsp, 464
    and rsp, -16
    mov rdi, rsp
    mov rsi, r12
    mov rcx, 50
    cld
    rep movsq
    jmp aluminos_linux_return_from_frame

// extern "C" fn aluminos_linux_exit(exit_code: i32, enter_rsp: u64) -> !
.global aluminos_linux_exit
aluminos_linux_exit:
    mov ebx, edi
    mov r12, rsi
    mov rsp, r12
    mov rdi, [rsp + 16]     // restore original kernel/mlibc FS_BASE
    call aluminos_linux_write_fs
    ldmxcsr [rsp]
    fldcw [rsp + 4]
    push qword ptr [rsp + 8]
    popfq
    mov eax, ebx
    add rsp, 24
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    ret

// Entered on this CPU's dedicated IST5 #PF stack with IF=0 and GS_BASE = kernel Cpu.
// Hardware frame at [rsp]: error_code, rip, cs, rflags, old_rsp, ss.
// Never touches the interrupted user/kernel stack or System V red zone.
.global aluminos_x86_linux_pf_entry
aluminos_x86_linux_pf_entry:
    push r15
    push r14
    push r13
    push r12
    push r11
    push r10
    push r9
    push r8
    push rbp
    push rdi
    push rsi
    push rdx
    push rcx
    push rbx
    push rax
    mov r12, rsp
    mov r13, cr2
    mov r15, [rip + ALUMINOS_LINUX_PF_HANDLER]
    test r15, r15
    jz .Llinux_pf_declined
    mov ecx, dword ptr [rip + {xsave_size}]
    test ecx, ecx
    jnz .Llinux_pf_xsave
    xor r14d, r14d
    and rsp, -16
    sub rsp, 512
    fxsave64 [rsp]
    jmp .Llinux_pf_dispatch
.Llinux_pf_xsave:
    mov r14d, 1
    sub rsp, rcx
    and rsp, -64
    xor eax, eax
    mov [rsp + 512], rax
    mov [rsp + 520], rax
    mov [rsp + 528], rax
    mov [rsp + 536], rax
    mov [rsp + 544], rax
    mov [rsp + 552], rax
    mov [rsp + 560], rax
    mov [rsp + 568], rax
    mov eax, dword ptr [rip + {xsave_lo}]
    mov edx, dword ptr [rip + {xsave_hi}]
    xsave64 [rsp]
.Llinux_pf_dispatch:
    fninit
    ldmxcsr [rip + aluminos_linux_default_mxcsr]
    cld
    call aluminos_linux_read_fs
    mov rdi, r13            // arg0 = fault_addr (CR2)
    mov rsi, [r12 + 120]    // arg1 = error_code
    mov rdx, [r12 + 128]    // arg2 = rip
    mov rcx, [r12 + 152]    // arg3 = old_rsp
    mov r8,  [r12 + 144]    // arg4 = rflags
    mov r9,  rax            // arg5 = fs_base
    call r15
    cli
    cld
    mov r15, rax
    test r14d, r14d
    jz .Llinux_pf_fxrestore
    mov eax, dword ptr [rip + {xsave_lo}]
    mov edx, dword ptr [rip + {xsave_hi}]
    xrstor64 [rsp]
    jmp .Llinux_pf_done
.Llinux_pf_fxrestore:
    fxrstor64 [rsp]
.Llinux_pf_done:
    mov rsp, r12
    test r15, r15
.Llinux_pf_declined:
    pop rax
    pop rbx
    pop rcx
    pop rdx
    pop rsi
    pop rdi
    pop rbp
    pop r8
    pop r9
    pop r10
    pop r11
    pop r12
    pop r13
    pop r14
    pop r15
    jz aluminos_x86_pf_fatal
    add rsp, 8
    iretq

.section .rodata
.balign 4
aluminos_linux_default_mxcsr:
    .long 0x1f80
"#,
    fast_base = sym aluminos_scheduler::context::FAST_BASE_READS,
    entry_stacks = sym ENTRY_STACKS,
    fast_cache = sym ALUMINOS_LINUX_FAST_CACHE,
    xsave_size = sym super::preemption::XSAVE_SIZE,
    xsave_lo = sym super::preemption::XSAVE_MASK_LO,
    xsave_hi = sym super::preemption::XSAVE_MASK_HI,
);

#[cfg(test)]
core::arch::global_asm!(
    r#"
.text
.global aluminos_linux_read_fs
aluminos_linux_read_fs:
    xor eax, eax
    ret
.global aluminos_linux_write_fs
aluminos_linux_write_fs:
    ret
.global aluminos_linux_enter
aluminos_linux_enter:
    xor eax, eax
    ret
.global aluminos_linux_enter_clone
aluminos_linux_enter_clone:
    xor eax, eax
    ret
.global aluminos_linux_exit
aluminos_linux_exit:
    ud2
"#
);

unsafe extern "C" {
    #[cfg(not(test))]
    fn aluminos_linux_syscall_entry();
    fn aluminos_linux_read_fs() -> u64;
    fn aluminos_linux_write_fs(val: u64);
    fn aluminos_linux_enter(
        entry: u64,
        user_sp: u64,
        fs_base: u64,
        enter_rsp_out: *mut u64,
    ) -> i32;
    fn aluminos_linux_enter_clone(
        frame: *const LinuxSyscallFrame,
        fs_base: u64,
        enter_rsp_out: *mut u64,
    ) -> i32;
    fn aluminos_linux_exit(exit_code: i32, enter_rsp: u64) -> !;
}
