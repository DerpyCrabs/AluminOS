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
    assert_eq!(b.pages.get(),0);assert_eq!(l.outstanding(),0);
    drop(l.retire_cached());assert_eq!(b.pages.get(),1);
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
    // The second wave reuses the retained backing from the first wave.
    let reused = 127.min(CACHE_ENTRIES);
    let allocated = 128 + 127 - reused;
    assert_eq!(l.outstanding(), 0);
    assert_eq!(b.pages.get(), allocated - 128.min(CACHE_ENTRIES));
    drop(l.retire_cached());
    assert_eq!(b.pages.get(), allocated);
}

#[test]
fn retired_backing_reuses_exact_pages_and_alignment_with_full_zeroing() {
    let b=Backend::new();let mut l=Ledger::<Pages,1>::default();
    let p=l.allocate_aligned(&b,4097,262144).unwrap();
    unsafe { p.as_ptr().write_bytes(0xa5,8192); l.free(p,4097).unwrap(); }
    assert_eq!(l.outstanding(),0);assert_eq!(b.pages.get(),0);
    assert_eq!(unsafe {l.free(p,4097)},Err(Error::Invalid));
    // Force any native preparation to fail: a successful identical geometry
    // allocation must reuse its retained owner, not merely reuse a VA number.
    b.fail.set(true);
    assert_eq!(l.allocate_aligned(&b,4096,262144),Err(Error::Exhausted));
    assert_eq!(l.allocate_aligned(&b,8192,4096),Err(Error::Exhausted));
    for requested in [8191,4097,8192] {
        let q=l.allocate_aligned(&b,requested,262144).unwrap();
        assert_eq!(q,p);assert_eq!(l.outstanding(),1);
        assert!(unsafe {std::slice::from_raw_parts(q.as_ptr(),8192)}.iter().all(|v|*v==0));
        assert_eq!(l.allocate_aligned(&b,requested,262144),Err(Error::Exhausted));
        let pin=l.pin(q.as_ptr() as usize,requested).unwrap().unwrap();
        assert_eq!(unsafe {l.free(q,requested)},Err(Error::Busy));
        l.unpin(pin).unwrap();
        unsafe {q.as_ptr().write_bytes(0xff,8192);l.free(q,requested).unwrap();}
    }
    drop(l.retire_cached());assert_eq!(b.pages.get(),1);
    drop(l.retire_cached());assert_eq!(b.pages.get(),1);
    assert_eq!(l.allocate_aligned(&b,8192,262144),Err(Error::Exhausted));
}

#[test]
fn entry_bound_evicts_oldest_without_consuming_live_capacity_or_aliasing() {
    let b=Backend::new();let mut l=Ledger::<Pages,{ CACHE_ENTRIES + 1 }>::default();
    let pointers=(0..CACHE_ENTRIES+1).map(|_|l.allocate(&b,PAGE_BYTES).unwrap()).collect::<Vec<_>>();
    for p in &pointers {unsafe {l.free(*p,PAGE_BYTES).unwrap();}}
    assert_eq!(l.outstanding(),0);assert_eq!(b.pages.get(),1);
    b.fail.set(true);
    let live=(0..CACHE_ENTRIES).map(|_|l.allocate(&b,PAGE_BYTES).unwrap()).collect::<Vec<_>>();
    assert_eq!(live,pointers[1..]); // FIFO retention, not reuse of the evicted owner.
    for (i,p) in live.iter().enumerate() {assert!(!live[..i].contains(p));}
    assert_eq!(l.allocate(&b,PAGE_BYTES),Err(Error::Exhausted));
    drop(l.retire_cached());assert_eq!(b.pages.get(),1); // Live owners are untouched.
    for p in live {unsafe {l.free(p,PAGE_BYTES).unwrap();}}
    drop(l.retire_cached());assert_eq!(b.pages.get(),CACHE_ENTRIES+1);
}

#[test]
fn byte_bound_and_oversized_owner_retire_while_live_pins_survive_cache_drain() {
    let b=Backend::new();let mut l=Ledger::<Pages,4>::default();
    let bytes=CACHE_BYTES/2+PAGE_BYTES;
    let first=l.allocate(&b,bytes).unwrap();let second=l.allocate(&b,bytes).unwrap();
    unsafe {l.free(first,bytes).unwrap();l.free(second,bytes).unwrap();}
    assert_eq!(b.pages.get(),1); // Two entries fit; their aggregate bytes do not.
    let large=l.allocate(&b,CACHE_BYTES+PAGE_BYTES).unwrap();
    unsafe {l.free(large,CACHE_BYTES+PAGE_BYTES).unwrap();}
    assert_eq!(b.pages.get(),2); // Oversized owners never enter the cache.
    let pinned=l.allocate(&b,1).unwrap();let pin=l.pin(pinned.as_ptr() as usize,1).unwrap().unwrap();
    drop(l.retire_cached());assert_eq!(b.pages.get(),3);assert_eq!(l.outstanding(),1);
    unsafe {pinned.as_ptr().write(9);assert_eq!(pinned.as_ptr().read(),9);}
    assert_eq!(unsafe {l.free(pinned,1)},Err(Error::Busy));l.unpin(pin).unwrap();
    unsafe {l.free(pinned,1).unwrap();}
    drop(l.retire_cached());assert_eq!(b.pages.get(),4);
}
