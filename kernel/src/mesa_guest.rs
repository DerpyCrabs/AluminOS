//! Initial single-task compiler qualification, after native libc/TLS activation.
//! Only the NAK callback has an unwind-capable ABI; ordinary C service exports
//! retain their fatal-on-unwind barrier. Never schedule during cleanup.
#[cfg(any(not(target_arch="x86_64"), feature="test-smp", feature="test-browser"))]
compile_error!("Mesa compiler qualification requires the single-CPU x86 CXX image");

extern crate aluminos_mesa_native_nak;
use aluminos_mesa_native_bindings as bindings;
use alloc::boxed::Box;
use core::{ffi::c_void, sync::atomic::{AtomicBool, AtomicUsize, Ordering}};
use crate::{arch, personality_backend::NativeScheduler};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static PANICKING: AtomicBool = AtomicBool::new(false);
static BOTTOM: AtomicUsize = AtomicUsize::new(0);
static TOP: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn panicking() -> bool { PANICKING.load(Ordering::Acquire) }
pub(crate) fn panic_if_active() {
    if !ACTIVE.load(Ordering::Acquire) { return; }
    let sp = aluminos_scheduler::context::stack_pointer();
    if !arch::interrupt::is_foreground_context() || sp < BOTTOM.load(Ordering::Relaxed) || sp >= TOP.load(Ordering::Relaxed)
        || arch::runtime::host_mask_depth() != 0 || PANICKING.swap(true, Ordering::AcqRel) {
        crate::component_runtime::fatal("mesa-recursive-masked-or-wrong-stack");
    }
    let _ = unwinding::panic::begin_panic(Box::new("NAK compilation panic"));
    crate::component_runtime::fatal("mesa-unwind-returned");
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_mesa_log(bytes: *const u8, length: usize) {
    // Trusted compiler passes a live formatting buffer for this synchronous call.
    crate::cxx_guest::output(unsafe { core::slice::from_raw_parts(bytes, length) });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_mesa_compile_guard(
    callback: unsafe extern "C-unwind" fn(*mut c_void), context: *mut c_void,
) -> bool {
    if !arch::interrupt::is_foreground_context() || arch::runtime::host_mask_depth() != 0
        || BOTTOM.load(Ordering::Acquire) == 0 || ACTIVE.swap(true, Ordering::AcqRel) {
        crate::component_runtime::fatal("mesa-unqualified-or-nested-compile");
    }
    let result = unwinding::panic::catch_unwind(|| unsafe { callback(context) });
    let success = result.is_ok();
    drop(result);
    PANICKING.store(false, Ordering::Release);
    ACTIVE.store(false, Ordering::Release);
    success
}

unsafe extern "C" {
    fn aluminos_mesa_compile_store(device: *const bindings::nv_device_info, address: u64, value: u32)
        -> *mut bindings::nak_shader_bin;
    fn aluminos_mesa_store_qmd(device: *const bindings::nv_device_info,
        binary: *const bindings::nak_shader_bin, program: u64, output: *mut c_void, size: usize) -> bool;
}

pub(crate) fn run(scheduler: &'static NativeScheduler,
    #[cfg(feature="test-mesa-nvidia")] mut gpu:crate::nvidia_probe::RetainedDisplay) {
    #[cfg(feature="test-mesa-nvidia")]
    if let Err(error)=gpu.create_render_queue() {
        crate::cxx_guest::output(alloc::format!("AluminOS: MESA GPU initialization failed: {error:?}\n").as_bytes());
        panic!("Mesa retained GR create");
    }
    let (id, bottom, top) = scheduler.current_task_stack().expect("compiler task stack");
    BOTTOM.store(bottom, Ordering::Release);
    TOP.store(top, Ordering::Release);
    // Exercise the actual guest unwinder and a normal call after the failure.
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    struct DropProbe;
    impl Drop for DropProbe { fn drop(&mut self) { DROPS.fetch_add(1, Ordering::Relaxed); } }
    unsafe extern "C-unwind" fn fail(_: *mut c_void) {
        let _probe = DropProbe;
        panic!("intentional NAK boundary qualification");
    }
    unsafe extern "C-unwind" fn pass(_: *mut c_void) {}
    assert!(!unsafe { aluminos_mesa_compile_guard(fail, core::ptr::null_mut()) });
    assert_eq!(DROPS.load(Ordering::Relaxed), 1);
    assert!(unsafe { aluminos_mesa_compile_guard(pass, core::ptr::null_mut()) });
    let mut device = bindings::nv_device_info::default();
    // Offline compiler target for the A2000 probe. This does not discover a GPU.
    device.sm = 86;
    device.max_warps_per_mp = 48;
    device.cls_compute = 0xc7c0;
    device.sm_smem_size_count = 6;
    device.sm_smem_sizes_kB[..6].copy_from_slice(&[0, 8, 16, 32, 64, 100]);
    let mut first = alloc::vec::Vec::new();
    for (i, value) in [0x12345678, 0x87654321, 0x12345678].into_iter().enumerate() {
        let bin = unsafe { aluminos_mesa_compile_store(&device, 0x200000, value) };
        assert!(!bin.is_null(), "guest NIR -> NAK compile failed");
        let shader = unsafe { &*bin };
        assert!(shader.code_size > 0 && shader.code_size % 16 == 0 && !shader.code.is_null());
        let code = unsafe { core::slice::from_raw_parts(shader.code.cast::<u8>(), shader.code_size as usize) }.to_vec();
        if i == 0 { first = code; }
        else if i == 1 { assert_ne!(first, code); }
        else { assert_eq!(first, code); }
        let program = (1u64 << 48) + 0x800;
        let mut qmd = [0u32; 64];
        assert!(unsafe { aluminos_mesa_store_qmd(&device, bin, program, qmd.as_mut_ptr().cast(), 256) });
        assert_eq!((qmd[18] >> 4) & 15, 3);
        assert_eq!(u64::from(qmd[48]) | (u64::from(qmd[49] & 0x1ffff) << 32), program);
        assert_eq!(qmd[12], 1);
        assert_eq!(qmd[19], 0x00010001);
        unsafe { bindings::nak_shader_bin_destroy(bin); }
    }
    aluminos_mesa_native_nil::qualification::run();
    #[cfg(feature="test-mesa-nvidia")]
    {
        for serial in 1..=514 {assert_eq!(gpu.render_completion().expect("Mesa GR completion"),serial);}
        gpu.qualify_render_memory().expect("Mesa native memory resources");
        gpu.qualify_render_views().expect("Mesa GPU VA aliases");
        if let Err(error)=gpu.qualify_render_vram() {
            crate::cxx_guest::output(alloc::format!("AluminOS: MESA VRAM qualification failed: {error:?}\n").as_bytes());
            panic!("Mesa native VRAM roundtrip");
        }
        crate::mesa_gpu::qualify(&mut gpu);
        crate::mesa_gpu::qualify_desktop(&mut gpu);
        let stopped=gpu.shutdown().expect("Mesa GPU shutdown");
        assert!(stopped.reclaimed_buffers>0 && stopped.reclaimed_bytes>0);
        crate::cxx_guest::output(b"AluminOS: MESA-GPU owner=retained tls=active gr=514 memory=12 nvkmd=pdev-budget-recreate exec=batch-split-wrap-readback engines=gr-compute-copy va=nvkmd-alias-rebind-reuse vram=nvkmd-roundtrip-fetch-release sync=binary-timeout-wake-reset shutdown=verified vulkan=scanout\n");
    }
    assert_eq!(scheduler.current_id(), id);
    BOTTOM.store(0, Ordering::Release);
    TOP.store(0, Ordering::Release);
    crate::cxx_guest::output(b"AluminOS: MESA compiler=nak sm=86 store-variants=3 qmd-version=3 program-address-bits=49 deterministic=true unwind-drops=1 nil=linear-tiled-mips-copy-recovery gpu-executed=false\n");
}
