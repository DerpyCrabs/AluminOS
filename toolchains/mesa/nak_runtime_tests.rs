// SPDX-License-Identifier: MIT
use crate::runtime::{DebugFlags, panic::catch_unwind};
#[test]
fn flags_freeze_on_first_use() {
    let flags = DebugFlags::new();
    assert!(!flags.configure(128));
    assert!(flags.configure(5));
    assert_eq!(flags.get(), 5);
    assert!(!flags.configure(2));
    assert_eq!(flags.get(), 5);
}
#[test]
fn caught_panic_drops_owned_state() {
    use core::sync::atomic::{AtomicUsize, Ordering};
    static DROPPED: AtomicUsize = AtomicUsize::new(0);
    struct Guard;
    impl Drop for Guard { fn drop(&mut self) { DROPPED.fetch_add(1, Ordering::SeqCst); } }
    assert_eq!(catch_unwind(|| 42), Ok(42));
    assert_eq!(catch_unwind(|| { let _guard = Guard; panic!("compiler failure"); }), Err(()));
    assert_eq!(DROPPED.load(Ordering::SeqCst), 1);
    assert_eq!(catch_unwind(|| 7), Ok(7));
}

#[test]
fn compiler_admits_gsp_shader_models_and_rejects_legacy() {
    let mut device = nak_bindings::nv_device_info::default();
    for sm in [20, 32, 50, 70, 74] {
        device.sm = sm;
        assert!(crate::api::nak_compiler_create(&device).is_null());
    }
    device.sm = 86;
    device.max_warps_per_mp = 48;
    let compiler = crate::api::nak_compiler_create(&device);
    assert!(!compiler.is_null());
    crate::api::nak_compiler_destroy(compiler);
}

#[test]
fn loop_weight_matches_host_float_behavior() {
    for depth in [0.0_f32, 1.0, 2.0, 3.0, 8.0, 20.0] {
        assert_eq!(crate::runtime::loop_weight(depth), 10_f32.powf((depth + 1.0).log2()) as u64);
    }
}

#[test]
fn compute_store_compiles_nonempty_native_code_deterministically() {
    unsafe extern "C" {
        fn aluminos_mesa_compile_store(device: *const nak_bindings::nv_device_info,
            address: u64, value: u32) -> *mut nak_bindings::nak_shader_bin;
    }
    let mut device = nak_bindings::nv_device_info::default();
    device.sm = 86;
    device.max_warps_per_mp = 48;
    let mut first = alloc::vec::Vec::new();
    for (i, value) in [0x12345678, 0x87654321, 0x12345678].into_iter().enumerate() {
        let binary = unsafe { aluminos_mesa_compile_store(&device, 0x200000, value) };
        assert!(!binary.is_null(), "NIR -> NAK compilation failed");
        let bin = unsafe { &*binary };
        assert!(!bin.code.is_null());
        assert!(bin.code_size > 0 && bin.code_size % 16 == 0);
        let code = unsafe { core::slice::from_raw_parts(bin.code.cast::<u8>(), bin.code_size as usize) }.to_vec();
        if i == 0 { first = code; }
        else if i == 1 { assert_ne!(first, code); }
        else { assert_eq!(first, code); }
        crate::api::nak_shader_bin_destroy(binary);
    }
    assert!(unsafe { aluminos_mesa_compile_store(&device, 3, 1) }.is_null());
    device.sm = 74;
    assert!(unsafe { aluminos_mesa_compile_store(&device, 0x200000, 1) }.is_null());
}
