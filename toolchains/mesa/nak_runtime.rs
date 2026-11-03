// SPDX-License-Identifier: MIT
//! Required native services. Missing platform hooks remain link errors.
use core::sync::atomic::{AtomicU32, Ordering};

pub struct DebugFlags(AtomicU32);
impl DebugFlags {
    const SEALED: u32 = 1 << 31;
    pub const fn new() -> Self { Self(AtomicU32::new(0)) }
    pub fn configure(&self, flags: u32) -> bool {
        if flags & !0x7f != 0 { return false; }
        self.0.fetch_update(Ordering::AcqRel, Ordering::Acquire, |old|
            (old & Self::SEALED == 0).then_some(flags)).is_ok()
    }
    pub fn get(&self) -> u32 {
        self.0.fetch_or(Self::SEALED, Ordering::AcqRel) & !Self::SEALED
    }
}

unsafe extern "C" {
    fn aluminos_mesa_log(bytes: *const u8, length: usize);
    // Calls callback exactly once. Returns false only after catching its panic.
    // The callback may unwind; the platform must retain normal Rust destructors.
    fn aluminos_mesa_compile_guard(callback: unsafe extern "C-unwind" fn(*mut core::ffi::c_void),
                                  context: *mut core::ffi::c_void) -> bool;
}

pub fn log(args: core::fmt::Arguments<'_>) { print(args, true); }

pub fn print(args: core::fmt::Arguments<'_>, newline: bool) {
    use core::fmt::Write;
    let mut message = alloc::string::String::new();
    message.write_fmt(args).expect("format Mesa diagnostic");
    if newline { message.push('\n'); }
    unsafe { aluminos_mesa_log(message.as_ptr(), message.len()) };
}

pub mod panic {
    pub fn catch_unwind<F: FnOnce() -> T + core::panic::UnwindSafe, T>(function: F) -> Result<T, ()> {
        struct State<F, T> { function: Option<F>, result: Option<T> }
        unsafe extern "C-unwind" fn invoke<F: FnOnce() -> T, T>(context: *mut core::ffi::c_void) {
            let state = unsafe { &mut *context.cast::<State<F, T>>() };
            state.result = Some(state.function.take().expect("compile callback called twice")());
        }
        let mut state = State { function: Some(function), result: None };
        if unsafe { super::aluminos_mesa_compile_guard(invoke::<F,T>, (&mut state as *mut State<F,T>).cast()) } {
            Ok(state.result.expect("compile callback not called"))
        } else { Err(()) }
    }
}

// These are the C math functions also used by std's floating-point methods.
unsafe extern "C" { fn powf(x: f32, y: f32) -> f32; fn log2f(x: f32) -> f32; }
pub fn loop_weight(depth: f32) -> u64 {
    unsafe { powf(10.0, log2f(depth + 1.0)) as u64 }
}
