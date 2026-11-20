//! Allocator failure at the actual global ID admission, before service effects.
use aluminos_browser_services::{Error,IdMap};
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell};
thread_local!{static REJECT:Cell<bool>=const{Cell::new(false)};}
struct Allocator;
fn reject()->bool{REJECT.try_with(|flag|flag.replace(false)).unwrap_or(false)}
// SAFETY: untouched System contracts; one explicitly armed test-thread
// allocation fails. Rejection is disarmed before any assertion may allocate.
unsafe impl GlobalAlloc for Allocator{
    unsafe fn alloc(&self,layout:Layout)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(layout)}}}
    unsafe fn realloc(&self,p:*mut u8,layout:Layout,size:usize)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,layout,size)}}}
    unsafe fn dealloc(&self,p:*mut u8,layout:Layout){unsafe{System.dealloc(p,layout)}}
}
#[global_allocator]static ALLOCATOR:Allocator=Allocator;
#[test]
fn failed_reservation_preserves_identity_and_successful_insert_never_allocates(){
    let mut ids=IdMap::<u64>::default();REJECT.with(|flag|flag.set(true));
    let failed=ids.admit(1);let armed=REJECT.with(|flag|flag.replace(false));
    assert_eq!(failed,Err(Error::Other));assert!(!armed,"real allocator rejection required");
    assert!(ids.is_empty());assert_eq!(ids.native(1),None);
    // Same global ID is retryable: failed reservation committed no identity.
    ids.admit(1).unwrap();REJECT.with(|flag|flag.set(true));
    let inserted=ids.insert(1,17);let still_armed=REJECT.with(|flag|flag.replace(false));
    assert!(inserted.is_ok());assert!(still_armed,"insert allocated after admission");
    assert_eq!(ids.native(1),Some(17));assert_eq!(ids.cpp(17,true),Some(1));
    assert_eq!(ids.admit(1),Err(Error::Unsupported));ids.admit(2).unwrap();ids.insert(2,18).unwrap();
    assert_eq!(ids.cpp(18,true),Some(2));assert!(ids.is_empty());
}

#[test]
fn interleaved_body_fragments_are_totalled_until_each_request_finishes() {
    let mut ids = IdMap::default();
    for (cpp, native) in [(1, 30), (2, 15)] {
        ids.admit(cpp).unwrap();
        ids.insert(cpp, native).unwrap();
    }
    assert_eq!(ids.account_response(30, 1390, false), Some((1, 1390)));
    assert_eq!(ids.account_response(15, 42, false), Some((2, 42)));
    assert_eq!(ids.account_response(30, 2780, false), Some((1, 4170)));
    assert_eq!(ids.account_response(15, 0, true), Some((2, 42)));
    assert_eq!(ids.account_response(30, 0, true), Some((1, 4170)));
    assert_eq!(ids.cpp(30, false), None);
}
