use aluminos_derp::{connection::ConnectionGeneration as Generation,local::{Decision,Output},native_backend::Library};
use aluminos_derp_desktop::web_route::{Route,Error};
use aluminos_filesystem::{Filesystem,RamFilesystem};
use aluminos_http::client::Request;
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell};
thread_local!{static FAIL_AT:Cell<usize>=const{Cell::new(0)};}
struct Allocator;
fn reject()->bool{FAIL_AT.try_with(|flag|{let count=flag.get();if count==0{return false;}flag.set(count-1);count==1}).unwrap_or(false)}
// SAFETY: exact System pointer/layout contracts; one armed allocation fails on
// this test thread. Deallocation never fails and assertions run after disarm.
unsafe impl GlobalAlloc for Allocator{
    unsafe fn alloc(&self,layout:Layout)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(layout)}}}
    unsafe fn realloc(&self,p:*mut u8,layout:Layout,size:usize)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,layout,size)}}}
    unsafe fn dealloc(&self,p:*mut u8,layout:Layout){unsafe{System.dealloc(p,layout)}}
}
#[global_allocator]static ALLOCATOR:Allocator=Allocator;
static ASSETS:&[(&str,&str,&[u8])]=&[("/index.html","text/html",b"actual bundled frontend"),("/assets/main.js","text/javascript",b"export const actual=1")];
fn route()->Route<RamFilesystem>{let mut fs=RamFilesystem::new(1024*1024);fs.create_dir("/library").unwrap();fs.create_file("/library/notes.txt").unwrap();fs.write("/library/notes.txt",0,b"original").unwrap();Route::new(Library::new(fs,"/library",true).unwrap(),ASSETS).unwrap()}
fn request(method:&str,path:&str,body:&[u8])->Request{Request{method:method.as_bytes().to_vec(),path:path.as_bytes().to_vec(),headers:vec![],body:body.to_vec()}}
fn finish(route:&mut Route<RamFilesystem>){while let Some(delivery)=route.take().unwrap(){route.complete(delivery).unwrap();}}
#[test]
fn explicit_activation_and_stale_generation_admission_never_mutate(){let mut route=route();let save=request("POST","/api/files/edit",br#"{"path":"notes.txt","content":"changed"}"#);assert_eq!(route.start(Generation(1),&save),Err(Error::Unavailable));route.activate(Generation(1)).unwrap();assert_eq!(route.start(Generation(2),&save),Err(Error::Stale));assert_eq!(route.library().read_text("notes.txt").unwrap().content,"original");assert_eq!(route.active(),0);}
#[test]
fn assets_own_bytes_and_cancel_before_headers_finishes_once(){let mut route=route();route.activate(Generation(1)).unwrap();let key=route.start(Generation(1),&request("GET","/desktop",b"")).unwrap();route.cancel(key);let delivery=route.take().unwrap().unwrap();assert!(matches!(delivery.output(),Output::Finish));assert_eq!(route.decision(&delivery),Decision::CancelledFinish);route.complete(delivery).unwrap();assert!(route.take().unwrap().is_none());}
#[test]
fn switch_waits_cancelled_callback_ack_and_old_key_cannot_cancel_new_generation(){let mut route=route();route.activate(Generation(1)).unwrap();let key=route.start(Generation(1),&request("GET","/assets/main.js",b"")).unwrap();let headers=route.take().unwrap().unwrap();route.complete(headers).unwrap();let body=route.take().unwrap().unwrap();route.stop(Generation(1));assert_eq!(route.activate(Generation(2)),Err(Error::NotDrained));assert!(!route.retired(Generation(1)));route.complete(body).unwrap();finish(&mut route);route.activate(Generation(2)).unwrap();let fresh=route.start(Generation(2),&request("GET","/desktop",b"")).unwrap();assert!(!route.cancel(key));assert_ne!(key,fresh);finish(&mut route);}
#[test]
fn live_stream_receives_native_mutation_resync_and_close_retires(){let mut route=route();route.activate(Generation(3)).unwrap();let stream=route.start(Generation(3),&request("GET","/api/events/stream",b"")).unwrap();finish(&mut route);assert_eq!(route.active(),1);route.start(Generation(3),&request("POST","/api/files/edit",br#"{"path":"notes.txt","content":"saved"}"#)).unwrap();let mut resync=false;while let Some(delivery)=route.take().unwrap(){if delivery.key()==stream{if let Output::Body(bytes)=delivery.output(){resync|=std::str::from_utf8(bytes).unwrap().contains("resync-required");}}route.complete(delivery).unwrap();}assert!(resync);route.stop(Generation(3));assert!(!route.retired(Generation(3)));finish(&mut route);assert!(route.retired(Generation(3)));assert_eq!(route.library().read_text("notes.txt").unwrap().content,"saved");}
#[test]
fn rejected_task_retries_exact_asset_bytes_and_one_terminal(){
    let mut route=route();route.activate(Generation(1)).unwrap();route.start(Generation(1),&request("GET","/assets/main.js",b"")).unwrap();
    let headers=route.take().unwrap().unwrap();assert!(matches!(headers.output(),Output::Headers{status:200,..}));route.complete(headers).unwrap();
    let body=route.take().unwrap().unwrap();let old=body.token();let pointer=match body.output(){Output::Body(bytes)=>bytes.as_ptr(),_=>panic!("body")};route.return_delivery(body).unwrap();
    let body=route.take().unwrap().unwrap();assert_ne!(body.token(),old);match body.output(){Output::Body(bytes)=>{assert_eq!(bytes,b"export const actual=1");assert_eq!(bytes.as_ptr(),pointer);},_=>panic!("body")};route.complete(body).unwrap();let terminal=route.take().unwrap().unwrap();assert!(matches!(terminal.output(),Output::Finish));route.complete(terminal).unwrap();assert_eq!(route.active(),0);assert!(route.take().unwrap().is_none());
}
#[test]
fn start_capacity_rejection_aborts_every_reservation_and_never_mutates(){
    for req in [request("GET","/desktop",b""),request("POST","/api/files/edit",br#"{"path":"notes.txt","content":"saved"}"#)]{
        let mut ended=false;
        for allocation in 1..256{
            let mut route=route();route.activate(Generation(1)).unwrap();let revision=route.library().revision();FAIL_AT.with(|flag|flag.set(allocation));
            let result=route.start(Generation(1),&req);let remaining=FAIL_AT.with(|flag|flag.replace(0));
            if remaining!=0{assert!(result.is_ok());finish(&mut route);ended=true;break;}
            assert_eq!(result,Err(Error::Capacity),"allocation {allocation}");assert_eq!(route.active(),0);assert!(route.take().unwrap().is_none());assert_eq!(route.library().revision(),revision);assert_eq!(route.library().read_text("notes.txt").unwrap().content,"original");
            // The same active generation remains usable after each real failure.
            route.start(Generation(1),&req).unwrap();finish(&mut route);
        }assert!(ended,"all start allocations must be covered");
    }
}
