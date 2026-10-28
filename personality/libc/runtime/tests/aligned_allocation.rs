//! Synthetic owned leases, not evidence of real aligned native mappings.
use aluminos_libc_native_runtime::{memory::*,native::*};
mod support;
use support::*;
#[test]
fn aligned_allocation_preserves_exact_size_zeroing_and_pins() {
    let b=Backend::new();let mut l=Ledger::<Pages,2>::default();
    let p=l.allocate_aligned(&b,4097,262144).unwrap();
    assert_eq!(b.aligned_request.get(),Some((2,64)));
    assert_eq!(p.as_ptr() as usize%262144,0);
    assert!(unsafe {std::slice::from_raw_parts(p.as_ptr(),8192)}.iter().all(|v|*v==0));
    assert_eq!(unsafe {l.free(p,8192)},Err(Error::Invalid));
    assert_eq!(l.pin(p.as_ptr() as usize+4096,2),Err(Error::Invalid));
    let pin=l.pin(p.as_ptr() as usize,4097).unwrap().unwrap();
    assert_eq!(unsafe {l.free(p,4097)},Err(Error::Busy));
    l.unpin(pin).unwrap();unsafe {l.free(p,4097)}.unwrap();
    assert_eq!(b.pages.get(),1);assert_eq!(l.outstanding(),0);
    assert_eq!(unsafe {l.free(p,4097)},Err(Error::Invalid));
}
#[test]
fn invalid_alignment_and_size_do_not_reach_backend() {
    let b=Backend::new();let mut l=Ledger::<Pages,1>::default();
    for alignment in [0,1,2048,4095,4097,12288] {
        assert_eq!(l.allocate_aligned(&b,4096,alignment),Err(Error::Invalid));
    }
    assert_eq!(l.allocate_aligned(&b,0,4096),Err(Error::Invalid));
    assert_eq!(l.allocate_aligned(&b,usize::MAX,4096),Err(Error::Overflow));
    assert_eq!(b.aligned_request.get(),None);assert_eq!(l.outstanding(),0);
}
#[test]
fn malformed_lease_is_rejected_and_slot_remains_available() {
    let b=Backend::new();let mut l=Ledger::<Pages,1>::default();
    b.bad_alignment.set(true);
    assert_eq!(l.allocate_aligned(&b,4096,262144),Err(Error::Io));
    assert_eq!(l.outstanding(),0);assert_eq!(b.pages.get(),1);
    b.bad_alignment.set(false);b.bad_size.set(true);
    assert_eq!(l.allocate_aligned(&b,4096,262144),Err(Error::Io));
    assert_eq!(l.outstanding(),0);assert_eq!(b.pages.get(),2);
    b.bad_size.set(false);let p=l.allocate_aligned(&b,1,262144).unwrap();
    assert_eq!(l.allocate_aligned(&b,1,262144),Err(Error::Exhausted));
    unsafe {l.free(p,1)}.unwrap();
}
#[test]
fn ordinary_allocation_remains_page_aligned_and_backend_failure_has_no_owner() {
    let b=Backend::new();let mut l=Ledger::<Pages,1>::default();
    b.fail.set(true);assert_eq!(l.allocate_aligned(&b,1,262144),Err(Error::Exhausted));
    assert_eq!(l.outstanding(),0);b.fail.set(false);
    let p=l.allocate(&b,1).unwrap();assert_eq!(b.aligned_request.get(),Some((1,1)));
    unsafe {l.free(p,1)}.unwrap();
}
#[test]
fn pinned_owner_keeps_slot_across_other_owner_retirement_and_reuse() {
    let b=Backend::new();let mut l=Ledger::<Pages,128>::default();
    let mut pointers=Vec::new();
    for _ in 0..128 {pointers.push(l.allocate(&b,4097).unwrap());}
    let kept=pointers[63];let pin=l.pin(kept.as_ptr() as usize+5,16).unwrap().unwrap();
    for i in (0..128).filter(|i|*i!=63) {unsafe{l.free(pointers[i],4097)}.unwrap();}
    for i in (0..128).filter(|i|*i!=63) {pointers[i]=l.allocate(&b,4097).unwrap();}
    assert_eq!(unsafe{l.free(kept,4097)},Err(Error::Busy));
    assert_eq!(l.pin(kept.as_ptr() as usize+4096,2),Err(Error::Invalid));
    l.unpin(pin).unwrap();
    for p in pointers {unsafe{l.free(p,4097)}.unwrap();}
    assert_eq!(l.outstanding(),0);assert_eq!(b.pages.get(),255);
}
