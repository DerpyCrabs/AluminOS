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
fn finish<F:aluminos_filesystem::AtomicReplace+aluminos_filesystem::ReadSnapshot>(route:&mut Route<F>){while let Some(delivery)=route.take().unwrap(){route.complete(delivery).unwrap();}}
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
    for req in [request("GET","/desktop",b""),request("POST","/api/files/edit",br#"{"path":"notes.txt","content":"saved"}"#),request("GET","/api/media/notes.txt",b"")]{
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
fn media_route()->Route<RamFilesystem>{
    let mut fs=RamFilesystem::new(4*1024*1024);fs.create_dir("/library").unwrap();fs.create_file("/library/large.wav").unwrap();fs.write("/library/large.wav",0,&vec![b'a';196731]).unwrap();Route::new(Library::new(fs,"/library",true).unwrap(),ASSETS).unwrap()
}
#[test]
fn media_is_chunked_by_ack_and_retains_the_open_version_after_atomic_replace(){
    let mut route=media_route();route.activate(Generation(1)).unwrap();let mut req=request("GET","/api/media/large.wav",b"");req.headers.push(aluminos_http::Header::new(b"Range",b"bytes=17-131105"));route.start(Generation(1),&req).unwrap();
    let headers=route.take().unwrap().unwrap();assert!(matches!(headers.output(),Output::Headers{status:206,..}));assert!(route.take().unwrap().is_none());route.complete(headers).unwrap();let first=route.take().unwrap().unwrap();let Output::Body(bytes)=first.output()else{panic!("body")};assert!(bytes.len()<=65536,"oneboundedchunk, notselectedfilecopy");assert!(bytes.iter().all(|byte|*byte==b'a'));
    route.library().save_text("large.wav",&"b".repeat(196731),None).unwrap();assert!(route.take().unwrap().is_none());let mut count=bytes.len();route.complete(first).unwrap();let mut bodies=1;
    while let Some(delivery)=route.take().unwrap(){match delivery.output(){Output::Body(bytes)=>{assert!(bytes.len()<=65536);assert!(bytes.iter().all(|byte|*byte==b'a'));count+=bytes.len();bodies+=1;},Output::Finish=>assert!(delivery.failure().is_none()),_=>panic!("duplicate headers")};route.complete(delivery).unwrap();}
    assert_eq!(count,131089);assert_eq!(bodies,3);assert_eq!(route.active(),0);assert!(route.library().read_text("large.wav").unwrap().content.bytes().all(|byte|byte==b'b'));
}
#[test]
fn cancelling_chunked_media_drains_one_finish_before_new_generation(){
    let mut route=media_route();route.activate(Generation(1)).unwrap();let old=route.start(Generation(1),&request("GET","/api/media/large.wav",b"")).unwrap();let headers=route.take().unwrap().unwrap();route.complete(headers).unwrap();let body=route.take().unwrap().unwrap();route.stop(Generation(1));assert!(route.take().unwrap().is_none());assert_eq!(route.activate(Generation(2)),Err(Error::NotDrained));route.complete(body).unwrap();let terminal=route.take().unwrap().unwrap();assert!(matches!(terminal.output(),Output::Finish));assert_eq!(route.decision(&terminal),Decision::CancelledFinish);route.complete(terminal).unwrap();assert!(route.retired(Generation(1)));route.activate(Generation(2)).unwrap();route.start(Generation(2),&request("GET","/desktop",b"")).unwrap();assert!(!route.cancel(old));finish(&mut route);
}
struct ObservedFs{fs:RamFilesystem,calls:std::rc::Rc<Cell<usize>>,drops:std::rc::Rc<Cell<usize>>,fail:bool}
impl Filesystem for ObservedFs{
    fn create_file(&mut self,path:&str)->aluminos_filesystem::Result<()>{self.fs.create_file(path)}
    fn create_dir(&mut self,path:&str)->aluminos_filesystem::Result<()>{self.fs.create_dir(path)}
    fn metadata(&mut self,path:&str)->aluminos_filesystem::Result<aluminos_filesystem::Metadata>{self.fs.metadata(path)}
    fn read_dir(&mut self,path:&str)->aluminos_filesystem::Result<Vec<aluminos_filesystem::DirectoryEntry>>{self.fs.read_dir(path)}
    fn read(&mut self,path:&str,offset:u64,out:&mut[u8])->aluminos_filesystem::Result<usize>{self.fs.read(path,offset,out)}
    fn write(&mut self,path:&str,offset:u64,input:&[u8])->aluminos_filesystem::Result<usize>{self.fs.write(path,offset,input)}
    fn truncate(&mut self,path:&str,len:u64)->aluminos_filesystem::Result<()>{self.fs.truncate(path,len)}
    fn remove(&mut self,path:&str)->aluminos_filesystem::Result<()>{self.fs.remove(path)}
}
impl aluminos_filesystem::AtomicReplace for ObservedFs{
    fn replace_file(&mut self,path:&str,bytes:Vec<u8>)->Result<(),aluminos_filesystem::ReplaceError>{self.fs.replace_file(path,bytes)}
}
struct ObservedReader{file:aluminos_filesystem::RamFileSnapshot,calls:std::rc::Rc<Cell<usize>>,drops:std::rc::Rc<Cell<usize>>,fail:bool}
impl Drop for ObservedReader{fn drop(&mut self){self.drops.set(self.drops.get()+1);}}
impl aluminos_filesystem::FileReader for ObservedReader{
    fn len(&self)->u64{aluminos_filesystem::FileReader::len(&self.file)}
    fn read(&self,offset:u64,out:&mut[u8])->aluminos_filesystem::Result<usize>{self.calls.set(self.calls.get()+1);if self.fail{Err(aluminos_filesystem::Error::Io)}else{aluminos_filesystem::FileReader::read(&self.file,offset,out)}}
}
impl aluminos_filesystem::ReadSnapshot for ObservedFs{
    type Reader=ObservedReader;
    fn read_snapshot(&mut self,path:&str)->aluminos_filesystem::Result<ObservedReader>{Ok(ObservedReader{file:aluminos_filesystem::ReadSnapshot::read_snapshot(&mut self.fs,path)?,calls:self.calls.clone(),drops:self.drops.clone(),fail:self.fail})}
}
fn observed_route(fail:bool,length:usize)->(Route<ObservedFs>,std::rc::Rc<Cell<usize>>,std::rc::Rc<Cell<usize>>){
    let calls=std::rc::Rc::new(Cell::new(0));let drops=std::rc::Rc::new(Cell::new(0));let mut fs=RamFilesystem::new(4*1024*1024);fs.create_dir("/library").unwrap();fs.create_file("/library/large.wav").unwrap();fs.write("/library/large.wav",0,&vec![b'a';length]).unwrap();let fs=ObservedFs{fs,calls:calls.clone(),drops:drops.clone(),fail};(Route::new(Library::new(fs,"/library",true).unwrap(),ASSETS).unwrap(),calls,drops)
}
#[test]
fn media_reader_waits_real_ack_and_terminal_destruction_under_backpressure(){
    let(mut route,calls,drops)=observed_route(false,196731);route.activate(Generation(1)).unwrap();route.start(Generation(1),&request("GET","/api/media/large.wav",b"")).unwrap();assert_eq!(calls.get(),0);let headers=route.take().unwrap().unwrap();assert!(route.take().unwrap().is_none());assert_eq!(calls.get(),0);route.complete(headers).unwrap();
    let body=route.take().unwrap().unwrap();assert_eq!(calls.get(),1);assert!(route.take().unwrap().is_none());assert_eq!(calls.get(),1);route.return_delivery(body).unwrap();let body=route.take().unwrap().unwrap();assert_eq!(calls.get(),1);route.complete(body).unwrap();let body=route.take().unwrap().unwrap();assert_eq!(calls.get(),2);route.stop(Generation(1));route.complete(body).unwrap();let terminal=route.take().unwrap().unwrap();assert_eq!(calls.get(),2);assert_eq!(drops.get(),0);route.complete(terminal).unwrap();assert_eq!(drops.get(),1);
}
#[test]
fn native_storage_read_failure_is_terminal_error_and_keeps_lease_until_ack(){
    let(mut route,calls,drops)=observed_route(true,196731);route.activate(Generation(1)).unwrap();route.start(Generation(1),&request("GET","/api/media/large.wav",b"")).unwrap();let headers=route.take().unwrap().unwrap();route.complete(headers).unwrap();let terminal=route.take().unwrap().unwrap();assert!(matches!(terminal.output(),Output::Finish));assert_eq!(terminal.failure(),Some(aluminos_derp::local::TerminalFailure::Storage));assert_eq!(calls.get(),1);assert_eq!(drops.get(),0);assert!(!route.retired(Generation(1)));route.complete(terminal).unwrap();assert_eq!(drops.get(),1);assert!(route.retired(Generation(1)));
}
#[test]
fn zero_length_unsatisfied_and_malformed_media_requests_finish_without_reading(){
    let(mut route,calls,drops)=observed_route(false,0);route.activate(Generation(1)).unwrap();route.start(Generation(1),&request("GET","/api/media/large.wav",b"")).unwrap();let headers=route.take().unwrap().unwrap();assert!(matches!(headers.output(),Output::Headers{status:200,..}));route.complete(headers).unwrap();let terminal=route.take().unwrap().unwrap();assert!(matches!(terminal.output(),Output::Finish));assert!(terminal.failure().is_none());assert_eq!(calls.get(),0);assert_eq!(drops.get(),0);route.complete(terminal).unwrap();assert_eq!(drops.get(),1);
    let mut req=request("GET","/api/media/large.wav",b"");req.headers.push(aluminos_http::Header::new(b"Range",b"bytes=0-"));route.start(Generation(1),&req).unwrap();let headers=route.take().unwrap().unwrap();assert!(matches!(headers.output(),Output::Headers{status:416,..}));route.complete(headers).unwrap();finish(&mut route);assert_eq!(calls.get(),0);assert_eq!(drops.get(),2);
    route.start(Generation(1),&request("GET","/api/media/%ZZ",b"")).unwrap();let headers=route.take().unwrap().unwrap();assert!(matches!(headers.output(),Output::Headers{status:400,..}));route.complete(headers).unwrap();finish(&mut route);assert_eq!(route.active(),0);assert_eq!(calls.get(),0);
}
fn json_request<F:aluminos_filesystem::AtomicReplace+aluminos_filesystem::ReadSnapshot>(route:&mut Route<F>,req:&Request)->(u16,serde_json::Value){
    let key=route.start(route.generation().unwrap(),req).unwrap();let mut status=0;let mut bytes=Vec::new();while let Some(delivery)=route.take().unwrap(){assert_eq!(delivery.key(),key);match delivery.output(){Output::Headers{status:value,..}=>status=*value,Output::Body(body)=>bytes.extend_from_slice(body),Output::Finish=>assert!(delivery.failure().is_none())};route.complete(delivery).unwrap();}(status,serde_json::from_slice(&bytes).unwrap())
}
#[test]
fn native_settings_match_initial_defaults_and_persist_supported_editor_preferences(){
    let mut route=route();route.activate(Generation(1)).unwrap();let(status,settings)=json_request(&mut route,&request("GET","/api/settings",b""));assert_eq!(status,200);assert_eq!(settings["workspaceTransition"],"fade");assert_eq!(settings["fileColumns"]["media"],serde_json::json!({"createdDate":false,"size":true,"favorite":true,"views":true}));
    for(path,body)in[("viewMode",br#"{"path":"","viewMode":"list"}"#.as_slice()),("sortOrder",br#"{"path":"","field":"size","direction":"desc"}"#),("autoSave",br#"{"filePath":"notes.txt","enabled":true,"readOnly":false}"#)]{let(status,result)=json_request(&mut route,&request("POST",&format!("/api/settings/{path}"),body));assert_eq!(status,200);assert_eq!(result["success"],true);}
    let(_,settings)=json_request(&mut route,&request("GET","/api/settings",b""));assert_eq!(settings["viewModes"][""],"list");assert_eq!(settings["sortOrders"][""],serde_json::json!({"field":"size","direction":"desc"}));assert_eq!(settings["autoSave"]["notes.txt"],serde_json::json!({"enabled":true,"readOnly":false}));
    let(status,_)=json_request(&mut route,&request("POST","/api/settings/viewMode",br#"{"path":"","viewMode":"invented"}"#));assert_eq!(status,400);let(_,after)=json_request(&mut route,&request("GET","/api/settings",b""));assert_eq!(settings,after);
    let(status,reply)=json_request(&mut route,&request("POST","/api/settings/workspaceTransition",br#"{"value":"instant"}"#));assert_eq!(status,200);assert_eq!(reply,serde_json::json!({"success":true,"workspaceTransition":"instant"}));
}
#[test]
fn each_settings_allocation_failure_aborts_request_and_preserves_current_preferences(){
    for req in [request("POST","/api/settings/viewMode",br#"{"path":"","viewMode":"grid"}"#),request("POST","/api/settings/autoSave",br#"{"filePath":"notes.txt","enabled":true,"readOnly":false}"#)]{
        let mut ended=false;for allocation in 1..256{
            let mut route=route();route.activate(Generation(1)).unwrap();let(status,_)=json_request(&mut route,&request("POST","/api/settings/viewMode",br#"{"path":"","viewMode":"list"}"#));assert_eq!(status,200);let(_,before)=json_request(&mut route,&request("GET","/api/settings",b""));
            FAIL_AT.with(|flag|flag.set(allocation));let result=route.start(Generation(1),&req);let remaining=FAIL_AT.with(|flag|flag.replace(0));if remaining!=0{assert!(result.is_ok());finish(&mut route);ended=true;break;}
            assert_eq!(result,Err(Error::Capacity),"allocation {allocation}");assert_eq!(route.active(),0);let(_,after)=json_request(&mut route,&request("GET","/api/settings",b""));assert_eq!(before,after);
        }assert!(ended,"all preparation and success-response allocations must be covered");
    }
}
#[test]
fn native_settings_change_publishes_real_resync_and_survives_client_generation(){
    let mut route=route();route.activate(Generation(1)).unwrap();let stream=route.start(Generation(1),&request("GET","/api/events/stream",b"")).unwrap();finish(&mut route);route.start(Generation(1),&request("POST","/api/settings/autoSave",br#"{"filePath":"notes.txt","enabled":true}"#)).unwrap();let mut resync=false;while let Some(delivery)=route.take().unwrap(){if delivery.key()==stream{if let Output::Body(bytes)=delivery.output(){resync|=std::str::from_utf8(bytes).unwrap().contains("resync-required");}}route.complete(delivery).unwrap();}assert!(resync);route.stop(Generation(1));finish(&mut route);route.activate(Generation(2)).unwrap();assert_eq!(route.start(Generation(1),&request("POST","/api/settings/autoSave",br#"{"filePath":"notes.txt","enabled":false}"#)),Err(Error::Stale));let key=route.start(Generation(2),&request("GET","/api/settings",b"")).unwrap();let mut bytes=Vec::new();while let Some(delivery)=route.take().unwrap(){assert_eq!(delivery.key(),key);if let Output::Body(body)=delivery.output(){bytes.extend_from_slice(body);}route.complete(delivery).unwrap();}let settings:serde_json::Value=serde_json::from_slice(&bytes).unwrap();assert_eq!(settings["autoSave"]["notes.txt"],serde_json::json!({"enabled":true}));
}

fn writable_resource_route()->Route<aluminos_filesystem::resource::ResourceVolume>{
    let mut files=aluminos_filesystem::resource::ResourceVolume::empty(usize::MAX);files.install_file("/notes.txt",b"original").unwrap();Route::new(Library::new(files,"/",true).unwrap(),ASSETS).unwrap().with_file_creation()
}
#[test]
fn real_native_file_create_save_remove_and_retained_reader_workflow(){
    let mut route=writable_resource_route();route.activate(Generation(1)).unwrap();
    let(status,body)=json_request(&mut route,&request("POST","/api/files/create",br#"{"type":"folder","path":"Notes"}"#));assert_eq!(status,200);assert_eq!(body,serde_json::json!({"success":true,"message":"Folder created"}));
    let(status,body)=json_request(&mut route,&request("POST","/api/files/create",br#"{"path":"Notes/new.txt","content":"created"}"#));assert_eq!(status,200);assert_eq!(body,serde_json::json!({"success":true,"message":"File saved"}));let reader=route.library().reader("Notes/new.txt").unwrap();
    let(status,_)=json_request(&mut route,&request("POST","/api/files/edit",br#"{"path":"Notes/new.txt","content":"replacement"}"#));assert_eq!(status,200);assert_eq!(reader.bytes(),b"created");
    let(status,_)=json_request(&mut route,&request("POST","/api/files/delete",br#"{"path":"Notes"}"#));assert_eq!(status,501);assert_eq!(route.library().read_text("Notes/new.txt").unwrap().content,"replacement");
    let(status,body)=json_request(&mut route,&request("POST","/api/files/delete",br#"{"path":"Notes/new.txt"}"#));assert_eq!(status,200);assert_eq!(body,serde_json::json!({"success":true,"message":"File deleted"}));assert_eq!(reader.bytes(),b"created");let(status,body)=json_request(&mut route,&request("POST","/api/files/delete",br#"{"path":"Notes"}"#));assert_eq!(status,200);assert_eq!(body,serde_json::json!({"success":true,"message":"Folder deleted"}));
    let(status,_)=json_request(&mut route,&request("POST","/api/files/create",br#"{"path":"notes.txt","content":"duplicate"}"#));assert_eq!(status,409);assert_eq!(route.library().read_text("notes.txt").unwrap().content,"original");
    for body in [br#"{"path":"../escape","content":"bad"}"#.as_slice(),br#"{"path":"","content":"bad"}"#,br#"{"path":"new.txt"}"#]{let(status,_)=json_request(&mut route,&request("POST","/api/files/create",body));assert_eq!(status,400);}
    let(status,_)=json_request(&mut route,&request("POST","/api/files/create",br#"{"path":"binary.bin","base64Content":"eA=="}"#));assert_eq!(status,501);
}
#[test]
fn every_file_mutation_allocation_rejection_preserves_namespace_payload_revision_and_request_ownership(){
    for operation in 0..3{let mut reached=false;for allocation in 1..160{let mut route=writable_resource_route();route.activate(Generation(1)).unwrap();let req=match operation{0=>request("POST","/api/files/create",br#"{"path":"new.txt","content":"created"}"#),1=>request("POST","/api/files/create",br#"{"type":"folder","path":"New"}"#),_=>request("POST","/api/files/delete",br#"{"path":"notes.txt"}"#)};let revision=route.library().revision();FAIL_AT.with(|v|v.set(allocation));let result=route.start(Generation(1),&req);let left=FAIL_AT.with(|v|v.replace(0));if left!=0{result.unwrap();finish(&mut route);reached=true;break;}assert_eq!(result,Err(Error::Capacity));assert_eq!(route.active(),0);assert_eq!(route.library().revision(),revision);assert_eq!(route.library().read_text("notes.txt").unwrap().content,"original");assert_eq!(route.library().entry("new.txt"),Err(aluminos_derp::native_backend::BackendError::Missing));assert_eq!(route.library().entry("New"),Err(aluminos_derp::native_backend::BackendError::Missing));route.start(Generation(1),&req).unwrap();finish(&mut route);}assert!(reached);}
}
#[test]
fn creation_capability_and_read_only_policy_fail_honestly_without_mutation(){
    let mut absent=route();absent.activate(Generation(1)).unwrap();let(status,_)=json_request(&mut absent,&request("POST","/api/files/create",br#"{"path":"new.txt","content":"new"}"#));assert_eq!(status,501);
    let mut files=aluminos_filesystem::resource::ResourceVolume::empty(usize::MAX);files.install_file("/notes.txt",b"original").unwrap();let mut read_only=Route::new(Library::new(files,"/",false).unwrap(),ASSETS).unwrap().with_file_creation();read_only.activate(Generation(1)).unwrap();let revision=read_only.library().revision();for(path,body)in[("/api/files/create",br#"{"path":"new.txt","content":"new"}"#.as_slice()),("/api/files/create",br#"{"path":"New","type":"folder"}"#),("/api/files/delete",br#"{"path":"notes.txt"}"#)]{let(status,_)=json_request(&mut read_only,&request("POST",path,body));assert_eq!(status,403);assert_eq!(read_only.library().revision(),revision);}assert_eq!(read_only.library().read_text("notes.txt").unwrap().content,"original");
}

fn transfer_route()->Route<aluminos_filesystem::resource::ResourceVolume>{
    let mut fs=aluminos_filesystem::resource::ResourceVolume::empty(1024);
    fs.create_dir("/folder").unwrap();fs.install_file("/folder/notes.txt",b"original").unwrap();
    Route::new(Library::new(fs,"/",true).unwrap(),ASSETS).unwrap().with_file_transfer().with_file_creation()
}
fn drain_transfer(route:&mut Route<aluminos_filesystem::resource::ResourceVolume>, stream:aluminos_derp::local::Key)->(Vec<u16>,String){
    let mut statuses=Vec::new();let mut events=String::new();
    while let Some(delivery)=route.take().unwrap(){
        match delivery.output(){Output::Headers{status,..}=>statuses.push(*status),Output::Body(bytes)if delivery.key()==stream=>events.push_str(std::str::from_utf8(bytes).unwrap()),_=>{}}
        route.complete(delivery).unwrap();
    }(statuses,events)
}
#[test]
fn rename_copy_routes_publish_real_path_mutations_and_preserve_reader_versions(){
    let mut route=transfer_route();route.activate(Generation(1)).unwrap();
    let stream=route.start(Generation(1),&request("GET","/api/events/stream",b"")).unwrap();finish(&mut route);
    let old=route.library().reader("folder/notes.txt").unwrap();
    route.start(Generation(1),&request("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"renamed"}"#)).unwrap();
    let(statuses,events)=drain_transfer(&mut route,stream);assert_eq!(statuses,[200]);
    let mutation:serde_json::Value=serde_json::from_str(events.lines().find_map(|line|line.strip_prefix("data: ").filter(|line|line.contains("path-moved"))).unwrap()).unwrap();
    assert_eq!(mutation,serde_json::json!({"type":"path-moved","oldPath":"folder","newPath":"renamed"}));
    assert_eq!(route.library().read_text("renamed/notes.txt").unwrap().content,"original");
    assert_eq!(route.library().entry("folder"),Err(aluminos_derp::native_backend::BackendError::Missing));
    route.start(Generation(1),&request("POST","/api/files/copy",br#"{"sourcePath":"renamed/notes.txt","destinationDir":""}"#)).unwrap();
    let(statuses,events)=drain_transfer(&mut route,stream);assert_eq!(statuses,[200]);assert!(events.contains("files-changed"));assert!(!events.contains("path-moved"));
    route.library().save_text("notes.txt","copy changed",None).unwrap();
    assert_eq!(old.bytes(),b"original");assert_eq!(route.library().read_text("renamed/notes.txt").unwrap().content,"original");
    route.stop(Generation(1));finish(&mut route);route.activate(Generation(2)).unwrap();
    assert_eq!(route.start(Generation(1),&request("POST","/api/files/rename",br#"{"oldPath":"renamed","newPath":"stale"}"#)),Err(Error::Stale));
    assert!(route.take().unwrap().is_none());
}
#[test]
fn every_rename_preparation_allocation_rejection_preserves_namespace_revision_and_event_queue(){
    let rename=request("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"renamed"}"#);
    let mut reached=false;let mut rejected=0;
    for allocation in 1..160{
        let mut route=transfer_route();route.activate(Generation(1)).unwrap();
        let stream=route.start(Generation(1),&request("GET","/api/events/stream",b"")).unwrap();finish(&mut route);
        FAIL_AT.with(|v|v.set(allocation));let result=route.start(Generation(1),&rename);let left=FAIL_AT.with(|v|v.replace(0));
        if left!=0{result.unwrap();reached=true;break;}
        rejected+=1;assert_eq!(result,Err(Error::Capacity));assert_eq!(route.active(),1);assert_eq!(route.library().revision(),1);
        assert_eq!(route.library().read_text("folder/notes.txt").unwrap().content,"original");assert_eq!(route.library().entry("renamed"),Err(aluminos_derp::native_backend::BackendError::Missing));
        let(_,events)=drain_transfer(&mut route,stream);assert!(!events.contains("path-moved"));
        route.start(Generation(1),&rename).unwrap();let(statuses,events)=drain_transfer(&mut route,stream);assert_eq!(statuses,[200]);assert_eq!(events.matches("path-moved").count(),1);
    }assert!(reached&&rejected>=8);
}
#[test]
fn renamed_event_survives_ledger_backpressure_in_order_and_cancel_discards_old_generation(){
    let mut route=transfer_route();route.activate(Generation(1)).unwrap();
    let stream=route.start(Generation(1),&request("GET","/api/events/stream",b"")).unwrap();finish(&mut route);
    for(old,new)in[("folder","second"),("second","third")]{let body=serde_json::to_vec(&serde_json::json!({"oldPath":old,"newPath":new})).unwrap();route.start(Generation(1),&request("POST","/api/files/rename",&body)).unwrap();}
    FAIL_AT.with(|v|v.set(1));let delivery=route.take().unwrap().unwrap();let left=FAIL_AT.with(|v|v.replace(0));assert_eq!(left,0);assert!(!matches!(delivery.output(),Output::Body(_)));route.complete(delivery).unwrap();
    let(_,events)=drain_transfer(&mut route,stream);assert_eq!(events.matches("path-moved").count(),2);assert!(events.find("folder").unwrap()<events.find("third").unwrap());
    route.start(Generation(1),&request("POST","/api/files/rename",br#"{"oldPath":"third","newPath":"fourth"}"#)).unwrap();route.stop(Generation(1));finish(&mut route);route.activate(Generation(2)).unwrap();
    let stream2=route.start(Generation(2),&request("GET","/api/events/stream",b"")).unwrap();let(_,events)=drain_transfer(&mut route,stream2);assert!(!events.contains("path-moved"));
}

#[test]
fn queued_path_event_survives_later_resync_failure_until_exact_body_ack(){
    let mut route=transfer_route();route.activate(Generation(1)).unwrap();
    let stream=route.start(Generation(1),&request("GET","/api/events/stream",b"")).unwrap();finish(&mut route);
    route.start(Generation(1),&request("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"renamed"}"#)).unwrap();
    route.library().save_text("renamed/notes.txt","later revision",None).unwrap();
    // First allocation enqueues the prepared event; the next would be generic
    // resync construction. It must wait for the retained path event's real ACK.
    FAIL_AT.with(|v|v.set(2));let event=route.take().unwrap().unwrap();let left=FAIL_AT.with(|v|v.replace(0));
    assert_eq!(left,1);assert_eq!(event.key(),stream);assert!(matches!(event.output(),Output::Body(body)if std::str::from_utf8(body).unwrap().contains("path-moved")));
    let token=event.token();route.return_delivery(event).unwrap();
    let event=loop{let delivery=route.take().unwrap().unwrap();if delivery.key()==stream{break delivery;}route.complete(delivery).unwrap();};
    assert_ne!(event.token(),token);assert_eq!(route.decision(&event),Decision::Deliver);
    FAIL_AT.with(|v|v.set(1));let other=route.take().unwrap();let left=FAIL_AT.with(|v|v.replace(0));assert_eq!(left,1);if let Some(other)=other{route.complete(other).unwrap();}
    route.complete(event).unwrap();
    // Once the actual path bytes are acknowledged, ordinary resync allocation
    // failure may close the stream for reconnect without losing that mutation.
    FAIL_AT.with(|v|v.set(1));let terminal=route.take().unwrap().unwrap();let left=FAIL_AT.with(|v|v.replace(0));assert_eq!(left,0);assert_eq!(terminal.key(),stream);assert!(matches!(terminal.output(),Output::Finish));assert_eq!(route.decision(&terminal),Decision::CancelledFinish);route.complete(terminal).unwrap();finish(&mut route);
    assert_eq!(route.library().read_text("renamed/notes.txt").unwrap().content,"later revision");
}

#[test]
fn transfer_routes_reject_missing_capability_malformed_requests_and_conflicts_honestly(){
    let mut missing=route();missing.activate(Generation(1)).unwrap();
    assert_eq!(json_request(&mut missing,&request("POST","/api/files/rename",br#"{"oldPath":"notes.txt","newPath":"new.txt"}"#)).0,501);
    let mut route=transfer_route();route.activate(Generation(1)).unwrap();
    for(method,path,body,status)in[
        ("GET","/api/files/rename",b"".as_slice(),501),
        ("POST","/api/files/rename",br#"{"oldPath":true,"newPath":"new"}"#.as_slice(),400),
        ("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"folder"}"#.as_slice(),409),
        ("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"../escape"}"#.as_slice(),400),
        ("POST","/api/files/copy",br#"{"sourcePath":"missing","destinationDir":""}"#.as_slice(),404),
        ("POST","/api/files/rename",br#"{"oldPath":"missing","newPath":"new"}"#.as_slice(),404),
    ]{assert_eq!(json_request(&mut route,&request(method,path,body)).0,status);assert_eq!(route.library().revision(),1);assert_eq!(route.library().read_text("folder/notes.txt").unwrap().content,"original");}
}

#[test]
fn real_file_jobs_copy_move_conflict_cancel_and_logical_counter_contract(){
    let mut route=transfer_route();route.activate(Generation(1)).unwrap();
    let(status,started)=json_request(&mut route,&request("POST","/api/file-jobs",br#"{"operation":"copy","paths":["folder","folder/notes.txt","folder"],"destination":"","conflict":"keepBoth"}"#));assert_eq!(status,200);let id=started["id"].as_str().unwrap();assert!(id.starts_with("local-1-"));
    let(status,progress)=json_request(&mut route,&request("GET",&format!("/api/file-jobs/{id}"),b""));assert_eq!(status,200);assert_eq!(progress["status"],"completed");assert_eq!(progress["bytes"],8);assert_eq!(progress["total"],1);assert_eq!(progress["completed"],1);assert_eq!(progress["skipped"],0);assert_eq!(progress["errors"],serde_json::json!([]));assert_eq!(route.library().read_text("folder (2)/notes.txt").unwrap().content,"original");
    route.library().create_directory("destination").unwrap();
    let(_,started)=json_request(&mut route,&request("POST","/api/file-jobs",br#"{"operation":"move","paths":["folder/notes.txt"],"destination":"destination"}"#));let id=started["id"].as_str().unwrap();
    let(_,progress)=json_request(&mut route,&request("GET",&format!("/api/file-jobs/{id}"),b""));assert_eq!(progress["bytes"],8);assert_eq!(progress["status"],"completed");assert_eq!(route.library().entry("folder/notes.txt"),Err(aluminos_derp::native_backend::BackendError::Missing));
    let(_,started)=json_request(&mut route,&request("POST","/api/file-jobs",br#"{"operation":"copy","paths":["destination/notes.txt"],"destination":"destination"}"#));let id=started["id"].as_str().unwrap();let path=format!("/api/file-jobs/{id}");
    let(_,progress)=json_request(&mut route,&request("GET",&path,b""));assert_eq!(progress["status"],"conflict");assert_eq!(progress["conflict"],"destination/notes.txt");
    assert_eq!(json_request(&mut route,&request("POST",&format!("{path}/conflict"),br#"{"choice":"keepBoth","all":false}"#)).0,200);
    let(_,progress)=json_request(&mut route,&request("GET",&path,b""));assert_eq!(progress["status"],"completed");assert_eq!(progress["bytes"],8);
    let(_,started)=json_request(&mut route,&request("POST","/api/file-jobs",br#"{"operation":"copy","paths":["destination/notes.txt"],"destination":"destination"}"#));let path=format!("/api/file-jobs/{}",started["id"].as_str().unwrap());
    assert_eq!(json_request(&mut route,&request("POST",&format!("{path}/cancel"),b"{}")).0,200);let(_,progress)=json_request(&mut route,&request("GET",&path,b""));assert_eq!(progress["status"],"cancelled");assert_eq!(progress["bytes"],0);
    let(_,list)=json_request(&mut route,&request("GET","/api/file-jobs",b""));assert_eq!(list.as_array().unwrap().len(),4);
    route.stop(Generation(1));finish(&mut route);route.activate(Generation(2)).unwrap();assert_eq!(json_request(&mut route,&request("GET",&path,b"{}")).0,404);
}
#[test]
fn every_job_wire_admission_allocation_failure_rejects_without_publishing_id_or_namespace(){
    let submit=request("POST","/api/file-jobs",br#"{"operation":"copy","paths":["folder"],"destination":"","conflict":"keepBoth"}"#);let mut reached=false;let mut rejected=0;
    for allocation in 1..160{
        let mut route=transfer_route();route.activate(Generation(1)).unwrap();FAIL_AT.with(|v|v.set(allocation));let result=route.start(Generation(1),&submit);let left=FAIL_AT.with(|v|v.replace(0));
        if left!=0{result.unwrap();reached=true;break;}
        rejected+=1;assert_eq!(result,Err(Error::Capacity));assert_eq!(route.active(),0);assert_eq!(route.library().revision(),1);assert_eq!(route.library().entry("folder (2)"),Err(aluminos_derp::native_backend::BackendError::Missing));
        let(_,records)=json_request(&mut route,&request("GET","/api/file-jobs",b""));assert_eq!(records,serde_json::json!([]));let(status,started)=json_request(&mut route,&submit);assert_eq!(status,200);assert_eq!(started["id"],"local-1-1");
    }assert!(reached&&rejected>=10);
}

#[test]
fn file_job_cancel_before_poll_and_stop_before_poll_never_transfer(){
    let mut route=transfer_route();route.activate(Generation(1)).unwrap();
    let submit=request("POST","/api/file-jobs",br#"{"operation":"copy","paths":["folder"],"destination":"","conflict":"keepBoth"}"#);
    route.start(Generation(1),&submit).unwrap();route.start(Generation(1),&request("POST","/api/file-jobs/local-1-1/cancel",b"{}")).unwrap();finish(&mut route);
    let(_,progress)=json_request(&mut route,&request("GET","/api/file-jobs/local-1-1",b""));assert_eq!(progress["status"],"cancelled");assert_eq!(progress["bytes"],0);assert_eq!(route.library().revision(),1);
    route.start(Generation(1),&submit).unwrap();route.stop(Generation(1));finish(&mut route);route.activate(Generation(2)).unwrap();
    assert_eq!(route.library().entry("folder (2)"),Err(aluminos_derp::native_backend::BackendError::Missing));let(_,list)=json_request(&mut route,&request("GET","/api/file-jobs",b""));assert_eq!(list,serde_json::json!([]));
}
#[test]
fn each_job_poll_allocation_failure_reports_capacity_without_namespace_or_false_bytes(){
    let submit=request("POST","/api/file-jobs",br#"{"operation":"copy","paths":["folder"],"destination":"","conflict":"keepBoth"}"#);let mut reached=false;let mut rejected=0;
    for allocation in 1..160{
        let mut route=transfer_route();route.activate(Generation(1)).unwrap();route.start(Generation(1),&submit).unwrap();
        FAIL_AT.with(|v|v.set(allocation));let delivery=route.take().unwrap().unwrap();let left=FAIL_AT.with(|v|v.replace(0));route.complete(delivery).unwrap();finish(&mut route);
        let(_,progress)=json_request(&mut route,&request("GET","/api/file-jobs/local-1-1",b""));
        if left!=0{assert_eq!(progress["status"],"completed");assert_eq!(progress["bytes"],8);reached=true;break;}
        rejected+=1;assert_eq!(progress["status"],"failed");assert_eq!(progress["bytes"],0);assert_eq!(progress["errors"][0]["message"],"Native capacity unavailable");assert_eq!(route.library().revision(),1);assert_eq!(route.library().entry("folder (2)"),Err(aluminos_derp::native_backend::BackendError::Missing));
    }assert!(reached&&rejected>=10);
}

#[test]
fn native_move_job_broadcasts_retained_path_events_to_each_live_stream(){
    let mut route=transfer_route();route.activate(Generation(1)).unwrap();route.library().create_directory("Moved").unwrap();
    let a=route.start(Generation(1),&request("GET","/api/events/stream",b"")).unwrap();finish(&mut route);let b=route.start(Generation(1),&request("GET","/api/events/stream",b"")).unwrap();finish(&mut route);
    route.start(Generation(1),&request("POST","/api/file-jobs",br#"{"operation":"move","paths":["folder"],"destination":"Moved"}"#)).unwrap();
    let event=loop{let delivery=route.take().unwrap().unwrap();if delivery.key()==a&&matches!(delivery.output(),Output::Body(_)){break delivery;}route.complete(delivery).unwrap();};
    assert!(matches!(event.output(),Output::Body(bytes)if std::str::from_utf8(bytes).unwrap().contains("path-moved")));
    route.cancel(a);assert_eq!(route.decision(&event),Decision::Skip);route.complete(event).unwrap();let(_,events)=drain_transfer(&mut route,b);
    assert_eq!(events.matches("path-moved").count(),1);assert!(events.contains("Moved/folder"));assert_eq!(route.library().read_text("Moved/folder/notes.txt").unwrap().content,"original");
    route.cancel(b);finish(&mut route);assert_eq!(route.active(),0);
}
#[test]
fn job_wire_rejects_unsupported_and_malformed_operations_without_source_mutation(){
    let mut route=transfer_route();route.activate(Generation(1)).unwrap();
    for(body,status)in[
        (br#"{"operation":"copy","paths":[],"destination":""}"#.as_slice(),400),
        (br#"{"operation":"copy","paths":[true],"destination":""}"#.as_slice(),400),
        (br#"{"operation":"copy","paths":["../escape"],"destination":""}"#.as_slice(),400),
        (br#"{"operation":"trash","paths":["folder"],"destination":""}"#.as_slice(),501),
        (br#"{"operation":"delete","paths":["folder"],"destination":""}"#.as_slice(),501),
        (br#"{"operation":"createArchive","paths":["folder"],"destination":""}"#.as_slice(),501),
        (br#"{"operation":"copy","paths":["folder"],"destination":"","conflict":"unknown"}"#.as_slice(),400),
    ]{assert_eq!(json_request(&mut route,&request("POST","/api/file-jobs",body)).0,status);assert_eq!(route.library().revision(),1);}
    let(status,started)=json_request(&mut route,&request("POST","/api/file-jobs",br#"{"operation":"copy","paths":["\\folder\\"],"destination":"","conflict":"skip"}"#));assert_eq!(status,200);assert_eq!(started["id"],"local-1-1");
    for path in ["/api/file-jobs/local-2-1","/api/file-jobs/local-01-1","/api/file-jobs/local-1-01"]{assert_eq!(json_request(&mut route,&request("GET",path,b"")).0,404);}
    let(_,progress)=json_request(&mut route,&request("GET","/api/file-jobs/local-1-1",b""));assert_eq!(progress["status"],"completed");assert_eq!(progress["skipped"],1);assert_eq!(progress["bytes"],0);
}


#[test]
fn file_rename_move_replace_and_delete_preserve_or_remove_real_editor_preferences(){
    let mut route=transfer_route();route.activate(Generation(1)).unwrap();
    for(path,body)in[("/api/settings/viewMode",br#"{"path":"folder","viewMode":"list"}"#.as_slice()),("/api/settings/sortOrder",br#"{"path":"folder","field":"size","direction":"desc"}"#.as_slice()),("/api/settings/autoSave",br#"{"filePath":"folder/notes.txt","enabled":false,"readOnly":true}"#.as_slice()),("/api/settings/autoSave",br#"{"filePath":"folder2/unrelated","enabled":true}"#.as_slice())]{assert_eq!(json_request(&mut route,&request("POST",path,body)).0,200);}
    assert_eq!(json_request(&mut route,&request("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"renamed"}"#)).0,200);
    let(_,settings)=json_request(&mut route,&request("GET","/api/settings",b""));assert_eq!(settings["autoSave"]["renamed/notes.txt"],serde_json::json!({"enabled":false,"readOnly":true}));assert!(settings["autoSave"].get("folder/notes.txt").is_none());assert_eq!(settings["viewModes"]["renamed"],"list");assert_eq!(settings["sortOrders"]["renamed"]["field"],"size");
    route.library().create_directory("Moved").unwrap();
    assert_eq!(json_request(&mut route,&request("POST","/api/file-jobs",br#"{"operation":"move","paths":["renamed/notes.txt"],"destination":"Moved"}"#)).0,200);
    let(_,settings)=json_request(&mut route,&request("GET","/api/settings",b""));assert_eq!(settings["autoSave"]["Moved/notes.txt"]["readOnly"],true);assert!(settings["autoSave"].get("renamed/notes.txt").is_none());
    route.library().create_text("notes.txt","old target").unwrap();json_request(&mut route,&request("POST","/api/settings/autoSave",br#"{"filePath":"notes.txt","enabled":false,"readOnly":true}"#));
    assert_eq!(json_request(&mut route,&request("POST","/api/file-jobs",br#"{"operation":"copy","paths":["Moved/notes.txt"],"destination":"","conflict":"replace"}"#)).0,200);
    let(_,settings)=json_request(&mut route,&request("GET","/api/settings",b""));assert!(settings["autoSave"].get("notes.txt").is_none());assert_eq!(settings["autoSave"]["Moved/notes.txt"]["readOnly"],true);
    json_request(&mut route,&request("POST","/api/settings/autoSave",br#"{"filePath":"notes.txt","enabled":true}"#));assert_eq!(json_request(&mut route,&request("POST","/api/files/delete",br#"{"path":"notes.txt"}"#)).0,200);
    let(_,settings)=json_request(&mut route,&request("GET","/api/settings",b""));assert!(settings["autoSave"].get("notes.txt").is_none());assert!(settings["autoSave"].get("folder2/unrelated").is_some());
}
#[test]
fn each_path_metadata_mutation_allocation_failure_preserves_files_and_preference_snapshot(){
    let rename=request("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"renamed"}"#);let mut reached=false;let mut rejected=0;
    for allocation in 1..180{
        let mut route=transfer_route();route.activate(Generation(1)).unwrap();json_request(&mut route,&request("POST","/api/settings/autoSave",br#"{"filePath":"folder/notes.txt","enabled":false,"readOnly":true}"#));let(_,before)=json_request(&mut route,&request("GET","/api/settings",b""));
        FAIL_AT.with(|v|v.set(allocation));let result=route.start(Generation(1),&rename);let left=FAIL_AT.with(|v|v.replace(0));
        if left!=0{result.unwrap();finish(&mut route);reached=true;break;}
        rejected+=1;assert_eq!(result,Err(Error::Capacity));assert_eq!(route.library().revision(),1);assert_eq!(route.library().read_text("folder/notes.txt").unwrap().content,"original");let(_,after)=json_request(&mut route,&request("GET","/api/settings",b""));assert_eq!(after,before);
        assert_eq!(json_request(&mut route,&rename).0,200);let(_,after)=json_request(&mut route,&request("GET","/api/settings",b""));assert_eq!(after["autoSave"]["renamed/notes.txt"]["readOnly"],true);
    }assert!(reached&&rejected>=12);
}

#[test]
fn installed_target_policy_requires_windows_and_completion_drain_never_advances_jobs(){
    use aluminos_derp::Windows;use aluminos_derp_desktop::web_route::NAMESPACE;
    let mut route=transfer_route().with_retained_targets();route.activate(Generation(1)).unwrap();let revision=route.library().revision();
    let req=request("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"renamed"}"#);
    assert_eq!(route.start(Generation(1),&req),Err(Error::State));assert_eq!(route.active(),0);assert_eq!(route.library().revision(),revision);
    let mut wrong=Windows::memory_backed("wrong").unwrap();assert_eq!(route.start_with_windows(Generation(1),&req,&mut wrong),Err(Error::State));assert_eq!(route.library().revision(),revision);
    let mut windows=Windows::memory_backed(NAMESPACE).unwrap();let key=route.start_with_windows(Generation(1),&request("POST","/api/file-jobs",br#"{"operation":"move","paths":["folder"],"destination":"","conflict":"keepBoth"}"#),&mut windows).unwrap();
    assert!(matches!(route.take(),Err(Error::State)));while let Some(delivery)=route.take_without_mutations().unwrap(){assert_eq!(delivery.key(),key);route.complete(delivery).unwrap();}assert_eq!(route.library().revision(),revision);assert!(route.library().entry("folder (2)").is_err());
    route.stop(Generation(1));while let Some(delivery)=route.take_without_mutations().unwrap(){route.complete(delivery).unwrap();}assert_eq!(route.library().revision(),revision);assert!(route.retired(Generation(1)));
}

fn retained_windows()->(aluminos_derp::Windows,aluminos_desktop::Desktop,aluminos_desktop::shell::Registry,aluminos_derp::AppId){
    let mut windows=aluminos_derp::Windows::memory_backed(aluminos_derp_desktop::web_route::NAMESPACE).unwrap();let mut desktop=aluminos_desktop::Desktop::new(1024,768).unwrap();let mut registry=aluminos_desktop::shell::Registry::new(1);
    let app=windows.open(&mut desktop,&mut registry,aluminos_derp::Target::new("folder/notes.txt",aluminos_derp::Kind::Text,true).unwrap(),aluminos_scene::Rect{x:20,y:40,width:640,height:480}).unwrap();let view=windows.view(&registry,app).unwrap();windows.ready(&registry,view).unwrap();(windows,desktop,registry,app)
}
fn finish_with_windows<F:aluminos_filesystem::AtomicReplace+aluminos_filesystem::ReadSnapshot>(route:&mut Route<F>,windows:&mut aluminos_derp::Windows){while let Some(delivery)=route.take_with_windows(windows).unwrap(){route.complete(delivery).unwrap();}}
#[test]
fn actual_route_move_retargets_closed_history_and_cold_reopen_resolves_saved_source_and_retained_lease(){
    let mut route=transfer_route().with_retained_targets();route.activate(Generation(1)).unwrap();let(mut windows,mut desktop,mut registry,app)=retained_windows();let old=route.library().reader("folder/notes.txt").unwrap();let view=windows.view(&registry,app).unwrap();let close=windows.begin_close(&mut registry,view).unwrap();windows.finish_close(&mut desktop,&mut registry,close,true).unwrap();
    let req=request("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"renamed"}"#);route.start_with_windows(Generation(1),&req,&mut windows).unwrap();finish_with_windows(&mut route,&mut windows);
    let fresh=windows.reopen(&mut desktop,&mut registry,app).unwrap();assert_ne!(fresh,view);let target=windows.ready(&registry,fresh).unwrap();assert_eq!(target.path,"renamed/notes.txt");assert!(target.reader);assert_eq!(route.library().read_text(&target.path).unwrap().content,"original");route.library().save_text(&target.path,"new version",None).unwrap();assert_eq!(old.bytes(),b"original");
    route.start_with_windows(Generation(1),&request("POST","/api/files/delete",br#"{"path":"renamed/notes.txt"}"#),&mut windows).unwrap();finish_with_windows(&mut route,&mut windows);assert_eq!(windows.app_for_view(&registry,fresh),Ok(app));let close=windows.begin_close(&mut registry,fresh).unwrap();windows.finish_close(&mut desktop,&mut registry,close,true).unwrap();assert_eq!(windows.last_closed(),None);assert_eq!(windows.reopen(&mut desktop,&mut registry,app),Err(aluminos_derp::Error::State));assert_eq!(old.bytes(),b"original");
}
#[test]
fn all_route_target_preparation_and_storage_allocation_rejections_preserve_policy_and_retry(){
    let req=request("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"renamed"}"#);let mut reached=false;let mut failures=0;
    for allocation in 1..256{
        let mut route=transfer_route().with_retained_targets();route.activate(Generation(1)).unwrap();let(mut windows,_desktop,registry,app)=retained_windows();let view=windows.view(&registry,app).unwrap();
        FAIL_AT.with(|flag|flag.set(allocation));let result=route.start_with_windows(Generation(1),&req,&mut windows);let left=FAIL_AT.with(|flag|flag.replace(0));
        if left!=0{result.unwrap();finish_with_windows(&mut route,&mut windows);assert_eq!(windows.target(&registry,view).unwrap().path,"renamed/notes.txt");reached=true;break;}
        failures+=1;assert_eq!(result,Err(Error::Capacity));assert_eq!(route.active(),0);assert_eq!(route.library().revision(),1);assert_eq!(route.library().read_text("folder/notes.txt").unwrap().content,"original");assert_eq!(windows.target(&registry,view).unwrap().path,"folder/notes.txt");
        route.start_with_windows(Generation(1),&req,&mut windows).unwrap();finish_with_windows(&mut route,&mut windows);assert_eq!(windows.target(&registry,view).unwrap().path,"renamed/notes.txt");
    }assert!(reached&&failures>10);
}

#[test]
fn installed_target_commit_retains_path_event_until_actual_body_ack_during_busy_drain(){
    let mut route=transfer_route().with_retained_targets();route.activate(Generation(1)).unwrap();let(mut windows,_desktop,registry,app)=retained_windows();let view=windows.view(&registry,app).unwrap();
    let stream=route.start_with_windows(Generation(1),&request("GET","/api/events/stream",b""),&mut windows).unwrap();finish_with_windows(&mut route,&mut windows);
    route.start_with_windows(Generation(1),&request("POST","/api/files/rename",br#"{"oldPath":"folder","newPath":"renamed"}"#),&mut windows).unwrap();let event=route.take_with_windows(&mut windows).unwrap().unwrap();assert_eq!(event.key(),stream);assert!(matches!(event.output(),Output::Body(bytes)if std::str::from_utf8(bytes).unwrap().contains("path-moved")));assert_eq!(windows.target(&registry,view).unwrap().path,"renamed/notes.txt");
    route.library().save_text("renamed/notes.txt","later version",None).unwrap();FAIL_AT.with(|flag|flag.set(1));let other=route.take_without_mutations().unwrap();let left=FAIL_AT.with(|flag|flag.replace(0));assert_eq!(left,1,"resync must not overtake the unacknowledged path event");if let Some(other)=other{route.complete(other).unwrap();}
    route.return_delivery(event).unwrap();let event=loop{let delivery=route.take_without_mutations().unwrap().unwrap();if delivery.key()==stream{break delivery;}route.complete(delivery).unwrap();};assert!(matches!(event.output(),Output::Body(bytes)if std::str::from_utf8(bytes).unwrap().contains("path-moved")));route.complete(event).unwrap();
    FAIL_AT.with(|flag|flag.set(1));let first=route.take_without_mutations().unwrap().unwrap();let left=FAIL_AT.with(|flag|flag.replace(0));assert_eq!(left,0);let terminal=if first.key()==stream{first}else{route.complete(first).unwrap();loop{let delivery=route.take_without_mutations().unwrap().unwrap();if delivery.key()==stream{break delivery;}route.complete(delivery).unwrap();}};assert_eq!(terminal.key(),stream);assert_eq!(route.decision(&terminal),Decision::CancelledFinish);route.complete(terminal).unwrap();finish_with_windows(&mut route,&mut windows);assert_eq!(windows.target(&registry,view).unwrap().path,"renamed/notes.txt");
}
