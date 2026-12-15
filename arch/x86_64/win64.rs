//! Win64 calls borrow GS for the thread environment block on admitted SMP CPUs.
use core::sync::atomic::{AtomicUsize, Ordering};

macro_rules! win64_fn {
    ($($vis:vis fn $name:ident ($($arg:ident : $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block)*) => {
        $($vis extern "win64" fn $name ($($arg : $ty),*) $(-> $ret)? {
            #[cfg(target_os = "none")]
            let _host_scope = $crate::arch::win64::HostScope::enter();
            $body
        })*
    };
}
pub(crate) use win64_fn;

// A nested ABI call made by the host is already at CPL0. Only an
// outer Win64 call must restore CPL1 before returning to the PE caller.
#[cfg(target_os = "none")]
pub(crate) struct HostScope(bool);

#[cfg(target_os = "none")]
impl HostScope {
    #[inline(always)]
    pub(crate) fn enter() -> Self {
        let entered: u64;
        // SAFETY: this direct call in immutable kernel text names the only
        // admitted entry stub. It preserves all registers other than RAX.
        unsafe { core::arch::asm!("call aluminos_win64_enter", lateout("rax") entered) };
        Self(entered != 0)
    }
}

#[cfg(target_os = "none")]
impl Drop for HostScope {
    #[inline(always)]
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: paired with enter on this thread's ordinary ABI stack.
            unsafe { core::arch::asm!("call aluminos_win64_leave") };
        }
    }
}

#[cfg(all(target_os = "none", not(test)))]
core::arch::global_asm!(r#"
.text
// CPL1 has supervisor mappings, but IOPL=0. This is a calling convention
// for trusted flat-space programs, not a memory isolation boundary.
.global aluminos_win64_leave
aluminos_win64_leave:
    push rax
    mov rax,rsp
    push {guest_ss}
    push rax
    pushfq
    and qword ptr [rsp],-12289
    push {guest_cs}
    lea rax,[rip+.Lpe_resume]
    push rax
    iretq
.Lpe_resume:
    pop rax
    ret

.global aluminos_win64_enter
aluminos_win64_enter:
    xor eax,eax
    mov ax,cs
    and eax,3
    jz .Lhost_resume
    int 31
.Lhost_resume:
    ret

// Accept only the entry instruction above and a direct CALL to it from
// host text. Never use a guest-supplied PC as a kernel continuation.
// No Rust calls, blocking or preemption on the per-CPU RSP0 stack.
.global aluminos_win64_gate
aluminos_win64_gate:
    push rdx
    cmp qword ptr [rsp+16],{guest_cs}
    jne .Lbad_entry
    lea rax,[rip+.Lhost_resume]
    cmp [rsp+8],rax
    jne .Lbad_entry
    mov rax,[rsp+32]
    mov rax,[rax]
    lea rdx,[rip+__text_start+5]
    cmp rax,rdx
    jb .Lbad_entry
    lea rdx,[rip+__text_end]
    cmp rax,rdx
    jae .Lbad_entry
    cmp byte ptr [rax-5],0xe8
    jne .Lbad_entry
    movsxd rdx,dword ptr [rax-4]
    add rax,rdx
    lea rdx,[rip+aluminos_win64_enter]
    cmp rax,rdx
    jne .Lbad_entry
    mov eax,{kernel_data}
    mov ds,ax
    mov es,ax
    mov [rsp+40],rax
    mov ax,cs
    mov [rsp+16],rax
    mov eax,1
    pop rdx
    iretq
.Lbad_entry:
    pop rdx
    push 0
    push 13
    jmp aluminos_x86_exception_common
"#, guest_ss = const super::faults::WIN64_SS, guest_cs = const super::faults::WIN64_CS,
    kernel_data = const super::faults::DATA);

macro_rules! win64_fn_ty {
    (($($ty:ty),* $(,)?) -> $ret:ty) => {
        extern "win64" fn($($ty),*) -> $ret
    };
}
pub(crate) use win64_fn_ty;

#[unsafe(no_mangle)]
pub(crate) static ALUMINOS_WIN64_GS_ACTIVE: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
pub(crate) static ALUMINOS_WIN64_PF_HANDLER: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
pub(crate) static ALUMINOS_SMP_CPUS_START: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
pub(crate) static ALUMINOS_SMP_CPUS_END: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
#[derive(Default)]
pub struct Win64TrapFrame {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
    pub error_code: u64,
    pub fault_addr: u64,
    pub teb_va: u64,
}
impl Win64TrapFrame {
    pub fn instruction_exception(&self) -> Option<(u32, u64)> {
        match self.error_code {
            0x7fff_0003 => Some((0x8000_0003, self.rip.saturating_sub(1))), // INT3
            0x7fff_0006 => Some((0xc000_001d, self.rip)), // invalid opcode
            0x7fff_000d => Some((0xc000_0005, self.rip)), // general protection fault
            0x7fff_0029 => Some((0xc000_0409, self.rip.saturating_sub(2))), // INT 29h
            _ => None,
        }
    }

    pub fn redirect_to_exit(&mut self, stack: Option<(u64, u64)>, code: u32, exit: u64) {
        if let Some((start, end)) = stack {
            let safe_low = start.saturating_add(64 * 1024);
            let safe_high = end.saturating_sub(4096);
            if self.rsp < safe_low || self.rsp > safe_high {
                self.rsp = safe_high;
            }
        }
        self.rsp = (self.rsp & !0xf).wrapping_sub(8);
        self.rcx = u64::from(code);
        self.rip = exit;
    }
}

#[test]
fn software_traps_report_instruction_not_return_pc() {
    let mut frame = Win64TrapFrame { rip: 0x1000, ..Default::default() };
    assert_eq!(frame.instruction_exception(), None);
    frame.error_code = 0x7fff_0003;
    assert_eq!(frame.instruction_exception(), Some((0x8000_0003, 0xfff)));
    frame.error_code = 0x7fff_0006;
    assert_eq!(frame.instruction_exception(), Some((0xc000_001d, 0x1000)));
    frame.error_code = 0x7fff_000d;
    assert_eq!(frame.instruction_exception(), Some((0xc000_0005, 0x1000)));
    frame.error_code = 0x7fff_0029;
    assert_eq!(frame.instruction_exception(), Some((0xc000_0409, 0xffe)));
}

#[test]
fn fault_exit_uses_win64_entry_alignment_and_recovers_exhausted_stack() {
    for (sp, expected) in [(0x100008, 0x1feff8), (0x160010, 0x160008)] {
        let mut frame = Win64TrapFrame { rsp: sp, ..Default::default() };
        frame.redirect_to_exit(Some((0x100000, 0x200000)), 0xc0000409, 0x4000);
        assert_eq!((frame.rip, frame.rcx, frame.rsp), (0x4000, 0xc0000409, expected));
    }
}

pub fn install_pf_handler(handler: extern "C" fn(&mut Win64TrapFrame) -> u64) {
    ALUMINOS_WIN64_PF_HANDLER.store(handler as usize, Ordering::Release);
}
pub fn clear_pf_handler() {
    ALUMINOS_WIN64_PF_HANDLER.store(0, Ordering::Release);
}

// Host tests use real thread-local GS with user-mode FSGSBASE instructions.
#[cfg(test)]
core::arch::global_asm!(
    r#"
.text
aluminos_win64_read_teb:
    rdgsbase rax
    ret
aluminos_win64_set_gs:
    wrgsbase rdi
    ret
aluminos_win64_kernel_gs:
    xor eax,eax
    wrgsbase rax
    ret
"#
);
#[cfg(not(test))]
core::arch::global_asm!(
    r#"
.text
// Internal integer-only helpers. Scratch RAX, RCX, RDX and flags.
.global aluminos_win64_read_teb
aluminos_win64_read_teb:
    cmp byte ptr [rip+{fast_base}],0
    je 2f
    rdgsbase rax
    jmp 3f
2:  mov ecx,0xc0000101
    rdmsr
    shl rdx,32
    or rax,rdx
3:  cmp rax,[rip+ALUMINOS_SMP_CPUS_START]
    jb 4f
    cmp rax,[rip+ALUMINOS_SMP_CPUS_END]
    jae 4f
    xor eax,eax
4:  ret

.global aluminos_win64_kernel_gs
aluminos_win64_kernel_gs:
    cmp byte ptr [rip+{fast_base}],0
    je 1f
    // Callers execute with IF=0 (cli or interrupt gate). Swapping GS twice
    // under FSGSBASE reads IA32_KERNEL_GS_BASE (&CPUS[cpu]) in ~8 cycles vs
    // ~120 cycles for rdmsr, and remains NMI-safe because .Lactive_nmi checks
    // GS_BASE against [CPUS_START..CPUS_END).
    swapgs
    rdgsbase rax
    swapgs
    wrgsbase rax
    ret
1:  mov ecx,0xc0000102
    rdmsr
    shl rdx,32
    or rax,rdx
.global aluminos_win64_write_gs
aluminos_win64_write_gs:
    cmp byte ptr [rip+{fast_base}],0
    je 2f
    wrgsbase rax
    ret
2:  mov ecx,0xc0000101
    mov rdx,rax
    shr rdx,32
    wrmsr
    ret

.global aluminos_win64_set_gs
aluminos_win64_set_gs:
    pushfq
    cli
    mov rax,rdi
    test rax,rax
    jz 2f
    call aluminos_win64_write_gs
    jmp 3f
2:  call aluminos_win64_kernel_gs
3:  popfq
    ret
"#, fast_base = sym aluminos_scheduler::context::FAST_BASE_READS
);
unsafe extern "C" {
    fn aluminos_win64_read_teb() -> u64;
    fn aluminos_win64_set_gs(teb: u64);
}

struct RestoreGs(u64);
impl Drop for RestoreGs {
    fn drop(&mut self) {
        unsafe { aluminos_win64_set_gs(self.0) };
    }
}
// The runtime reserves the normally unused EnvironmentPointer at TEB+0x38
// for the outer call on this thread. Callbacks sharing the TEB join that call.
// A fresh TEB must initialize the pointer to zero.
core::arch::global_asm!(
    r#"
.text
.global aluminos_win64_invoke
aluminos_win64_invoke:
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    sub rsp,24
    mov r13,rdi
    mov r14,rsi
    mov r12,rdx
    stmxcsr [rsp]
    fnstcw [rsp+4]
    pushfq
    pop qword ptr [rsp+8]
    cmp qword ptr [r12+0x38],0
    jne .Lbridge_enter
    mov [r12+0x38],rsp
    lock inc qword ptr [rip+ALUMINOS_WIN64_GS_ACTIVE]
.Lbridge_enter:
    mov rdi,r12
    call aluminos_win64_set_gs
    // 32 bytes of Win64 home space + 4 stack arguments (64 bytes keeps 16-byte alignment).
    sub rsp,64
    mov rax,[r14+32]
    mov [rsp+32],rax
    mov rax,[r14+40]
    mov [rsp+40],rax
    mov rax,[r14+48]
    mov [rsp+48],rax
    mov rax,[r14+56]
    mov [rsp+56],rax
    mov rcx,[r14]
    mov rdx,[r14+8]
    mov r8,[r14+16]
    mov r9,[r14+24]
    .if {privileged}
    call aluminos_win64_leave
    .endif
    movq xmm0,rcx
    movq xmm1,rdx
    movq xmm2,r8
    movq xmm3,r9
    call r13
    .if {privileged}
    push rax
    call aluminos_win64_enter
    pop rax
    .endif
    add rsp,64
    mov rbx,rax
    jmp .Lbridge_return
.global aluminos_win64_exit
aluminos_win64_exit:
    mov ebx,edi
    call aluminos_win64_read_teb
    mov r12,rax
    mov rsp,[r12+0x38]
.Lbridge_return:
    .if {privileged}
    cli
    .endif
    call aluminos_win64_kernel_gs
    cmp [r12+0x38],rsp
    jne .Lbridge_restore
    mov qword ptr [r12+0x38],0
    lock dec qword ptr [rip+ALUMINOS_WIN64_GS_ACTIVE]
.Lbridge_restore:
    ldmxcsr [rsp]
    fldcw [rsp+4]
    push qword ptr [rsp+8]
    popfq
    mov rax,rbx
    add rsp,24
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    ret
"#, privileged = const cfg!(all(target_os = "none", not(test))) as u8
);
unsafe extern "C" {
    fn aluminos_win64_invoke(
        entry: u64,
        args: *const [u64; 8],
        teb_va: u64,
    ) -> u64;
    fn aluminos_win64_exit(code: u32) -> !;
}

pub fn is_supported() -> bool {
    true
}

pub fn processor_feature_present(feature: u32) -> bool {
    let leaf1 = core::arch::x86_64::__cpuid(1);
    let max_leaf = core::arch::x86_64::__cpuid(0).eax;
    let leaf7 = if max_leaf >= 7 {
        core::arch::x86_64::__cpuid_count(7, 0)
    } else {
        core::arch::x86_64::CpuidResult { eax: 0, ebx: 0, ecx: 0, edx: 0 }
    };
    let ext_max = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    let leaf81 = if ext_max >= 0x8000_0001 {
        core::arch::x86_64::__cpuid(0x8000_0001)
    } else {
        core::arch::x86_64::CpuidResult { eax: 0, ebx: 0, ecx: 0, edx: 0 }
    };
    match feature {
        3 => (leaf1.edx & (1 << 23)) != 0,
        6 => (leaf1.edx & (1 << 25)) != 0,
        8 => (leaf1.edx & (1 << 4)) != 0,
        9 => (leaf1.edx & (1 << 6)) != 0,
        10 => (leaf1.edx & (1 << 26)) != 0,
        12 => (leaf81.edx & (1 << 20)) != 0,
        13 => (leaf1.ecx & (1 << 0)) != 0,
        14 => (leaf1.ecx & (1 << 13)) != 0,
        17 => (leaf1.ecx & (1 << 26)) != 0,
        22 => (leaf7.ebx & (1 << 0)) != 0,
        23 => true,
        28 => (leaf1.ecx & (1 << 28)) != 0,
        32 => (leaf81.edx & (1 << 27)) != 0,
        36 => (leaf1.ecx & (1 << 9)) != 0,
        37 => (leaf1.ecx & (1 << 19)) != 0,
        38 => (leaf1.ecx & (1 << 20)) != 0,
        39 => (leaf1.ecx & (1 << 28)) != 0,
        40 => (leaf7.ebx & (1 << 5)) != 0,
        41 => (leaf7.ebx & (1 << 16)) != 0,
        _ => false,
    }
}

/// # Safety
/// Enter with kernel GS, a valid Win64 target and an exclusive initialized TEB.
/// The target must preserve the bridge slot at offset 0x38.
pub unsafe fn call_win64_entry(entry: u64, args: [u64; 8], teb_va: u64) -> u64 {
    if entry == 0 || teb_va == 0 {
        return 0;
    }
    unsafe { aluminos_win64_invoke(entry, &args, teb_va) }
}

/// # Safety
/// Requires the same admission and ABI contract as call_win64_entry.
pub unsafe fn call_win64_callback(
    func: u64,
    arg0: u64,
    arg1: u64,
    arg2: u64,
    arg3: u64,
    teb_va: u64,
) -> u64 {
    unsafe { call_win64_entry(func, [arg0, arg1, arg2, arg3, 0, 0, 0, 0], teb_va) }
}

/// # Safety
/// Requires the same admission and ABI contract as call_win64_entry.
pub unsafe fn call_win64_with_exit(
    entry: u64,
    arg0: u64,
    arg1: u64,
    arg2: u64,
    arg3: u64,
    teb_va: u64,
) -> u32 {
    unsafe { call_win64_entry(entry, [arg0, arg1, arg2, arg3, 0, 0, 0, 0], teb_va) as u32 }
}

/// # Safety
/// Invoke directly from the ExitProcess thunk with TEB GS active. All skipped
/// frames must permit abandonment, with no pending cleanup or live guards.
pub unsafe fn exit_win64_thread(code: u32) -> ! {
    unsafe { aluminos_win64_exit(code) }
}

/// Returns zero when GS names the kernel CPU instead of a Win64 TEB.
pub fn current_teb_raw() -> u64 {
    unsafe { aluminos_win64_read_teb() }
}

/// # Safety
/// Current GS belongs to an admitted CPU or the active Win64 task.
pub unsafe fn with_kernel_gs<R>(f: impl FnOnce(u64) -> R) -> R {
    let teb = current_teb_raw();
    if teb == 0 {
        return f(0);
    }
    unsafe { aluminos_win64_set_gs(0) };
    let _restore = RestoreGs(teb);
    f(teb)
}

#[cfg(not(test))]
core::arch::global_asm!(r#"
.text
.global aluminos_x86_win64_db_entry
aluminos_x86_win64_db_entry:
    bt qword ptr [rsp], 63
    jnc .Ldb_guest
    test qword ptr [rsp+16], 0x100
    jz aluminos_x86_db_fatal
    and qword ptr [rsp+16], -0x101
    iretq
.Ldb_guest:
    push 0x7fff0001
.global aluminos_x86_win64_pf_entry
aluminos_x86_win64_pf_entry:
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
    // A CPL change clears SS and may have invalidated DS and ES. Restore
    // the kernel selectors before the mapping owner verifies this CPU.
    test byte ptr [rsp+136],3
    jz 8f
    mov eax,{kernel_data}
    mov ds,ax
    mov es,ax
    mov ss,ax
8:  mov r14,cr2
    call aluminos_win64_read_teb
    test rax,rax
    jz .Lpf_declined
    mov r15,[rip+ALUMINOS_WIN64_PF_HANDLER]
    test r15,r15
    jz .Lpf_declined
    mov rbx,rax
    call aluminos_win64_kernel_gs
    cld
    mov r12,rsp
    // Dispatch on a copy so declining a fault preserves the diagnostic frame.
    push rbx
    sub rsp,{size}
    mov r13,rsp
    mov rdi,rsp
    mov rsi,r12
    mov ecx,15
    rep movsq
    lodsq
    mov [r13+160],rax
    mov ecx,5
    rep movsq
    mov [r13+168],r14
    mov [r13+176],rbx
    // Preserve asynchronous vector state across the ordinary SysV callback.
    mov rax,cr4
    bt eax,18
    jc .Lpf_xsave
    xor r14d,r14d
    and rsp,-16
    sub rsp,512
    fxsave64 [rsp]
    jmp .Lpf_dispatch
.Lpf_xsave:
    mov eax,13
    xor ecx,ecx
    cpuid
    sub rsp,rbx
    and rsp,-64
    mov rdi,rsp
    add rdi,512
    xor eax,eax
    mov ecx,8
    rep stosq
    xor ecx,ecx
    xgetbv
    mov r14d,eax
    mov ebx,edx
    xsave64 [rsp]
.Lpf_dispatch:
    fninit
    ldmxcsr [rip+.Lpf_mxcsr]
    mov rdi,r13
    call r15
    cli
    cld
    mov r15,rax
    test r14d,r14d
    jz .Lpf_fxrestore
    mov eax,r14d
    mov edx,ebx
    xrstor64 [rsp]
    jmp .Lpf_result
.Lpf_fxrestore:
    fxrstor64 [rsp]
.Lpf_result:
    mov rax,[r13+176]
    test r15,r15
    jnz .Lpf_commit
    // GS still names this CPU. Restore the original TEB on decline.
    mov rax,[r12-8]
    jmp .Lpf_resume
.Lpf_commit:
    mov rdi,r12
    mov rsi,r13
    mov ecx,15
    rep movsq
    mov rcx,[rsi]
    mov [rdi+8],rcx
    mov rcx,[rsi+16]
    mov [rdi+24],rcx
    mov rcx,[rsi+24]
    mov [rdi+32],rcx
.Lpf_resume:
    mov rsp,r12
    call aluminos_win64_write_gs
    test r15,r15
.Lpf_declined:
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
    jz .Lpf_or_db_fatal
    add rsp,8
    iretq
.Lpf_or_db_fatal:
    cmp qword ptr [rsp], 0x7fff0001
    je .Ldb_fatal
    cmp qword ptr [rsp], 0x7fff0003
    je .Lbp_fatal
    cmp qword ptr [rsp], 0x7fff0006
    je .Lud_fatal
    cmp qword ptr [rsp], 0x7fff000d
    je .Lgp_fatal
    cmp qword ptr [rsp], 0x7fff0029
    jne aluminos_x86_pf_fatal
    add rsp,8
    jmp aluminos_x86_fastfail_fatal
.Lgp_fatal:
    mov qword ptr [rsp], 0
    jmp aluminos_x86_gp_fatal
.Lbp_fatal:
    add rsp,8
    jmp aluminos_x86_bp_fatal
.Lud_fatal:
    add rsp,8
    jmp aluminos_x86_ud_fatal
.Ldb_fatal:
    add rsp,8
    jmp aluminos_x86_db_fatal
.section .rodata
.balign 4
.Lpf_mxcsr:
    .long 0x1f80
"#, kernel_data = const super::faults::DATA, size = const core::mem::size_of::<Win64TrapFrame>());

#[test]
fn trap_frame_matches_page_fault_stack() {
    use core::mem::{offset_of, size_of};
    assert_eq!(offset_of!(Win64TrapFrame, r15), 112);
    assert_eq!(offset_of!(Win64TrapFrame, error_code), 160);
    assert_eq!(offset_of!(Win64TrapFrame, rip), 120);
    assert_eq!(offset_of!(Win64TrapFrame, rsp), 144);
    assert_eq!(size_of::<Win64TrapFrame>(), 184);
}

#[test]
fn bridge_returns_or_exits_from_nested_callback() {
    if core::arch::x86_64::__cpuid_count(7, 0).ebx & 1 == 0 {
        return;
    }
    extern "win64" fn sum(a: u64, b: u64, c: u64, d: u64, e: u64) -> u64 {
        a + 10 * b + 100 * c + 1000 * d + 10000 * e
    }
    extern "win64" fn exit(code: u64, _: u64, _: u64, _: u64) -> u64 {
        unsafe { exit_win64_thread(code as u32) }
    }
    extern "win64" fn nested(expected_teb: u64, _: u64, _: u64, _: u64) -> u64 {
        if current_teb_raw() != expected_teb {
            return 98;
        }
        unsafe {
            with_kernel_gs(|teb| {
                if teb != expected_teb || current_teb_raw() != 0 {
                    return 97;
                }
                call_win64_callback(exit as *const () as u64, 37, 0, 0, 0, teb);
                99
            })
        }
    }
    extern "win64" fn mixed8(a: u64, b: u64, fx: f32, fy: f32, e: u64, f: u64, g: u64, h: u64) -> u64 {
        a + b * 10 + (fx as u64) * 100 + (fy as u64) * 1000 + e * 10_000 + f * 100_000 + g * 1_000_000 + h * 10_000_000
    }
    let mut teb = [0u64; 8];
    let base = teb.as_mut_ptr() as u64;
    let original = current_teb_raw();
    let restore = RestoreGs(original);
    let (sum, mix, null_teb, null_entry) = unsafe {
        (
            call_win64_entry(sum as *const () as u64, [1, 2, 3, 4, 5, 0, 0, 0], base),
            call_win64_entry(
                mixed8 as *const () as u64,
                [1, 2, 3.0f32.to_bits() as u64, 4.0f32.to_bits() as u64, 5, 6, 7, 8],
                base,
            ),
            call_win64_entry(sum as *const () as u64, [1, 2, 3, 4, 5, 0, 0, 0], 0),
            call_win64_entry(0, [1, 2, 3, 4, 5, 0, 0, 0], base),
        )
    };
    let code = unsafe { call_win64_with_exit(nested as *const () as u64, base, 0, 0, 0, base) };
    assert_eq!(current_teb_raw(), 0);
    drop(restore);
    assert_eq!(sum, 54321);
    assert_eq!(mix, 87654321);
    assert_eq!((null_teb, null_entry), (0, 0));
    assert_eq!(code, 37);
    assert_eq!(teb[7], 0);
    assert_eq!(ALUMINOS_WIN64_GS_ACTIVE.load(Ordering::Acquire), 0);
}

const SYSV_THUNK_SLOTS: usize = 4096;
static THUNK_TARGETS: [AtomicUsize; SYSV_THUNK_SLOTS] =
    [const { AtomicUsize::new(0) }; SYSV_THUNK_SLOTS];
static THUNK_COUNTS: [AtomicUsize; SYSV_THUNK_SLOTS] =
    [const { AtomicUsize::new(0) }; SYSV_THUNK_SLOTS];
static THUNK_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static RESET_GENERATION: AtomicUsize = AtomicUsize::new(0);

fn with_thunk_lock<R>(f: impl FnOnce() -> R) -> R {
    while THUNK_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    let result = f();
    THUNK_LOCK.store(false, Ordering::Release);
    result
}

static SEH_RAISE_HANDLER: AtomicUsize = AtomicUsize::new(0);
static SEH_UNWIND_HANDLER: AtomicUsize = AtomicUsize::new(0);

pub fn install_seh_handlers(
    raise: extern "C" fn(u32, u32, u32, u64, *mut u8),
    unwind_ex: extern "C" fn(u64, u64, u64, u64, u64, *mut u8),
) {
    SEH_RAISE_HANDLER.store(raise as usize, Ordering::Release);
    SEH_UNWIND_HANDLER.store(unwind_ex as usize, Ordering::Release);
}

pub fn clear_seh_handlers() {
    SEH_RAISE_HANDLER.store(0, Ordering::Release);
    SEH_UNWIND_HANDLER.store(0, Ordering::Release);
}

unsafe extern "C" {
    static aluminos_sysv_stubs: u8;
    fn aluminos_win64_abort_stub();
    fn aluminos_win64_capture_context();
    fn aluminos_win64_raise_exception_trampoline();
    fn aluminos_win64_rtl_unwind_ex_trampoline();
    fn aluminos_win64_rtl_unwind_trampoline();
    pub fn aluminos_win64_restore_context(ctx: *const u8) -> !;
    pub fn aluminos_win64_call_seh_handler(
        handler: u64,
        exc_rec: u64,
        establisher_frame: u64,
        ctx: u64,
        dispatcher_ctx: u64,
    ) -> i32;
    pub fn aluminos_win64_call_consolidate(cb: u64, exc_rec: u64) -> u64;
}

pub fn abort_thunk_addr() -> u64 {
    aluminos_win64_abort_stub as *const () as u64
}

pub fn capture_context_addr() -> u64 {
    aluminos_win64_capture_context as *const () as u64
}

pub fn raise_exception_addr() -> u64 {
    aluminos_win64_raise_exception_trampoline as *const () as u64
}

pub fn rtl_unwind_ex_addr() -> u64 {
    aluminos_win64_rtl_unwind_ex_trampoline as *const () as u64
}

pub fn rtl_unwind_addr() -> u64 {
    aluminos_win64_rtl_unwind_trampoline as *const () as u64
}

pub fn alloc_sysv_int_thunk(sysv_target: u64, arg_count: u8) -> Option<u64> {
    if sysv_target == 0 {
        return None;
    }
    let count = usize::from(arg_count.min(12));
    with_thunk_lock(|| {
        for (index, slot) in THUNK_TARGETS.iter().enumerate() {
            let target = slot.load(Ordering::Relaxed);
            if target == 0 {
                THUNK_COUNTS[index].store(count, Ordering::Relaxed);
                slot.store(sysv_target as usize, Ordering::Release);
            } else if target != sysv_target as usize || THUNK_COUNTS[index].load(Ordering::Relaxed) != count {
                continue;
            }
            return Some((&raw const aluminos_sysv_stubs) as u64 + 16 * index as u64);
        }
        None
    })
}

/// Invalidates all issued pointers. Reallocation can reuse their addresses.
pub fn reset_sysv_thunks() {
    with_thunk_lock(|| {
        for slot in &THUNK_TARGETS {
            slot.store(0, Ordering::Relaxed);
        }
        // Allocation holds the same lock. A reader spanning slot reuse must retry.
        RESET_GENERATION.fetch_add(1, Ordering::Release);
    });
}

core::arch::global_asm!(r#"
.text
.global aluminos_win64_abort_stub
aluminos_win64_abort_stub:
    .if {kernel}
    call aluminos_win64_enter
    .endif
    mov rdi,[rsp]
    mov rsi,rsp
    jmp aluminos_win64_abort_handler
.balign 16
.global aluminos_sysv_stubs
aluminos_sysv_stubs:
.set .Lslot,0
.rept {slots}
    mov r10d,offset .Lslot
    jmp aluminos_win64_to_sysv_common
    .balign 16
    .set .Lslot,.Lslot+1
.endr

aluminos_win64_to_sysv_common:
    .if {kernel}
    call aluminos_win64_enter
    .endif
    push rbx
    push rbp
    push rdi
    push rsi
    push r12
    push r13
    push r14
    push r15
    lea rbp,[rsp+64]
    sub rsp,216
    // Six outgoing stack arguments followed by aligned Win64 vector saves.
    .irp n,6,7,8,9,10,11,12,13,14,15
        movaps [rsp+48+16*(\n-6)],xmm\n
    .endr
    mov rdi,rcx
    mov rsi,rdx
    mov r13,r8
    mov r14,r9
    .if {kernel}
        mov rbx,rdi
        call aluminos_win64_read_teb
        mov r12,rax
        test rax,rax
        jz 1f
        xor edi,edi
        call aluminos_win64_set_gs
        mov rdi,rbx
1:
    .endif
2:  mov rax,[rip+{generation}]
    lea r11,[rip+{targets}]
    mov r11,[r11+r10*8]
    lea rcx,[rip+{counts}]
    mov rcx,[rcx+r10*8]
    cmp rax,[rip+{generation}]
    jne 2b
    xor eax,eax
    test r11,r11
    jz 5f
    cmp ecx,5
    jb 4f
    mov r8,[rbp+40]
    je 4f
    mov r9,[rbp+48]
    sub ecx,6
    jz 4f
3:  dec ecx
    mov rax,[rbp+56+rcx*8]
    mov [rsp+rcx*8],rax
    jnz 3b
4:  mov rdx,r13
    mov rcx,r14
    xor eax,eax
    call r11
5:  .if {kernel}
        test r12,r12
        jz 6f
        mov rbx,rax
        mov rdi,r12
        call aluminos_win64_set_gs
        mov rax,rbx
6:
    .endif
    .irp n,6,7,8,9,10,11,12,13,14,15
        movaps xmm\n,[rsp+48+16*(\n-6)]
    .endr
    add rsp,216
    pop r15
    pop r14
    pop r13
    pop r12
    pop rsi
    pop rdi
    pop rbp
    pop rbx
    .if {kernel}
    call aluminos_win64_leave
    .endif
    ret
"#, slots = const SYSV_THUNK_SLOTS, targets = sym THUNK_TARGETS, counts = sym THUNK_COUNTS,
    generation = sym RESET_GENERATION, kernel = const cfg!(all(target_os = "none", not(test))) as u8);

core::arch::global_asm!(r#"
.text
.global aluminos_win64_capture_context
aluminos_win64_capture_context:
    test rcx,rcx
    jz 1f
    mov [rcx+120],rax
    mov [rcx+128],rcx
    mov [rcx+136],rdx
    mov [rcx+144],rbx
    lea rax,[rsp+8]
    mov [rcx+152],rax
    mov [rcx+160],rbp
    mov [rcx+168],rsi
    mov [rcx+176],rdi
    mov [rcx+184],r8
    mov [rcx+192],r9
    mov [rcx+200],r10
    mov [rcx+208],r11
    mov [rcx+216],r12
    mov [rcx+224],r13
    mov [rcx+232],r14
    mov [rcx+240],r15
    mov rax,[rsp]
    mov [rcx+248],rax
    mov dword ptr [rcx+48],0x10001f
    stmxcsr [rcx+52]
    pushfq
    pop rax
    mov [rcx+68],eax
    .irp n,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
        movups [rcx+416+16*\n],xmm\n
    .endr
    mov rax,[rcx+120]
1:  ret

.global aluminos_win64_restore_context
aluminos_win64_restore_context:
    cld
    mov eax,[rdi+52]
    test eax,eax
    jz 1f
    ldmxcsr [rdi+52]
1:  .irp n,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
        movups xmm\n,[rdi+416+16*\n]
    .endr
    mov r15,[rdi+240]
    mov r14,[rdi+232]
    mov r13,[rdi+224]
    mov r12,[rdi+216]
    mov r11,[rdi+208]
    mov r10,[rdi+200]
    mov r9,[rdi+192]
    mov r8,[rdi+184]
    mov rsi,[rdi+168]
    mov rbp,[rdi+160]
    mov rbx,[rdi+144]
    mov rdx,[rdi+136]
    mov rcx,[rdi+128]
    mov rax,[rdi+248]
    mov rsp,[rdi+152]
    push rax
    test dword ptr [rdi+68],0x200
    jz 2f
    sti
2:  .if {kernel}
    call aluminos_win64_leave
    .endif
    mov rax,[rdi+120]
    mov rdi,[rdi+176]
    ret

.global aluminos_win64_raise_exception_trampoline
aluminos_win64_raise_exception_trampoline:
    sub rsp,1240
    mov [rsp+120],rax
    mov [rsp+128],rcx
    mov [rsp+136],rdx
    mov [rsp+144],rbx
    lea rax,[rsp+1248]
    mov [rsp+152],rax
    mov [rsp+160],rbp
    mov [rsp+168],rsi
    mov [rsp+176],rdi
    mov [rsp+184],r8
    mov [rsp+192],r9
    mov [rsp+200],r10
    mov [rsp+208],r11
    mov [rsp+216],r12
    mov [rsp+224],r13
    mov [rsp+232],r14
    mov [rsp+240],r15
    mov rax,[rsp+1240]
    mov [rsp+248],rax
    mov dword ptr [rsp+48],0x10001f
    stmxcsr [rsp+52]
    pushfq
    pop rax
    mov [rsp+68],eax
    .irp n,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
        movups [rsp+416+16*\n],xmm\n
    .endr
    .if {kernel}
    call aluminos_win64_enter
    .endif
    mov rax,[rip+{raise_handler}]
    test rax,rax
    jz .Lseh_trampoline_ret
    mov edi,ecx
    mov esi,edx
    mov edx,r8d
    mov rcx,r9
    mov r8,rsp
    call rax
    jmp .Lseh_trampoline_ret

.global aluminos_win64_rtl_unwind_trampoline
aluminos_win64_rtl_unwind_trampoline:
    xor r10d,r10d
    jmp .Lunwind_trampoline_save

.global aluminos_win64_rtl_unwind_ex_trampoline
aluminos_win64_rtl_unwind_ex_trampoline:
    mov r10,[rsp+40]
.Lunwind_trampoline_save:
    sub rsp,1240
    mov [rsp+120],rax
    mov [rsp+128],rcx
    mov [rsp+136],rdx
    mov [rsp+144],rbx
    lea rax,[rsp+1248]
    mov [rsp+152],rax
    mov [rsp+160],rbp
    mov [rsp+168],rsi
    mov [rsp+176],rdi
    mov [rsp+184],r8
    mov [rsp+192],r9
    mov [rsp+200],r10
    mov [rsp+208],r11
    mov [rsp+216],r12
    mov [rsp+224],r13
    mov [rsp+232],r14
    mov [rsp+240],r15
    mov rax,[rsp+1240]
    mov [rsp+248],rax
    mov dword ptr [rsp+48],0x10001f
    stmxcsr [rsp+52]
    pushfq
    pop rax
    mov [rsp+68],eax
    .irp n,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
        movups [rsp+416+16*\n],xmm\n
    .endr
    .if {kernel}
    call aluminos_win64_enter
    .endif
    mov rax,[rip+{unwind_handler}]
    test rax,rax
    jz .Lseh_trampoline_ret
    mov rdi,rcx
    mov rsi,rdx
    mov rdx,r8
    mov rcx,r9
    mov r8,r10
    mov r9,rsp
    call rax

.Lseh_trampoline_ret:
    mov rbx,[rsp+144]
    mov rbp,[rsp+160]
    mov rsi,[rsp+168]
    mov rdi,[rsp+176]
    mov r12,[rsp+216]
    mov r13,[rsp+224]
    mov r14,[rsp+232]
    mov r15,[rsp+240]
    .irp n,6,7,8,9,10,11,12,13,14,15
        movups xmm\n,[rsp+416+16*\n]
    .endr
    add rsp,1240
    .if {kernel}
    call aluminos_win64_leave
    .endif
    ret

.global aluminos_win64_call_seh_handler
aluminos_win64_call_seh_handler:
    sub rsp,40
    mov r9,r8
    mov r8,rcx
    mov rcx,rsi
    .if {kernel}
    call aluminos_win64_leave
    .endif
    call rdi
    .if {kernel}
    push rax
    call aluminos_win64_enter
    pop rax
    .endif
    add rsp,40
    ret

.global aluminos_win64_call_consolidate
aluminos_win64_call_consolidate:
    sub rsp,40
    mov rcx,rsi
    .if {kernel}
    call aluminos_win64_leave
    .endif
    call rdi
    .if {kernel}
    push rax
    call aluminos_win64_enter
    pop rax
    .endif
    add rsp,40
    ret
"#, kernel = const cfg!(all(target_os = "none", not(test))) as u8,
    raise_handler = sym SEH_RAISE_HANDLER, unwind_handler = sym SEH_UNWIND_HANDLER);

#[cfg(test)]
core::arch::global_asm!(r#"
.text
.Lclobber:
    xor edi,edi
    xor esi,esi
    .irp n,6,7,8,9,10,11,12,13,14,15
        pxor xmm\n,xmm\n
    .endr
    ret
.global aluminos_check_thunk_registers
aluminos_check_thunk_registers:
    mov rax,rdi
    sub rsp,40
    mov edi,123
    mov esi,456
    .irp n,6,7,8,9,10,11,12,13,14,15
        pcmpeqd xmm\n,xmm\n
    .endr
    call rax
    xor eax,eax
    cmp edi,123
    jne 2f
    cmp esi,456
    jne 2f
    .irp n,6,7,8,9,10,11,12,13,14,15
        pmovmskb ecx,xmm\n
        cmp ecx,65535
        jne 2f
    .endr
    inc eax
2:  add rsp,40
    ret
.global aluminos_clobber_thunk_regs
.set aluminos_clobber_thunk_regs,.Lclobber
"#);

#[test]
fn win64_sysv_integer_thunks() {
    unsafe extern "sysv64" {
        fn aluminos_clobber_thunk_regs();
        fn aluminos_check_thunk_registers(thunk: u64) -> u64;
    }
    macro_rules! check {
        ($count:expr; $($arg:ident : $ty:ty = $value:expr),*) => {{
            extern "sysv64" fn signature($($arg: $ty),*) -> u64 {
                [1u64 $(, $arg)*].into_iter().fold(0, |acc, n| acc * 13 + n)
            }
            let target = signature as *const () as u64;
            let ptr = alloc_sysv_int_thunk(target, $count).unwrap();
            assert_eq!(alloc_sysv_int_thunk(target, $count), Some(ptr));
            let call: extern "win64" fn($($ty),*) -> u64 = unsafe { core::mem::transmute(ptr) };
            assert_eq!(call($($value),*), signature($($value),*));
        }};
    }
    check!(0; );
    check!(4; a1: u64 = 1, a2: u64 = 2, a3: u64 = 3, a4: u64 = 4);
    check!(5; a1: u64 = 1, a2: u64 = 2, a3: u64 = 3, a4: u64 = 4, a5: u64 = 5);
    check!(6; a1: u64 = 1, a2: u64 = 2, a3: u64 = 3, a4: u64 = 4, a5: u64 = 5, a6: u64 = 6);
    check!(10; a1: u64 = 1, a2: u64 = 2, a3: u64 = 3, a4: u64 = 4, a5: u64 = 5, a6: u64 = 6, a7: u64 = 7, a8: u64 = 8, a9: u64 = 9, a10: u64 = 10);
    check!(12; a1: u64 = 1, a2: u64 = 2, a3: u64 = 3, a4: u64 = 4, a5: u64 = 5, a6: u64 = 6, a7: u64 = 7, a8: u64 = 8, a9: u64 = 9, a10: u64 = 10, a11: u64 = 11, a12: u64 = 12);
    let target = aluminos_clobber_thunk_regs as *const () as u64;
    let ptr = alloc_sysv_int_thunk(target, 0).unwrap();
    assert_eq!(unsafe { aluminos_check_thunk_registers(ptr) }, 1);
    let twelve = alloc_sysv_int_thunk(target, 12).unwrap();
    assert_ne!(ptr, twelve);
    assert_eq!(alloc_sysv_int_thunk(target, 255), Some(twelve));
    assert_eq!(alloc_sysv_int_thunk(0, 0), None);
    reset_sysv_thunks();
    let cleared: extern "win64" fn() -> u64 = unsafe { core::mem::transmute(ptr) };
    assert_eq!(cleared(), 0);
    for id in 1..=SYSV_THUNK_SLOTS {
        assert!(alloc_sysv_int_thunk(id as u64, 0).is_some());
    }
    assert_eq!(alloc_sysv_int_thunk(SYSV_THUNK_SLOTS as u64 + 1, 0), None);
    reset_sysv_thunks();
}
