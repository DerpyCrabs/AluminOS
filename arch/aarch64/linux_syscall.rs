//! Stub Linux x86_64 syscall interface on aarch64.

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct LinuxSyscallFrame {
    pub rax: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub r10: u64,
    pub r8: u64,
    pub r9: u64,
    pub rcx: u64,
    pub r11: u64,
    pub rsp: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub mxcsr: u32,
    pub _pad: u32,
    pub _pad2: u64,
    pub xmm: [[u64; 2]; 16],
}

pub fn is_supported() -> bool {
    false
}

pub fn install_handlers(
    _dispatch: extern "C" fn(&mut LinuxSyscallFrame) -> i64,
    _lookup_kstack: extern "C" fn(u64, u64) -> u64,
    _lookup_preempt_kstack: extern "C" fn(u64, u64) -> u64,
) {
}

pub fn clear_handlers() {}

pub fn update_fast_cache(
    _cpu: usize,
    _fs_base: u64,
    _stack_lo: u64,
    _stack_hi: u64,
    _kstack_top: u64,
    _pid: i32,
    _tid: i32,
) {
}

pub fn invalidate_fast_cache(_fs_base: u64, _stack_lo: u64) {}

pub fn install_pf_handler(
    _handler: extern "C" fn(u64, u64, u64, u64, u64, u64) -> u64,
) {
}

pub fn clear_pf_handler() {}

pub fn read_fs_base() -> u64 {
    0
}

pub fn write_fs_base(_val: u64) {}

/// # Safety
/// Unavailable on aarch64.
pub unsafe fn enter_entry(
    _entry: u64,
    _user_sp: u64,
    _fs_base: u64,
    _enter_rsp_slot: &core::sync::atomic::AtomicU64,
) -> i32 {
    -1
}

/// # Safety
/// Unavailable on aarch64.
pub unsafe fn enter_clone_child(
    _frame: &LinuxSyscallFrame,
    _fs_base: u64,
    _enter_rsp_slot: &core::sync::atomic::AtomicU64,
) -> i32 {
    -1
}

/// # Safety
/// Unavailable on aarch64.
pub unsafe fn exit_thread(_exit_code: i32, _enter_rsp: u64) -> ! {
    panic!("Linux x86_64 execution is unavailable on aarch64")
}
