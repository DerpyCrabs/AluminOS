macro_rules! win64_fn {
    ($($vis:vis fn $name:ident ($($arg:ident : $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block)*) => {
        $($vis extern "C" fn $name ($($arg : $ty),*) $(-> $ret)? $body)*
    };
}
pub(crate) use win64_fn;

macro_rules! win64_fn_ty {
    (($($ty:ty),* $(,)?) -> $ret:ty) => {
        extern "C" fn($($ty),*) -> $ret
    };
}
pub(crate) use win64_fn_ty;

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
impl Win64TrapFrame {
    pub fn instruction_exception(&self) -> Option<(u32, u64)> {
        None
    }
    pub fn redirect_to_exit(&mut self, _stack: Option<(u64, u64)>, _code: u32, _exit: u64) {}
}
pub fn install_pf_handler(_handler: extern "C" fn(&mut Win64TrapFrame) -> u64) {}
pub fn clear_pf_handler() {}
pub fn is_supported() -> bool {
    false
}
pub fn processor_feature_present(_feature: u32) -> bool {
    false
}
pub fn current_teb_raw() -> u64 { 0 }
pub fn with_kernel_gs<R>(f: impl FnOnce(u64) -> R) -> R {
    f(0)
}
pub fn exit_win64_thread(_code: u32) -> ! {
    panic!("Win64 execution is unavailable on aarch64")
}
pub fn call_win64_entry(_entry: u64, _args: [u64; 8], _teb: u64) -> u64 { 0 }
pub fn call_win64_callback(
    _entry: u64,
    _arg0: u64,
    _arg1: u64,
    _arg2: u64,
    _arg3: u64,
    _teb_va: u64,
) -> u64 {
    0
}
pub fn call_win64_with_exit(
    _entry: u64,
    _arg0: u64,
    _arg1: u64,
    _arg2: u64,
    _arg3: u64,
    _teb_va: u64,
) -> u32 {
    0
}

pub fn alloc_sysv_int_thunk(_sysv_target: u64, _arg_count: u8) -> Option<u64> {
    None
}

pub fn reset_sysv_thunks() {}

pub fn abort_thunk_addr() -> u64 {
    0
}

pub fn install_seh_handlers(
    _raise: extern "C" fn(u32, u32, u32, u64, *mut u8),
    _unwind_ex: extern "C" fn(u64, u64, u64, u64, u64, *mut u8),
) {}

pub fn clear_seh_handlers() {}

pub fn capture_context_addr() -> u64 {
    0
}

pub fn raise_exception_addr() -> u64 {
    0
}

pub fn rtl_unwind_ex_addr() -> u64 {
    0
}

pub fn rtl_unwind_addr() -> u64 {
    0
}

pub fn aluminos_win64_restore_context(_ctx: *const u8) -> ! {
    panic!("Win64 execution is unavailable on aarch64")
}

pub fn aluminos_win64_call_seh_handler(
    _handler: u64,
    _exc_rec: u64,
    _establisher_frame: u64,
    _ctx: u64,
    _dispatcher_ctx: u64,
) -> i32 {
    1
}

pub fn aluminos_win64_call_consolidate(_cb: u64, _exc_rec: u64) -> u64 {
    0
}
