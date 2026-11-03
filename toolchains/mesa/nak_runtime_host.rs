// SPDX-License-Identifier: MIT
// Host verification only: the guest must provide its own runtime hooks.
#[no_mangle]
pub unsafe extern "C" fn aluminos_mesa_log(bytes: *const u8, length: usize) {
    use std::io::Write;
    let message = unsafe { std::slice::from_raw_parts(bytes, length) };
    std::io::stderr().write_all(message).expect("Mesa diagnostic output");
}
#[no_mangle]
pub unsafe extern "C" fn aluminos_mesa_compile_guard(
    callback: unsafe extern "C-unwind" fn(*mut core::ffi::c_void), context: *mut core::ffi::c_void,
) -> bool {
    std::panic::catch_unwind(|| unsafe { callback(context) }).is_ok()
}
