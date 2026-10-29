//! Focused real owned-memory ledger check; no foreign engine or benchmark entry.
use crate::personality_backend::Backend;
use aluminos_libc_native_runtime::{activation::Runtime, memory::Ledger};
use aluminos_native_services::{Error, NativeServices, Result};
use core::{ffi::c_void,fmt::Arguments,ptr};
unsafe extern "C" {
    fn aluminos_libc_v1_AnonReserve(size: usize, alignment: usize, out: *mut *mut c_void) -> i32;
    fn aluminos_libc_v1_AnonCommit(pointer: *mut c_void, size: usize) -> i32;
    fn aluminos_libc_v1_AnonRelease(pointer: *mut c_void, size: usize) -> i32;
}

pub fn run<const F:usize,const M:usize,const T:usize>(backend:&Backend,runtime:&Runtime<Backend,F,M,T>,mut emit:impl FnMut(Arguments<'_>))->Result<()> {
    emit(format_args!("AluminOS: OWNER-LEDGER BEGIN v=1 live=64 vm=32"));
    let mut ledger=Ledger::<<Backend as NativeServices>::Pages,64>::default();
    let mut pointers=[ptr::NonNull::<u8>::dangling();64];
    for p in &mut pointers { *p=ledger.allocate(backend,4097)?; }
    let pin=ledger.pin(pointers[31].as_ptr() as usize+4,4)?.ok_or(Error::Io)?;
    // SAFETY: no accesses remain; the bookkeeping pin must reject retirement.
    assert_eq!(unsafe{ledger.free(pointers[31],4097)},Err(Error::Busy));
    for (i,p) in pointers.iter_mut().enumerate() {
        if i==31 {continue;}
        // SAFETY: exclusive real owned allocation; read/write ends before exact
        // release. No task or foreign pointer has been given this test storage.
        unsafe {
            assert_eq!(p.as_ptr().read_volatile(),0);
            p.as_ptr().add(4096).write_volatile(0xa5);
            assert_eq!(p.as_ptr().add(4096).read_volatile(),0xa5);
            ledger.free(*p,4097)?;
        }
        *p=ledger.allocate(backend,4097)?;
        // SAFETY: newly acquired zeroed owned range covers the checked byte.
        assert_eq!(unsafe{p.as_ptr().add(4096).read_volatile()},0);
    }
    // SAFETY: no accesses remain; the bookkeeping pin must reject retirement.
    assert_eq!(unsafe{ledger.free(pointers[31],4097)},Err(Error::Busy));
    ledger.unpin(pin)?;
    for p in pointers {
        // SAFETY: all accesses ended; no live pin remains. Wrong size must not
        // consume ownership; exact release then retires that same live owner.
        unsafe { assert_eq!(ledger.free(p,8192),Err(Error::Invalid));ledger.free(p,4097)?; }
    }
    assert_eq!(ledger.outstanding(),0);
    emit(format_args!("AluminOS: OWNER-LEDGER ANON PASS zero=true pinned=true reuse=63 exact=true"));
    let mut views=[ptr::null_mut::<c_void>();32];
    // SAFETY: every output belongs to this stack, views are real private owned
    // mappings, and no pointer escapes. Mismatch waits return synchronously;
    // protection/unmap occur only after accesses and pinning have ended.
    unsafe {
        for p in &mut views {
            assert_eq!(runtime.vm_map(ptr::null_mut(),4096,3,0x22,-1,0,p),0);
            assert_eq!((*p).cast::<i32>().read_volatile(),0);
            assert_eq!(runtime.futex_wait((*p).cast(),1,ptr::null()),11);
            assert_eq!(runtime.futex_wake((*p).cast(),true),0);
        }
        for p in views {
            assert_eq!(runtime.vm_unmap(p,8192),22);
            assert_eq!(runtime.vm_protect(p,4096,1),0);
            assert_eq!(p.cast::<u8>().read_volatile(),0);
            assert_eq!(runtime.vm_protect(p,4096,3),0);
            assert_eq!(runtime.vm_unmap(p,4096),0);
            assert_eq!(runtime.vm_unmap(p,4096),22);
        }
        let mut p=ptr::null_mut();
        assert_eq!(runtime.anon_allocate(4097,&mut p),0);
        assert_eq!(runtime.futex_wait(p.cast(),1,ptr::null()),11);
        assert_eq!(runtime.futex_wake(p.cast(),false),0);
        assert_eq!(runtime.anon_free(p,8192),22);
        assert_eq!(runtime.anon_free(p,4097),0);
    }
    emit(format_args!("AluminOS: OWNER-LEDGER VM PASS mismatch-unpins=true protect=true exact=true"));
    // SAFETY: actual production C exports return an affine reservation. Only
    // successful committed extents are read/written; hole wake must reject
    // before reference construction. All users end before exact release.
    unsafe {
        let mut p = ptr::null_mut();
        assert_eq!(aluminos_libc_v1_AnonReserve(64 * 1024 * 1024, 256 * 1024 * 1024, &mut p), 0);
        assert_eq!(p as usize % (256 * 1024 * 1024), 0);
        assert_eq!(runtime.futex_wake(p.cast(), false), 22);
        assert_eq!(aluminos_libc_v1_AnonCommit(p, 65536), 0);
        assert_eq!(p.cast::<u8>().read_volatile(), 0);
        p.cast::<u8>().write_volatile(0x53);
        let next = p.cast::<u8>().add(65536).cast::<c_void>();
        assert_eq!(runtime.futex_wake(next.cast(), false), 22);
        assert_eq!(aluminos_libc_v1_AnonCommit(p, 4096), 22);
        assert_eq!(aluminos_libc_v1_AnonCommit(next, 4096), 0);
        assert_eq!(next.cast::<u8>().read_volatile(), 0);
        assert_eq!(p.cast::<u8>().read_volatile(), 0x53);
        assert_eq!(runtime.futex_wait(next.cast(), -1, ptr::null()), 11);
        assert_eq!(runtime.futex_wake(next.cast(), false), 0);
        assert_eq!(aluminos_libc_v1_AnonRelease(p, 4096), 22);
        assert_eq!(aluminos_libc_v1_AnonRelease(p, 64 * 1024 * 1024), 0);
        assert_eq!(aluminos_libc_v1_AnonRelease(p, 64 * 1024 * 1024), 22);
    }
    emit(format_args!("AluminOS: OWNER-LEDGER RESERVATION PASS exports=true holes=rejected zero=true preserved=true pins=retired exact=true"));
    Ok(())
}
