#![cfg(feature="test-browser-shell")]
//! Actual State::start composition; only remote transport/owner are stand-ins.
extern crate alloc;
use aluminos_browser_services::{IdMap,Bytes};
use aluminos_derp::{connection::ConnectionGeneration as Generation,native_backend::Library};
use aluminos_derp_desktop::web_route::Route as Local;
use aluminos_filesystem::{Filesystem,resource::ResourceVolume};
use aluminos_http::{client::{Error,Route},worker::Destination};
use std::{alloc::{GlobalAlloc,Layout,System},cell::{Cell,RefCell}};
thread_local!{static NATIVE:Cell<Option<Generation>>=const{Cell::new(None)};static REJECT:Cell<bool>=const{Cell::new(false)};}
thread_local!{static TRACES:RefCell<Vec<String>>=const{RefCell::new(Vec::new())};}
thread_local!{static TRACE_ENABLED:Cell<bool>=const{Cell::new(true)};}
mod browser_diagnostics{pub fn verbose_diagnostics()->bool{super::TRACE_ENABLED.with(core::cell::Cell::get)}}
thread_local!{
    static WINDOWS_BUSY:Cell<bool>=const{Cell::new(false)};
    static SERVICE:RefCell<Option<AdmissionState>>=const{RefCell::new(None)};
    static CAPTURES:RefCell<Vec<aluminos_browser_runtime::BrowserTask>>=const{RefCell::new(Vec::new())};
    static MASK:Cell<usize>=const{Cell::new(0)};
}
struct Allocator;
fn reject()->bool{REJECT.try_with(|flag|flag.replace(false)).unwrap_or(false)}
// SAFETY: exact System layout/pointer forwarding with one selected rejection.
unsafe impl GlobalAlloc for Allocator{
    unsafe fn alloc(&self,layout:Layout)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(layout)}}}
    unsafe fn realloc(&self,p:*mut u8,layout:Layout,size:usize)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,layout,size)}}}
    unsafe fn dealloc(&self,p:*mut u8,layout:Layout){unsafe{System.dealloc(p,layout)}}
}
#[global_allocator]static ALLOCATOR:Allocator=Allocator;
mod derp_native{use super::*;thread_local!{static WINDOWS:RefCell<Option<aluminos_derp::Windows>>=const{RefCell::new(None)};}
    pub fn local_generation()->Option<Generation>{NATIVE.with(Cell::get)}
    pub fn try_with_local_windows<R>(generation:Generation,f:impl FnOnce(&mut aluminos_derp::Windows)->R)->Result<R,aluminos_derp::Error>{if WINDOWS_BUSY.with(Cell::get)||local_generation()!=Some(generation){return Err(aluminos_derp::Error::State);}WINDOWS.with(|windows|{let mut windows=windows.borrow_mut();if windows.is_none(){*windows=Some(aluminos_derp::Windows::memory_backed(aluminos_derp_desktop::web_route::NAMESPACE)?);}Ok(f(windows.as_mut().unwrap()))})}
}
mod browser_owner{
    use super::*;pub struct BrowserOwner;pub struct Guard;impl Drop for Guard{fn drop(&mut self){MASK.with(|mask|mask.set(mask.get()-1));}}
    impl BrowserOwner{
        pub fn die(&self)->!{panic!("unexpected production admission fatal")}
        pub fn assert_owner(&self){}
        pub fn irq_mask(&self)->Guard{MASK.with(|mask|mask.set(mask.get()+1));Guard}
        pub fn state<R>(&self,f:impl FnOnce(&mut AdmissionState)->R)->R{let _mask=self.irq_mask();SERVICE.with(|state|f(state.borrow_mut().as_mut().unwrap()))}
        pub unsafe fn try_enqueue(&self,task:aluminos_browser_runtime::BrowserTask)->Result<(),aluminos_browser_runtime::BrowserTask>{CAPTURES.with(|captures|captures.borrow_mut().push(task));Ok(())}
        pub fn callbacks(&self)->aluminos_browser_services::Callbacks{aluminos_browser_services::Callbacks{headers:delivered_headers,chunk:delivered_body,finish:delivered_finish}}
    }
}
static OWNER:BrowserOwner=BrowserOwner;
unsafe extern "C" fn delivered_headers(_:u64,_:u32,_:*const aluminos_browser_services::Header,_:usize){assert_eq!(MASK.with(Cell::get),0);assert!(SERVICE.with(|state|state.try_borrow_mut().is_ok()));}
unsafe extern "C" fn delivered_body(_:u64,_:Bytes){assert_eq!(MASK.with(Cell::get),0);assert!(SERVICE.with(|state|state.try_borrow_mut().is_ok()));}
unsafe extern "C" fn delivered_finish(_:u64,_:u32){assert_eq!(MASK.with(Cell::get),0);assert!(SERVICE.with(|state|state.try_borrow_mut().is_ok()));}
#[path="../../../kernel/src/derp_local.rs"]mod derp_local;
use browser_owner::BrowserOwner;
mod browser_guest{
    pub fn native_failure(value:core::fmt::Arguments){
        struct Fixed{bytes:[u8;2048],len:usize}
        impl core::fmt::Write for Fixed{fn write_str(&mut self,text:&str)->core::fmt::Result{let end=self.len.checked_add(text.len()).ok_or(core::fmt::Error)?;let target=self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;target.copy_from_slice(text.as_bytes());self.len=end;Ok(())}}
        let mut sink=Fixed{bytes:[0;2048],len:0};super::REJECT.with(|flag|{assert!(!flag.replace(true));});let formatted=core::fmt::write(&mut sink,value);let untouched=super::REJECT.with(|flag|flag.replace(false));assert!(untouched,"trace formatting must not allocate");formatted.unwrap();let text=core::str::from_utf8(&sink.bytes[..sink.len]).unwrap().to_owned();super::TRACES.with(|traces|traces.borrow_mut().push(text));
    }
}
#[path="../../../kernel/src/browser_route.rs"]mod browser_route;
#[derive(Clone,Copy,PartialEq,Eq)]struct NativeId(u64);
impl NativeId{fn get(self)->u64{self.0}}
struct Manager(usize);impl Manager{fn active(&self)->usize{self.0}}
struct AdmissionState{stopped:bool,mapping:IdMap<ResourceId>,local:Option<Local<ResourceVolume>>,route:Route,roots:Vec<Vec<u8>>,public_roots:Vec<Vec<u8>>,manager:Manager}
impl AdmissionState{
    fn begin(&mut self,_destination:Destination,_request:aluminos_http::client::Request,_roots:Vec<Vec<u8>>,_now:u64,streamed:bool)->Result<NativeId,Error>{assert!(!streamed);self.manager.0+=1;Ok(NativeId(self.manager.0 as u64))}
}
fn error(_: &Error)->u32{8}
include!(concat!(env!("OUT_DIR"),"/production_admission.rs"));
fn state()->AdmissionState{
    let mut fs=ResourceVolume::empty(1024);fs.create_dir("/library").unwrap();fs.create_file("/library/notes.txt").unwrap();fs.write("/library/notes.txt",0,b"original").unwrap();static ASSETS:&[(&str,&str,&[u8])]=&[("/index.html","text/html",b"native frontend")];
    let mut local=Local::new(Library::new(fs,"/library",true).unwrap(),ASSETS).unwrap();local.activate(Generation(1)).unwrap();
    AdmissionState{stopped:false,mapping:IdMap::default(),local:Some(local),route:Route{server_name:"aluminos.test".into(),authority:b"aluminos.test".to_vec(),endpoint:aluminos_network::Endpoint{address:[10,0,2,2],port:8443}},roots:vec![],public_roots:vec![],manager:Manager(0)}
}
fn start(state:&mut AdmissionState,id:u64,url:&[u8])->u32{
    let request=aluminos_browser_services::Request{id,method:Bytes::from_slice(b"GET"),url:Bytes::from_slice(url),body:Bytes::from_slice(b""),headers:core::ptr::null(),header_count:0,cache_mode:0};
    // SAFETY: all descriptor bytes live through this synchronous copying call.
    unsafe{state.start(&BrowserOwner,&request,0)}
}
#[test]
fn actual_common_start_routes_only_explicit_native_generation_and_keeps_global_ids(){
    let mut state=state();NATIVE.with(|native|native.set(None));
    assert_eq!(start(&mut state,1,b"https://derp.in-os.aluminos.test/desktop"),0);assert_eq!(state.manager.active(),1);assert!(matches!(state.mapping.native(1),Some(ResourceId::Remote(_))));assert_eq!(state.local.as_ref().unwrap().active(),0);
    NATIVE.with(|native|native.set(Some(Generation(1))));assert_eq!(start(&mut state,2,b"https://derp.in-os.aluminos.test/desktop"),0);assert!(matches!(state.mapping.native(2),Some(ResourceId::Local(_))));assert_eq!(state.manager.active(),1);assert_eq!(state.local.as_ref().unwrap().active(),1);
    assert_eq!(start(&mut state,2,b"https://outside.test/desktop"),7);assert_eq!(state.manager.active(),1);
    NATIVE.with(|native|native.set(Some(Generation(2))));assert_eq!(start(&mut state,3,b"https://derp.in-os.aluminos.test/desktop"),7);assert_eq!(state.manager.active(),1);
    state.local=None;assert_eq!(start(&mut state,4,b"https://derp.in-os.aluminos.test/desktop"),7);assert_eq!(state.manager.active(),1);
}
#[test]
fn actual_common_admission_allocator_failure_precedes_both_services_and_preserves_id(){
    for native in [None,Some(Generation(1))]{let mut state=state();NATIVE.with(|selection|selection.set(native));REJECT.with(|flag|flag.set(true));let rejected=start(&mut state,1,b"https://derp.in-os.aluminos.test/desktop");let armed=REJECT.with(|flag|flag.replace(false));assert_eq!(rejected,8);assert!(!armed);assert_eq!(state.manager.active(),0);assert_eq!(state.local.as_ref().unwrap().active(),0);assert!(state.mapping.is_empty());assert_eq!(start(&mut state,1,b"https://derp.in-os.aluminos.test/desktop"),0);}
}
#[test]
fn actual_local_trace_ties_cpp_identity_generation_method_path_and_owned_key(){
    let mut state=state();NATIVE.with(|value|value.set(Some(Generation(1))));TRACES.with(|value|value.borrow_mut().clear());assert_eq!(start(&mut state,71,b"https://derp.in-os.aluminos.test/api/files?dir="),0);let key=match state.mapping.native(71).unwrap(){ResourceId::Local(key)=>key,_=>panic!("native mapping required")};let expected=format!("derp-local admission cpp=71 generation=1 method=GET path=/api/files?dir= key={key:?}");TRACES.with(|value|assert_eq!(&*value.borrow(),&[expected]));assert_eq!(state.manager.active(),0);
    assert_eq!(start(&mut state,71,b"https://derp.in-os.aluminos.test/other"),7);NATIVE.with(|value|value.set(Some(Generation(2))));assert_eq!(start(&mut state,72,b"https://derp.in-os.aluminos.test/stale"),7);TRACES.with(|value|assert_eq!(value.borrow().len(),1));
}
#[test]
fn ordinary_local_admission_does_not_format_verbose_receipts(){
    let mut state=state();NATIVE.with(|value|value.set(Some(Generation(1))));TRACES.with(|value|value.borrow_mut().clear());TRACE_ENABLED.with(|value|value.set(false));
    let status=start(&mut state,81,b"https://derp.in-os.aluminos.test/api/config");TRACE_ENABLED.with(|value|value.set(true));
    assert_eq!(status,0);assert!(matches!(state.mapping.native(81),Some(ResourceId::Local(_))));TRACES.with(|value|assert!(value.borrow().is_empty()));
}

// SAFETY: only authentic production captures enter this owner-local FIFO;
// run then destroy exactly once, after all State/native-mask borrows end.
fn run_captures(){loop{let task=CAPTURES.with(|captures|{let mut captures=captures.borrow_mut();if captures.is_empty(){None}else{Some(captures.remove(0))}});let Some(task)=task else{break;};unsafe{task.run.unwrap()(task.capture);task.destroy.unwrap()(task.capture);}}}
#[test]
fn actual_poll_drains_existing_ownership_while_windows_busy_and_retirement_uses_no_admission(){
    let mut state=state();state.local=Some({let mut fs=ResourceVolume::empty(1024);fs.create_dir("/library").unwrap();fs.install_file("/library/notes.txt",b"original").unwrap();let mut route=Local::new(Library::new(fs,"/library",true).unwrap(),&[("/index.html","text/html",b"body")]).unwrap().with_file_transfer().with_retained_targets();route.activate(Generation(1)).unwrap();route});
    NATIVE.with(|native|native.set(Some(Generation(1))));WINDOWS_BUSY.with(|busy|busy.set(false));assert_eq!(start(&mut state,91,b"https://derp.in-os.aluminos.test/desktop"),0);let revision=state.local.as_ref().unwrap().library_revision();SERVICE.with(|service|*service.borrow_mut()=Some(state));WINDOWS_BUSY.with(|busy|busy.set(true));
    for _ in 0..4{OWNER.state(|state|state.poll_local(&OWNER));run_captures();}
    OWNER.state(|state|{assert_eq!(state.local.as_ref().unwrap().active(),0);assert!(state.mapping.is_empty());assert_eq!(state.local.as_ref().unwrap().library_revision(),revision);});
    WINDOWS_BUSY.with(|busy|busy.set(false));OWNER.state(|state|assert_eq!(post(state,92,b"https://derp.in-os.aluminos.test/api/file-jobs",br#"{"operation":"copy","paths":["notes.txt"],"destination":"","conflict":"keepBoth"}"#),0));WINDOWS_BUSY.with(|busy|busy.set(true));OWNER.state(|state|{assert!(state.retire_local(&OWNER));assert!(state.mapping.is_empty());assert_eq!(state.local.as_ref().unwrap().library_revision(),revision);assert!(state.local.as_mut().unwrap().library().entry("notes (2).txt").is_err());});assert!(CAPTURES.with(|captures|captures.borrow().is_empty()));WINDOWS_BUSY.with(|busy|busy.set(false));
}

fn post(state:&mut AdmissionState,id:u64,url:&[u8],body:&[u8])->u32{
    // SAFETY: all borrowed request descriptors remain live through start.
    let request=aluminos_browser_services::Request{id,method:Bytes::from_slice(b"POST"),url:Bytes::from_slice(url),body:Bytes::from_slice(body),headers:core::ptr::null(),header_count:0,cache_mode:0};unsafe{state.start(&OWNER,&request,0)}
}
#[test]
fn actual_common_start_busy_windows_rejects_before_native_write_and_accepts_fresh_id(){
    let mut state=state();NATIVE.with(|native|native.set(Some(Generation(1))));WINDOWS_BUSY.with(|busy|busy.set(true));let path=b"https://derp.in-os.aluminos.test/api/files/edit";let body=br#"{"path":"notes.txt","content":"saved"}"#;
    assert_eq!(post(&mut state,101,path,body),8);assert!(state.mapping.is_empty());assert_eq!(state.local.as_ref().unwrap().active(),0);assert_eq!(state.local.as_mut().unwrap().library().read_text("notes.txt").unwrap().content,"original");WINDOWS_BUSY.with(|busy|busy.set(false));assert_eq!(post(&mut state,101,path,body),7);assert_eq!(post(&mut state,102,path,body),0);assert_eq!(state.local.as_mut().unwrap().library().read_text("notes.txt").unwrap().content,"saved");
}
