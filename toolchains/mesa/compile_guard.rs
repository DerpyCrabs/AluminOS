// SPDX-License-Identifier: MIT
unsafe extern "C" {
    // Calls callback exactly once. Returns false only after catching its panic.
    // The callback may unwind; the platform must retain normal Rust destructors.
    fn aluminos_mesa_compile_guard(callback: unsafe extern "C-unwind" fn(*mut core::ffi::c_void),
                                  context: *mut core::ffi::c_void) -> bool;
}

pub fn catch_unwind<F: FnOnce() -> T + core::panic::UnwindSafe, T>(function: F) -> Result<T, ()> {
    struct State<F, T> { function: Option<F>, result: Option<T> }
    unsafe extern "C-unwind" fn invoke<F: FnOnce() -> T, T>(context: *mut core::ffi::c_void) {
        let state = unsafe { &mut *context.cast::<State<F, T>>() };
        state.result = Some(state.function.take().expect("compile callback called twice")());
    }
    let mut state = State { function: Some(function), result: None };
    if unsafe { aluminos_mesa_compile_guard(invoke::<F,T>, (&mut state as *mut State<F,T>).cast()) } {
        Ok(state.result.expect("compile callback not called"))
    } else { Err(()) }
}
