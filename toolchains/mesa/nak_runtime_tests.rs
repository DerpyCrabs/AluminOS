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
