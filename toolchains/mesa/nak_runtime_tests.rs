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
    device.cls_compute = 0xc7c0;
    device.sm_smem_size_count = 6;
    device.sm_smem_sizes_kB[..6].copy_from_slice(&[0, 8, 16, 32, 64, 100]);
    unsafe extern "C" {
        fn aluminos_mesa_store_qmd(device: *const nak_bindings::nv_device_info,
            binary: *const nak_bindings::nak_shader_bin, program: u64,
            output: *mut core::ffi::c_void, size: usize) -> bool;
    }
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
        let program = (1u64 << 48) + 0x800;
        let mut qmd = [0xfeedbeefu32; 64];
        assert!(unsafe { aluminos_mesa_store_qmd(&device, binary, program, qmd.as_mut_ptr().cast(), 256) });
        // NVIDIA QMDV03_00 field positions, independent of NAK's bit-view writer.
        assert_eq!((qmd[18] >> 4) & 15, 3);
        assert_eq!(qmd[18] & 15, 0);
        assert_eq!(qmd[18] >> 16, 1);
        assert_eq!(qmd[19], 0x00010001);
        assert_eq!(qmd[12], 1);
        assert_eq!(qmd[13] & 0xffff, 1);
        assert_eq!(qmd[14] & 0xffff, 1);
        assert_eq!(u64::from(qmd[48]) | (u64::from(qmd[49] & 0x1ffff) << 32), program);
        assert_eq!((qmd[20] >> 8) & 0x1ff, u32::from(bin.info.num_gprs));
        let before = qmd;
        for (bad_program, size) in [(0,256),(program+1,256),(1<<49,256),(program,255)] {
            assert!(!unsafe { aluminos_mesa_store_qmd(&device, binary, bad_program, qmd.as_mut_ptr().cast(), size) });
            assert_eq!(qmd, before);
        }
        crate::api::nak_shader_bin_destroy(binary);
    }
    assert!(unsafe { aluminos_mesa_compile_store(&device, 3, 1) }.is_null());
    device.sm = 74;
    assert!(unsafe { aluminos_mesa_compile_store(&device, 0x200000, 1) }.is_null());
}
