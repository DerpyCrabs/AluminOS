//! Win64 calls borrow GS for the thread environment block on admitted SMP CPUs.
use core::sync::atomic::{AtomicUsize, Ordering};

macro_rules! win64_fn {
    ($(fn $name:ident ($($arg:ident : $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block)*) => {
        $(extern "win64" fn $name ($($arg : $ty),*) $(-> $ret)? $body)*
    };
}
pub(crate) use win64_fn;

#[unsafe(no_mangle)]
pub(crate) static ALUMINOS_WIN64_GS_ACTIVE: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
pub(crate) static ALUMINOS_WIN64_PF_HANDLER: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
pub(crate) static ALUMINOS_SMP_CPUS_START: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
pub(crate) static ALUMINOS_SMP_CPUS_END: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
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
    mov rcx,cr4
    bt ecx,16
    jnc 2f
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
    mov ecx,0xc0000102
    rdmsr
    shl rdx,32
    or rax,rdx
.global aluminos_win64_write_gs
aluminos_win64_write_gs:
    mov rcx,cr4
    bt ecx,16
    jnc 2f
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
"#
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
    mov r12,r9
    mov r13,rdi
    mov r14,rdx
    mov r15,rcx
    mov rbp,r8
    mov rbx,rsi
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
    mov rcx,rbx
    mov rdx,r14
    mov r8,r15
    mov r9,rbp
    sub rsp,32
    call r13
    add rsp,32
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
"#, privileged = const (!cfg!(test)) as u8
);
unsafe extern "C" {
    fn aluminos_win64_invoke(
        entry: u64,
        arg0: u64,
        arg1: u64,
        arg2: u64,
        arg3: u64,
        teb_va: u64,
    ) -> u64;
    fn aluminos_win64_exit(code: u32) -> !;
}

pub fn is_supported() -> bool {
    true
}

/// # Safety
/// Enter with kernel GS, a valid Win64 target and an exclusive initialized TEB.
/// The target must preserve the bridge slot at offset 0x38.
pub unsafe fn call_win64_entry(
    entry: u64,
    arg0: u64,
    arg1: u64,
    arg2: u64,
    arg3: u64,
    teb_va: u64,
) -> u64 {
    unsafe { aluminos_win64_invoke(entry, arg0, arg1, arg2, arg3, teb_va) }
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
    unsafe { call_win64_entry(func, arg0, arg1, arg2, arg3, teb_va) }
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
    unsafe { call_win64_entry(entry, arg0, arg1, arg2, arg3, teb_va) as u32 }
}

/// # Safety
/// Invoke directly from the ExitProcess thunk with TEB GS active. All skipped
/// frames must permit abandonment, with no pending cleanup or live guards.
pub unsafe fn exit_win64_thread(code: u32) -> ! {
    unsafe { aluminos_win64_exit(code) }
}

/// # Safety
/// Current GS belongs to an admitted CPU or the active Win64 task.
pub unsafe fn with_kernel_gs<R>(f: impl FnOnce(u64) -> R) -> R {
    let teb = unsafe { aluminos_win64_read_teb() };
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
    mov r14,cr2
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
    jz aluminos_x86_pf_fatal
    add rsp,8
    iretq
.section .rodata
.balign 4
.Lpf_mxcsr:
    .long 0x1f80
"#, size = const core::mem::size_of::<Win64TrapFrame>());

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
    extern "win64" fn sum(a: u64, b: u64, c: u64, d: u64) -> u64 {
        a + 10 * b + 100 * c + 1000 * d
    }
    extern "win64" fn exit(code: u64, _: u64, _: u64, _: u64) -> u64 {
        unsafe { exit_win64_thread(code as u32) }
    }
    extern "win64" fn nested(_: u64, _: u64, _: u64, _: u64) -> u64 {
        unsafe {
            with_kernel_gs(|teb| {
                call_win64_callback(exit as *const () as u64, 37, 0, 0, 0, teb);
                99
            })
        }
    }
    let mut teb = [0u64; 8];
    let base = teb.as_mut_ptr() as u64;
    let original = unsafe { aluminos_win64_read_teb() };
    let restore = RestoreGs(original);
    let sum = unsafe { call_win64_entry(sum as *const () as u64, 1, 2, 3, 4, base) };
    let code = unsafe { call_win64_with_exit(nested as *const () as u64, 0, 0, 0, 0, base) };
    assert_eq!(unsafe { aluminos_win64_read_teb() }, 0);
    drop(restore);
    assert_eq!(sum, 4321);
    assert_eq!(code, 37);
    assert_eq!(teb[7], 0);
    assert_eq!(ALUMINOS_WIN64_GS_ACTIVE.load(Ordering::Acquire), 0);
}
