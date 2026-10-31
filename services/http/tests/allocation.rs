//! Actual fallible allocator admission, isolated to this host test executable.
use aluminos_http::{client::{Limits,Request},worker::{Destination,Rejection,Supervisor,Work}};
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell};
thread_local! { static FAIL_AFTER: Cell<Option<usize>> = const { Cell::new(None) }; }
fn reject() -> bool {
    FAIL_AFTER.try_with(|flag| match flag.get() {
        Some(0) => { flag.set(None); true }
        Some(n) => { flag.set(Some(n-1)); false }
        None => false,
    }).unwrap_or(false)
}
struct Allocator;
// SAFETY: delegates every admitted allocation to System with its exact layout;
// only this test thread's explicitly selected allocation returns null.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self,layout:Layout)->*mut u8 {
        if reject() { return std::ptr::null_mut(); }
        // SAFETY: caller supplies GlobalAlloc's valid Layout.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self,pointer:*mut u8,layout:Layout) {
        // SAFETY: admitted allocations belong to System, with matching Layout.
        unsafe { System.dealloc(pointer,layout) }
    }
    unsafe fn realloc(&self,pointer:*mut u8,layout:Layout,size:usize)->*mut u8 {
        if reject() { return std::ptr::null_mut(); }
        // SAFETY: caller retains the valid System allocation on null; otherwise
        // System performs the matching layout/size transition.
        unsafe { System.realloc(pointer,layout,size) }
    }
}
#[global_allocator] static ALLOCATOR:Allocator=Allocator;
fn work() -> Work {
    Work { destination: Destination::Resolve { server_name:"example.test".into(),authority:b"example.test".to_vec(),port:443,dns_server:[10,0,2,2] },
        request:Request {method:b"POST".to_vec(),path:b"/".to_vec(),headers:vec![],body:vec![7;129]},roots:vec![],
        limits:Limits {timeout_ms:100,max_polls:10,max_body:usize::MAX} }
}
#[test]
fn each_metadata_growth_allocation_failure_returns_exact_unaccepted_work() {
    // input queue, terminal reservation, then accepted-entry storage all grow.
    for failing_allocation in 0..3 {
        let mut supervisor=Supervisor::new(1,1,1).unwrap();
        let first=supervisor.submit(work()).unwrap_or_else(|_| panic!("initial admission"));
        let input=work(); let pointer=input.request.body.as_ptr();
        FAIL_AFTER.set(Some(failing_allocation));
        let result=supervisor.submit(input);
        let remaining=FAIL_AFTER.replace(None);
        assert_eq!(remaining,None,"selected real allocator call reached");
        let rejected=result.err().expect("allocation failure rejects admission");
        assert_eq!(rejected.reason,Rejection::Capacity);
        assert_eq!(rejected.value.request.body.as_ptr(),pointer);
        assert_eq!(supervisor.active(),1); assert_eq!(supervisor.pending(),1);
        let next=supervisor.submit(rejected.value).unwrap_or_else(|_| panic!("retry admission"));
        assert!(next.get()>first.get()); assert_eq!(supervisor.active(),2);
        supervisor.shutdown();
        let mut keys=Vec::new();
        while let Some(delivery)=supervisor.take_completion() {
            keys.push(delivery.completion().key); assert!(supervisor.complete_delivery(delivery).is_ok());
        }
        assert_eq!(keys,vec![first,next]); assert!(supervisor.retired());
    }
}
#[test]
fn serializer_allocation_failure_preserves_borrowed_input_and_parser_is_terminal() {
    let input=work(); let pointer=input.request.body.as_ptr();
    FAIL_AFTER.set(Some(0));
    let result=aluminos_http::request(&input.request.method,&input.request.path,b"example.test",&[],&input.request.body);
    FAIL_AFTER.set(None);
    assert_eq!(result,Err(aluminos_http::Error::Limit));
    assert_eq!(input.request.body.as_ptr(),pointer); assert_eq!(input.request.body,vec![7;129]);
    let mut parser=aluminos_http::Response::new(usize::MAX,false);
    FAIL_AFTER.set(Some(0));
    let result=parser.feed(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
    FAIL_AFTER.set(None);
    assert_eq!(result,Err(aluminos_http::Error::Limit));
    assert_eq!(parser.feed(b""),Err(aluminos_http::Error::Failed)); assert!(!parser.complete());
}
#[test]
fn grown_admission_reserves_every_terminal_before_worker_shutdown() {
    let mut supervisor=Supervisor::new(1,1,1).unwrap();
    let keys:Vec<_>=(0..130).map(|_| supervisor.submit(work()).unwrap_or_else(|_| panic!("admission"))).collect();
    FAIL_AFTER.set(Some(0));
    supervisor.shutdown();
    let remaining=FAIL_AFTER.replace(None);
    assert_eq!(remaining,Some(0),"shutdown uses already reserved terminal storage");
    let mut delivered=Vec::new();
    while let Some(delivery)=supervisor.take_completion() {
        delivered.push(delivery.completion().key);
        assert!(supervisor.complete_delivery(delivery).is_ok());
    }
    assert_eq!(delivered,keys); assert!(supervisor.retired());
}
