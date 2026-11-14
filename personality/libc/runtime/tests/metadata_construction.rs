//! Production-capacity metadata must not depend on constructor stack elision.
use aluminos_libc_native_runtime::{activation::*, memory::Ledger, native::*};
use std::{ffi::{c_char, c_void}, ptr};
mod support;
use support::{Backend, Pages};

unsafe extern "C" fn allocate(_: usize) -> *mut c_void { panic!("libc allocator must not construct metadata") }
unsafe extern "C" fn free(_: *mut c_void) { panic!("libc allocator must not free metadata") }

#[test]
fn production_capacity_constructs_on_small_stack() {
    // Bound the retained value independently of optimizer copy elision. Debug
    // constructors may keep several small return-value temporaries alive.
    assert!(std::mem::size_of::<Runtime<Backend, 128, 8192, 64>>() < 32 * 1024);
    std::thread::Builder::new().stack_size(512 * 1024).spawn(|| {
        let backend = Box::leak(Box::new(Backend::new()));
        let argument = Box::leak(Box::new(*b"entry\0"));
        let argv = Box::leak(Box::new([argument.as_mut_ptr().cast::<c_char>(), ptr::null_mut()]));
        let envp = Box::leak(Box::new([ptr::null_mut()]));
        // Same F/M/T as kernel::application_runtime, including all three memory
        // owner tables and their address indexes, not merely a small mock array.
        let runtime = unsafe { Runtime::<Backend, 128, 8192, 64>::new(backend, Config {
            startup: Startup { argc: 1, argv: argv.as_mut_ptr(), envc: 0, envp: envp.as_mut_ptr() },
            cwd: b"/", fini: &[], allocator: Allocator { allocate, free },
            stat: StatPolicy { volumes: &[StorageDevice { storage: 2, device: 91 }],
                principal: Principal { uid: 12, gid: 34 }, block_size: 4096,
                read_mode: 0o444, write_mode: 0o200, execute_mode: 0o100, diagnostic_device: 92 },
        }, [None, None, None]) }.unwrap();
        drop(runtime);
        let mut ledger = Ledger::<Pages, 8192>::try_new().unwrap();
        assert_eq!(ledger.outstanding(), 0);
        let pointer = ledger.allocate(backend, 1).unwrap();
        assert_eq!(ledger.outstanding(), 1);
        unsafe { ledger.free(pointer, 1) }.unwrap();
        drop(ledger.retire_cached());
        assert_eq!(backend.pages.get(), 1);
    }).unwrap().join().unwrap();
}

#[test]
fn impossible_metadata_reservation_is_fallible() {
    assert!(matches!(Ledger::<Pages, {usize::MAX}>::try_new(), Err(Error::Exhausted)));
}
