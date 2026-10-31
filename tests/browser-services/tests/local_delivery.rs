//! Actual kernel local-capture implementation with a native-owner state shim.
//! Real route/ledger, callback ABI and executor Task; this does not model pixels.
extern crate alloc;
use aluminos_derp::{connection::ConnectionGeneration as Generation,local::{Decision,Delivery,Output}};
use aluminos_derp_desktop::web_route::Route;
use aluminos_filesystem::{Filesystem,RamFilesystem};
use aluminos_http::client::Request;
use aluminos_browser_runtime::BrowserTask;
use std::cell::{Cell,RefCell};
use std::alloc::{GlobalAlloc,Layout,System};
thread_local!{
    static HEADER_FIELDS:Cell<usize>=const{Cell::new(1)};
    static HEADER_STATUS:Cell<u32>=const{Cell::new(200)};
    static VERBOSE:Cell<bool>=const{Cell::new(true)};
    static TRACES:RefCell<Vec<(String,usize)>>=const{RefCell::new(Vec::new())};
    static NATIVE:Cell<bool>=const{Cell::new(false)};
    static CANCEL_IN_BODY:Cell<bool>=const{Cell::new(false)};
    static STATE:RefCell<Option<State>>=const{RefCell::new(None)};
    static EVENTS:RefCell<Vec<(u64,u32,Vec<u8>)>>=const{RefCell::new(Vec::new())};
    static FAIL_AT:Cell<usize>=const{Cell::new(0)};
}
struct Allocator;
fn reject()->bool{FAIL_AT.try_with(|flag|{let count=flag.get();if count==0{return false;}flag.set(count-1);count==1}).unwrap_or(false)}
// SAFETY: exact System pointer/layout forwarding; a single armed allocation
// fails on this test thread, while deallocation always retains its contract.
unsafe impl GlobalAlloc for Allocator{
    unsafe fn alloc(&self,layout:Layout)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(layout)}}}
    unsafe fn realloc(&self,p:*mut u8,layout:Layout,size:usize)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,layout,size)}}}
    unsafe fn dealloc(&self,p:*mut u8,layout:Layout){unsafe{System.dealloc(p,layout)}}
}
#[global_allocator]static ALLOCATOR:Allocator=Allocator;
struct State{route:Route<RamFilesystem>}
impl State{
    fn local_decision(&self,delivery:&Delivery)->Decision{self.route.decision(delivery)}
    fn local_complete(&mut self,delivery:Delivery){assert!(NATIVE.with(Cell::get));self.route.complete(delivery).unwrap();}
}
mod browser_diagnostics{pub fn verbose_diagnostics()->bool{super::VERBOSE.with(core::cell::Cell::get)}}
mod browser_guest{
    pub fn native_failure(value:core::fmt::Arguments){
        use super::*;assert!(!NATIVE.with(Cell::get));assert!(STATE.with(|state|state.try_borrow_mut().is_ok()));
        struct Fixed{bytes:[u8;512],len:usize}
        impl core::fmt::Write for Fixed{fn write_str(&mut self,text:&str)->core::fmt::Result{let end=self.len.checked_add(text.len()).ok_or(core::fmt::Error)?;let dest=self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;dest.copy_from_slice(text.as_bytes());self.len=end;Ok(())}}
        let mut fixed=Fixed{bytes:[0;512],len:0};FAIL_AT.with(|flag|assert_eq!(flag.replace(1),0));let formatted=core::fmt::write(&mut fixed,value);let remaining=FAIL_AT.with(|flag|flag.replace(0));assert_eq!(remaining,1,"dispatch formatting must not allocate");formatted.unwrap();let text=core::str::from_utf8(&fixed.bytes[..fixed.len]).unwrap().to_owned();let callbacks=EVENTS.with(|events|events.borrow().len());TRACES.with(|traces|traces.borrow_mut().push((text,callbacks)));
    }
}
mod browser_owner{
    use super::*;
    pub struct BrowserOwner;
    pub struct Mask(bool);
    impl Drop for Mask{fn drop(&mut self){NATIVE.with(|native|native.set(self.0));}}
    impl BrowserOwner{
        pub fn assert_owner(&self){}
        pub fn irq_mask(&self)->Mask{Mask(NATIVE.with(|native|native.replace(true)))}
        pub fn state<R>(&self,f:impl FnOnce(&mut State)->R)->R{let _mask=self.irq_mask();STATE.with(|state|f(state.borrow_mut().as_mut().unwrap()))}
        pub fn callbacks(&self)->aluminos_browser_services::Callbacks{aluminos_browser_services::Callbacks{headers,chunk,finish}}
    }
}
static OWNER:browser_owner::BrowserOwner=browser_owner::BrowserOwner;
#[path="../../../kernel/src/derp_local.rs"]mod actual;
unsafe extern "C" fn headers(cpp:u64,status:u32,fields:*const aluminos_browser_services::Header,count:usize){
    assert!(!NATIVE.with(Cell::get));assert_eq!(status,HEADER_STATUS.with(Cell::get));assert_eq!(count,HEADER_FIELDS.with(Cell::get));
    // SAFETY: the real capture retains this descriptor array through callback.
    let fields=unsafe{std::slice::from_raw_parts(fields,count)};if let Some(field)=fields.first(){assert_eq!(field.name.size,12);}
    EVENTS.with(|events|events.borrow_mut().push((cpp,status,vec![])));
}
unsafe extern "C" fn chunk(cpp:u64,bytes:aluminos_browser_services::Bytes){
    assert!(!NATIVE.with(Cell::get));
    // SAFETY: callback contract borrows the real capture-owned bytes.
    let body=unsafe{std::slice::from_raw_parts(bytes.data,bytes.size)};
    if CANCEL_IN_BODY.with(|flag|flag.replace(false)){
        let snapshot=body.to_vec();OWNER.state(|state|state.route.stop(Generation(1)));assert_eq!(body,snapshot);
        OWNER.state(|state|assert!(!state.route.retired(Generation(1))));
    }
    EVENTS.with(|events|events.borrow_mut().push((cpp,0,body.to_vec())));
}
unsafe extern "C" fn finish(cpp:u64,error:u32){assert!(!NATIVE.with(Cell::get));EVENTS.with(|events|events.borrow_mut().push((cpp,error,vec![])));}
fn initialize(){
    assert!(!NATIVE.with(Cell::get));HEADER_FIELDS.with(|count|count.set(1));HEADER_STATUS.with(|status|status.set(200));VERBOSE.with(|flag|flag.set(true));TRACES.with(|traces|traces.borrow_mut().clear());EVENTS.with(|events|events.borrow_mut().clear());CANCEL_IN_BODY.with(|flag|flag.set(false));
    let mut fs=RamFilesystem::new(1024);fs.create_dir("/library").unwrap();
    static ASSETS:&[(&str,&str,&[u8])]=&[("/index.html","text/html",b"owned-body")];
    let mut route=Route::new(aluminos_derp::native_backend::Library::new(fs,"/library",true).unwrap(),ASSETS).unwrap();route.activate(Generation(1)).unwrap();
    let req=Request{method:b"GET".to_vec(),path:b"/desktop".to_vec(),headers:vec![],body:vec![]};route.start(Generation(1),&req).unwrap();STATE.with(|state|*state.borrow_mut()=Some(State{route}));
}
fn take()->BrowserTask{OWNER.state(|state|{let delivery=state.route.take().unwrap().unwrap();actual::task(&OWNER,7,delivery).unwrap_or_else(|_|panic!("task capacity"))})}
fn invoke(task:BrowserTask){
    // SAFETY: authentic real capture is run and destroyed once, in FIFO order.
    unsafe{task.run.unwrap()(task.capture);task.destroy.unwrap()(task.capture);}
}
#[test]
fn actual_capture_runs_outside_native_borrow_and_retires_after_nested_cancel(){
    initialize();invoke(take());CANCEL_IN_BODY.with(|flag|flag.set(true));invoke(take());
    OWNER.state(|state|assert!(!state.route.retired(Generation(1))));invoke(take());
    OWNER.state(|state|assert!(state.route.retired(Generation(1))));
    EVENTS.with(|events|assert_eq!(*events.borrow(),vec![(7,200,vec![]),(7,0,b"owned-body".to_vec()),(7,6,vec![])]));TRACES.with(|traces|assert_eq!(traces.borrow().last(),Some(&("derp-local dispatch cpp=7 generation=1 key=1 finish=6".to_owned(),3))));
}
#[test]
fn actual_capture_rejection_returns_exact_lease_and_cancel_before_headers_skips_callback(){
    initialize();let task=take();let delivery={let _mask=OWNER.irq_mask();
        // SAFETY: executor rejected this authentic unadopted task unchanged.
        unsafe{actual::reclaim(task)}};let old=delivery.token();OWNER.state(|state|state.route.return_delivery(delivery).unwrap());
    let task=OWNER.state(|state|{let delivery=state.route.take().unwrap().unwrap();assert_ne!(delivery.token(),old);assert!(matches!(delivery.output(),Output::Headers{..}));let task=actual::task(&OWNER,7,delivery).unwrap_or_else(|_|panic!("capacity"));state.route.stop(Generation(1));task});
    invoke(task);assert!(EVENTS.with(|events|events.borrow().is_empty()));invoke(take());
    EVENTS.with(|events|assert_eq!(*events.borrow(),vec![(7,6,vec![])]));OWNER.state(|state|assert!(state.route.retired(Generation(1))));
}
#[test]
fn actual_capture_allocation_failure_returns_original_delivery_for_retry(){
    for allocation in [1,2]{
        initialize();let (key,token,result,remaining)=OWNER.state(|state|{
            let delivery=state.route.take().unwrap().unwrap();let key=delivery.key();let token=delivery.token();FAIL_AT.with(|flag|flag.set(allocation));
            let result=actual::task(&OWNER,7,delivery);let remaining=FAIL_AT.with(|flag|flag.replace(0));(key,token,result,remaining)
        });assert_eq!(remaining,0,"real allocation must fail");let delivery=match result{Err(delivery)=>delivery,Ok(_)=>panic!("capture allocation was not rejected")};assert_eq!(delivery.key(),key);assert_eq!(delivery.token(),token);assert!(EVENTS.with(|events|events.borrow().is_empty()));
        OWNER.state(|state|state.route.return_delivery(delivery).unwrap());invoke(take());invoke(take());invoke(take());OWNER.state(|state|assert_eq!(state.route.active(),0));
    }
}
#[test]
fn actual_chunk_allocation_failure_finishes_as_native_error_not_transport_or_success(){
    initialize();let mut fs=RamFilesystem::new(256*1024);fs.create_dir("/library").unwrap();fs.create_file("/library/media.wav").unwrap();fs.write("/library/media.wav",0,&vec![b'x';140000]).unwrap();static ASSETS:&[(&str,&str,&[u8])]=&[("/index.html","text/html",b"native frontend")];let mut route=Route::new(aluminos_derp::native_backend::Library::new(fs,"/library",true).unwrap(),ASSETS).unwrap();route.activate(Generation(1)).unwrap();route.start(Generation(1),&Request{method:b"GET".to_vec(),path:b"/api/media/media.wav".to_vec(),headers:vec![],body:vec![]}).unwrap();STATE.with(|state|*state.borrow_mut()=Some(State{route}));
    invoke(take());FAIL_AT.with(|flag|flag.set(1));let task=take();let remaining=FAIL_AT.with(|flag|flag.replace(0));assert_eq!(remaining,0);OWNER.state(|state|assert_eq!(state.route.active(),1));invoke(task);OWNER.state(|state|assert_eq!(state.route.active(),0));EVENTS.with(|events|assert_eq!(*events.borrow(),vec![(7,200,vec![]),(7,8,vec![])]));TRACES.with(|traces|assert_eq!(traces.borrow().last(),Some(&("derp-local dispatch cpp=7 generation=1 key=1 finish=8".to_owned(),2))));
}

#[test]
fn dispatch_receipts_are_after_real_callbacks_numeric_owned_and_quiet_when_not_verbose(){
    initialize();invoke(take());invoke(take());let finish=take();
    // SAFETY: authentic FIFO capture remains owned until the separate destructor below.
    unsafe{finish.run.unwrap()(finish.capture)};OWNER.state(|state|assert_eq!(state.route.active(),1));
    TRACES.with(|traces|assert_eq!(*traces.borrow(),vec![("derp-local dispatch cpp=7 generation=1 key=1 headers=200".to_owned(),1),("derp-local dispatch cpp=7 generation=1 key=1 finish=0".to_owned(),3)]));
    // SAFETY: the authentic task ran once; destroy exactly once after checking the retained lease.
    unsafe{finish.destroy.unwrap()(finish.capture)};OWNER.state(|state|assert_eq!(state.route.active(),0));
    initialize();VERBOSE.with(|flag|flag.set(false));invoke(take());invoke(take());invoke(take());assert!(TRACES.with(|traces|traces.borrow().is_empty()));EVENTS.with(|events|assert_eq!(events.borrow().len(),3));
}
#[test]
fn skipped_headers_emit_no_receipt_and_cancelled_finish_reports_exact_sent_status(){
    initialize();let headers=take();OWNER.state(|state|state.route.stop(Generation(1)));invoke(headers);assert!(TRACES.with(|traces|traces.borrow().is_empty()));invoke(take());TRACES.with(|traces|assert_eq!(*traces.borrow(),vec![("derp-local dispatch cpp=7 generation=1 key=1 finish=6".to_owned(),1)]));OWNER.state(|state|assert!(state.route.retired(Generation(1))));
}

#[test]
fn local_http_error_headers_log_the_sent_http_status_and_successful_terminal_dispatch(){
    initialize();invoke(take());invoke(take());invoke(take());TRACES.with(|traces|traces.borrow_mut().clear());EVENTS.with(|events|events.borrow_mut().clear());HEADER_FIELDS.with(|count|count.set(0));HEADER_STATUS.with(|status|status.set(404));OWNER.state(|state|{state.route.start(Generation(1),&Request{method:b"GET".to_vec(),path:b"/missing".to_vec(),headers:vec![],body:vec![]}).unwrap();});invoke(take());invoke(take());TRACES.with(|traces|assert_eq!(*traces.borrow(),vec![("derp-local dispatch cpp=7 generation=1 key=2 headers=404".to_owned(),1),("derp-local dispatch cpp=7 generation=1 key=2 finish=0".to_owned(),2)]));
}
