//! Test-only exact System allocator, with thread-local ordinal rejection.
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell};
thread_local! {
    pub static ACTIVE:Cell<bool>=const{Cell::new(false)};
    pub static FAIL_AT:Cell<usize>=const{Cell::new(0)};
    pub static CALLS:Cell<usize>=const{Cell::new(0)};
}
struct Allocator;
fn reject()->bool {
    if !ACTIVE.try_with(Cell::get).unwrap_or(false) {return false;}
    CALLS.with(|v|v.set(v.get()+1));FAIL_AT.with(|v|{let n=v.get();if n==0 {false} else {v.set(n-1);n==1}})
}
// SAFETY: exact System forwarding; the chosen allocation alone returns null.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self,l:Layout)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(l)}}}
    unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,l,n)}}}
    unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)}}
}
#[global_allocator] static ALLOCATOR:Allocator=Allocator;
