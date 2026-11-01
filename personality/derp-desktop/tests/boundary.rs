use aluminos_derp_desktop::*;
use aluminos_derp::{Windows,Target,Kind,ViewId,Error};
use aluminos_desktop::{Desktop,shell::Registry};
use std::cell::{RefCell,Cell};
// Both exported-boundary fixtures share the ONE Runtime entry guard. Their
// thread-local fake owner identities must not concurrently claim that owner.
static TEST_LOCK:std::sync::Mutex<()>=std::sync::Mutex::new(());
thread_local! {
    static STATE:RefCell<Option<(Windows,Desktop,Registry)>>=const{RefCell::new(None)};
    static OWNER:Cell<bool>=const{Cell::new(true)};
    static NATIVE:Cell<bool>=const{Cell::new(false)};
    static OPENS:RefCell<Vec<String>>=const{RefCell::new(Vec::new())};
    static RESOLVED:RefCell<Vec<Target>>=const{RefCell::new(Vec::new())};
    static CLOSES:RefCell<Vec<(ViewId,u64)>>=const{RefCell::new(Vec::new())};
    static CLOSE_FAIL:Cell<bool>=const{Cell::new(false)};
    static STOPPED:Cell<bool>=const{Cell::new(false)};
    static NATIVE_AVAILABLE:Cell<bool>=const{Cell::new(false)};
    static REOPEN_TRACE_ENABLED:Cell<bool>=const{Cell::new(false)};
    static REOPEN_TRACES:RefCell<Vec<(Option<ViewId>,ReopenTrace)>>=const{RefCell::new(Vec::new())};
    static REOPEN_FAIL:Cell<Option<Error>>=const{Cell::new(None)};
    static REOPEN_NESTED:Cell<u8>=const{Cell::new(0)};
}
thread_local!{
    static TRACK_CLIPBOARD:Cell<bool>=const{Cell::new(false)};
    static CLIPBOARD_ALLOCS:Cell<usize>=const{Cell::new(0)};
    static REJECT_CLIPBOARD:Cell<bool>=const{Cell::new(false)};
}
struct ClipboardAllocator;
fn clipboard_allocation()->bool{
    if !TRACK_CLIPBOARD.try_with(Cell::get).unwrap_or(false){return false;}
    assert!(NATIVE.with(Cell::get));CLIPBOARD_ALLOCS.with(|count|count.set(count.get()+1));REJECT_CLIPBOARD.with(Cell::get)
}
// SAFETY: exact System pointer/layout forwarding, with rejection only while an
// explicitly armed synchronous clipboard output call owns the native mask.
unsafe impl std::alloc::GlobalAlloc for ClipboardAllocator{
    unsafe fn alloc(&self,layout:std::alloc::Layout)->*mut u8{if clipboard_allocation(){core::ptr::null_mut()}else{unsafe{std::alloc::System.alloc(layout)}}}
    unsafe fn realloc(&self,pointer:*mut u8,layout:std::alloc::Layout,size:usize)->*mut u8{if clipboard_allocation(){core::ptr::null_mut()}else{unsafe{std::alloc::System.realloc(pointer,layout,size)}}}
    unsafe fn dealloc(&self,pointer:*mut u8,layout:std::alloc::Layout){unsafe{std::alloc::System.dealloc(pointer,layout)}}
}
#[global_allocator]static CLIPBOARD_ALLOCATOR:ClipboardAllocator=ClipboardAllocator;
struct Backend;
struct Mask;
impl Drop for Mask {fn drop(&mut self){NATIVE.with(|n|assert!(n.replace(false)));}}
unsafe impl NativeServices for Backend {
    type Mask=Mask;
    fn is_owner(&self)->bool {OWNER.with(Cell::get)}
    fn enter_native(&self)->Mask {NATIVE.with(|n|assert!(!n.replace(true)));Mask}
    fn with_windows<R>(&self,f:impl FnOnce(&mut Windows,&mut Desktop,&mut Registry)->R)->R {
        assert!(NATIVE.with(Cell::get));
        STATE.with(|state|{let mut state=state.borrow_mut();let (w,d,r)=state.as_mut().unwrap();f(w,d,r)})
    }
    fn request_close(&self,view:ViewId,token:u64)->Result<(),Error>{
        if CLOSE_FAIL.with(Cell::get) {return Err(Error::Capacity);}
        CLOSES.with(|c|c.borrow_mut().push((view,token)));Ok(())
    }
    fn producer_stopped(&self,_view:ViewId)->bool {STOPPED.with(Cell::get)}
    fn connection_snapshot(&self,_view:ViewId)->Result<aluminos_derp::connection::Snapshot,aluminos_derp::connection::Failure>{
        assert!(NATIVE.with(Cell::get));let mut connection=aluminos_derp::connection::Connection::external(aluminos_derp::connection::Origin::parse("https://fixture.test")?);
        if NATIVE_AVAILABLE.with(Cell::get){connection.native_installed();}connection.snapshot()
    }
    fn request_open_resolved(&self,_view:ViewId,target:Target)->Result<(),Error>{assert!(NATIVE.with(Cell::get));RESOLVED.with(|r|r.borrow_mut().push(target));Ok(())}
    fn request_open(&self,view:ViewId,path:String,_reader:bool)->Result<(),Error> {
        assert!(NATIVE.with(Cell::get));
        // Simulated nested callback is rejected before any native borrow.
        assert!(!RUNTIME.live(view.0));
        let nested=REOPEN_NESTED.with(Cell::get);
        if nested!=0 {
            assert_eq!(RUNTIME.reopen_closed(view.0),Err(Error::State));
            if nested==2 {assert_eq!(RUNTIME.reopen_trace(view.0+1,0,0),0);}
            REOPEN_TRACES.with(|traces|assert!(traces.borrow().is_empty(),"nested busy observations must be omitted while the outer mask is live"));
        }
        OPENS.with(|p|p.borrow_mut().push(path));Ok(())
    }
    fn request_reopen(&self,_view:ViewId,observation:&mut ReopenObservation)->Result<(),Error>{
        assert!(NATIVE.with(Cell::get));observation.generation=Some(9);
        if let Some(error)=REOPEN_FAIL.with(Cell::get){observation.step=ReopenStep::Enqueue;Err(error)}else{observation.step=ReopenStep::NoHistory;Ok(())}
    }
    fn reopen_trace_enabled(&self)->bool{REOPEN_TRACE_ENABLED.with(Cell::get)}
    fn trace_reopen(&self,view:Option<ViewId>,event:ReopenTrace){
        assert!(!NATIVE.with(Cell::get));STATE.with(|state|assert!(state.try_borrow_mut().is_ok()));
        REOPEN_TRACES.with(|traces|traces.borrow_mut().push((view,event)));
    }
}
#[test]
fn reopen_observation_preserves_results_validates_abi_and_logs_after_all_entry_guards(){
    let _fixture=TEST_LOCK.lock().unwrap();OWNER.with(|v|v.set(true));
    let mut desktop=Desktop::new(1024,768).unwrap();let mut registry=Registry::new(1);let mut windows=Windows::new(4,"reopen-trace").unwrap();
    let app=windows.open(&mut desktop,&mut registry,Target::new("",Kind::Directory,false).unwrap(),aluminos_scene::Rect{x:48,y:88,width:720,height:520}).unwrap();let view=registry.view(app).unwrap().0;
    STATE.with(|state|*state.borrow_mut()=Some((windows,desktop,registry)));REOPEN_TRACES.with(|v|v.borrow_mut().clear());
    assert_eq!(RUNTIME.reopen_closed(view),Ok(()));REOPEN_TRACES.with(|v|assert!(v.borrow().is_empty(),"default tracing is off"));
    REOPEN_TRACE_ENABLED.with(|v|v.set(true));
    for (source,stage,status)in [(0,0,0),(view,3,0),(view,0,1),(view,1,2),(view,u32::MAX,0)]{assert_eq!(aluminos_derp_v1_reopen_trace(source,stage,status),1);}
    REOPEN_TRACES.with(|v|assert!(v.borrow().is_empty()));
    for (stage,status)in [(0,0),(1,1),(2,1)]{assert_eq!(aluminos_derp_v1_reopen_trace(view,stage,status),0);}
    REOPEN_TRACES.with(|v|assert_eq!(&*v.borrow(),&[(Some(ViewId(view)),ReopenTrace::BridgeBegin),(Some(ViewId(view)),ReopenTrace::BridgeLive(false)),(Some(ViewId(view)),ReopenTrace::BridgeResult(false))]));
    REOPEN_TRACES.with(|v|v.borrow_mut().clear());assert_eq!(RUNTIME.reopen_closed(view),Ok(()));
    REOPEN_TRACES.with(|v|assert!(matches!(v.borrow().last(),Some((Some(source),ReopenTrace::Runtime{admission:ReopenAdmission::Request,observation:ReopenObservation{step:ReopenStep::NoHistory,..},result:Ok(())}))if source.0==view)));
    REOPEN_FAIL.with(|v|v.set(Some(Error::Capacity)));assert_eq!(RUNTIME.reopen_closed(view),Err(Error::Capacity));
    REOPEN_TRACES.with(|v|assert!(matches!(v.borrow().last(),Some((_,ReopenTrace::Runtime{observation:ReopenObservation{step:ReopenStep::Enqueue,..},result:Err(Error::Capacity),..})))));
    REOPEN_FAIL.with(|v|v.set(None));assert_eq!(RUNTIME.reopen_closed(999),Err(Error::Unknown));
    REOPEN_TRACES.with(|v|assert!(matches!(v.borrow().last(),Some((_,ReopenTrace::Runtime{admission:ReopenAdmission::Source,observation:ReopenObservation{step:ReopenStep::NotObserved,..},result:Err(Error::Unknown)})))));
    OWNER.with(|v|v.set(false));assert_eq!(RUNTIME.reopen_closed(view),Err(Error::State));
    REOPEN_TRACES.with(|v|assert!(matches!(v.borrow().last(),Some((_,ReopenTrace::Runtime{admission:ReopenAdmission::Owner,result:Err(Error::State),..})))));OWNER.with(|v|v.set(true));
    for mode in [1,2]{REOPEN_TRACES.with(|v|v.borrow_mut().clear());REOPEN_NESTED.with(|v|v.set(mode));assert_eq!(RUNTIME.open(view,String::new(),false),Ok(()));REOPEN_TRACES.with(|v|assert!(v.borrow().is_empty(),"guard drop must not flush or log nested denial"));}
    REOPEN_NESTED.with(|v|v.set(0));REOPEN_TRACE_ENABLED.with(|v|v.set(false));assert!(!NATIVE.with(Cell::get));
}
#[test]
fn caller_owned_snapshot_converts_the_installed_capability_scalar(){
    let _fixture=TEST_LOCK.lock().unwrap();
    for installed in [false,true]{NATIVE_AVAILABLE.with(|available|available.set(installed));let mut output=connection::Output::default();
        // SAFETY: aligned local demand output, with zero-capacity buffers.
        assert_eq!(unsafe{RUNTIME.connection_into(2,&mut output)},Err(aluminos_derp::connection::Failure::Capacity));
        assert_eq!(output.in_os_available,u32::from(installed));assert_eq!(core::mem::size_of_val(&output),80);assert_eq!(core::mem::offset_of!(connection::Output,origin),32);
    }
}
static BACKEND:Backend=Backend;
static RUNTIME:Runtime<Backend>=Runtime::new(&BACKEND);
aluminos_derp_desktop::export_derp!(RUNTIME);
fn bytes(s:&str)->Bytes {Bytes{data:s.as_ptr(),size:s.len()}}
#[test]
fn actual_exports_admit_owner_validate_ranges_and_reject_retired_views() {
    let _fixture=TEST_LOCK.lock().unwrap();
    use aluminos_desktop::shell::WindowRole;
    // Browser shares the composition-owned registry with the apps.
    let mut d=Desktop::new(1024,768).unwrap();let mut r=Registry::new(10);
    let bounds=aluminos_scene::Rect{x:32,y:40,width:640,height:480};
    r.create(&mut d,WindowRole::Browser,bounds,aluminos_scene::Color::rgba(0,0,0,255)).unwrap();
    let mut w=Windows::new(4,"host-library").unwrap();
    let app=w.open(&mut d,&mut r,Target::new("Media",Kind::Directory,false).unwrap(),bounds).unwrap();
    let view=r.view(app).unwrap().0;
    STATE.with(|s|*s.borrow_mut()=Some((w,d,r)));
    assert_eq!(aluminos_derp_v1_live(view),1);assert_eq!(aluminos_derp_v1_live(999),0);
    let mut storage=[0;8192];let mut output=TargetOutput{path:storage.as_mut_ptr(),capacity:1,size:0,kind:0,reader:0};
    assert_eq!(unsafe{aluminos_derp_v1_ready(view,&mut output)},1);
    assert_eq!(output.size,5);
    output.capacity=5; // Exact demand, rather than a fixed bridge minimum.
    assert_eq!(unsafe{aluminos_derp_v1_ready(view,&mut output)},0);
    assert_eq!(&storage[..output.size],b"Media");assert_eq!(output.kind,0);
    assert_eq!(unsafe{aluminos_derp_v1_ready(view,&mut output)},1);
    let bad=[255u8];let bad=Bytes{data:bad.as_ptr(),size:1};
    assert_eq!(unsafe{aluminos_derp_v1_open(view,bad,0)},1);
    unsafe {
        assert_eq!(aluminos_derp_v1_open(view,bytes("arm-notes.txt"),0),0);
        assert_eq!(aluminos_derp_v1_open(view,bytes(""),0),0);
        let path="long/".to_string()+&"x".repeat(65536);
        let long_view=STATE.with(|state|{
            let mut state=state.borrow_mut();let(w,d,r)=state.as_mut().unwrap();
            let app=w.open(d,r,Target::new(&path,Kind::Image,false).unwrap(),bounds).unwrap();r.view(app).unwrap().0
        });
        let mut out=TargetOutput{path:core::ptr::null_mut(),capacity:0,size:0,kind:0,reader:0};
        // A demand query does not consume the native ready handshake.
        assert_eq!(aluminos_derp_v1_ready(long_view,&mut out),1);assert_eq!(out.size,path.len());
        let mut buffer=vec![0;out.size];out.path=buffer.as_mut_ptr();out.capacity=buffer.len();
        assert_eq!(aluminos_derp_v1_ready(long_view,&mut out),0);
        assert_eq!(&buffer[..out.size],path.as_bytes());assert_eq!(out.kind,1);
        assert_eq!(aluminos_derp_v1_ready(long_view,&mut out),1);
        let mut many:Vec<String>=(0..2048).map(|i|format!("entry-{i}")).collect();
        *many.last_mut().unwrap()=path.clone();
        let inputs:Vec<_>=many.iter().map(|path|bytes(path)).collect();
        assert_eq!(aluminos_derp_v1_copy(view,inputs.as_ptr(),inputs.len(),0),0);
        let mut info=ClipboardInfo::default();assert_eq!(aluminos_derp_v1_clipboard_info(view,&mut info),0);
        assert_eq!(info.count,2048);
        out.path=core::ptr::null_mut();out.capacity=0;out.size=0;
        assert_eq!(aluminos_derp_v1_clipboard_item(view,info.generation,2047,&mut out),1);
        assert_eq!(out.size,path.len());out.path=buffer.as_mut_ptr();out.capacity=buffer.len();
        assert_eq!(aluminos_derp_v1_clipboard_item(view,info.generation,2047,&mut out),0);
        assert_eq!(&buffer[..out.size],path.as_bytes());
    }
    RUNTIME.open(view,String::new(),false).expect("legacy root opening remains supported");
    OPENS.with(|p|assert_eq!(&*p.borrow(),&["arm-notes.txt","",""]));
    assert_eq!(core::mem::size_of::<ResolvedInput>(),40);
    let mut input=ResolvedInput{path:bytes("folder.with.dot"),media_type:bytes("folder"),directory:1,reader:1};
    assert_eq!(unsafe{aluminos_derp_v1_open_resolved(view,input)},0);
    RESOLVED.with(|r|assert_eq!(&*r.borrow(),&[Target::resolved("folder.with.dot",true,"folder",true).unwrap()]));
    input.directory=0;assert_eq!(unsafe{aluminos_derp_v1_open_resolved(view,input)},1);
    input.directory=1;input.reader=2;assert_eq!(unsafe{aluminos_derp_v1_open_resolved(view,input)},1);
    input.reader=0;input.path=bytes("../escape");assert_eq!(unsafe{aluminos_derp_v1_open_resolved(view,input)},1);
    RESOLVED.with(|r|assert_eq!(r.borrow().len(),1));
    assert!(!NATIVE.with(Cell::get));
    let files=[bytes("arm-notes.txt")];
    assert_eq!(unsafe{aluminos_derp_v1_copy(view,files.as_ptr(),files.len(),0)},0);
    let mut has=0;assert_eq!(unsafe{aluminos_derp_v1_has_files(view,&mut has)},0);assert_eq!(has,1);
    let other=STATE.with(|s|{let mut state=s.borrow_mut();let(w,d,r)=state.as_mut().unwrap();let id=w.open(d,r,Target::new("Other",Kind::Directory,false).unwrap(),bounds).unwrap();r.view(id).unwrap().0});
    let mut info=ClipboardInfo::default();assert_eq!(core::mem::size_of::<ClipboardInfo>(),16);
    // SAFETY: every descriptor/buffer is our initialized stack storage; null
    // cases deliberately exercise rejection before access, never invalid ranges.
    unsafe {
        output.capacity=storage.len();
        assert_eq!(aluminos_derp_v1_clipboard_info(other,&mut info),0);assert_eq!(info.count,1);assert_eq!(info.cut,0);
        let initial=info.generation;assert!(initial>0);
        assert_eq!(aluminos_derp_v1_clipboard_info(other,core::ptr::null_mut()),1);
        assert_eq!(aluminos_derp_v1_clipboard_item(other,initial,0,&mut output),0);assert_eq!(&storage[..output.size],b"arm-notes.txt");
        storage.fill(0);assert_eq!(aluminos_derp_v1_clipboard_item(other,initial,0,&mut output),0);assert_eq!(&storage[..output.size],b"arm-notes.txt");
        assert_eq!(aluminos_derp_v1_clipboard_item(other,initial+1,0,&mut output),1);
        assert_eq!(aluminos_derp_v1_clipboard_item(other,initial,1,&mut output),1);
        output.capacity=1;assert_eq!(aluminos_derp_v1_clipboard_item(other,initial,0,&mut output),1);
        assert_eq!(aluminos_derp_v1_copy(view,files.as_ptr(),files.len(),1),0);
        assert_eq!(aluminos_derp_v1_clipboard_info(other,&mut info),0);assert_eq!(info.cut,1);let cut=info.generation;assert!(cut>initial);
        assert_eq!(aluminos_derp_v1_complete_transfer(other,cut,0),0);
        assert_eq!(aluminos_derp_v1_has_files(other,&mut has),0);assert_eq!(has,1);
        assert_eq!(aluminos_derp_v1_copy(view,files.as_ptr(),files.len(),1),0);
        assert_eq!(aluminos_derp_v1_complete_transfer(other,cut,1),0); // Stale completion cannot clear replacement.
        assert_eq!(aluminos_derp_v1_clipboard_info(other,&mut info),0);assert!(info.generation>cut);
        assert_eq!(aluminos_derp_v1_complete_transfer(other,info.generation,2),1);
        assert_eq!(aluminos_derp_v1_complete_transfer(other,info.generation,1),0);
        assert_eq!(aluminos_derp_v1_has_files(other,&mut has),0);assert_eq!(has,0);
        assert_eq!(aluminos_derp_v1_clipboard_info(other,&mut info),1);
        assert_eq!(aluminos_derp_v1_copy(view,files.as_ptr(),files.len(),0),0);
        assert_eq!(aluminos_derp_v1_clipboard_info(view,&mut info),0);
    }
    let rejected=RUNTIME.begin_close(view).unwrap();
    // Pending close flush must still complete its live view transfer.
    assert_eq!(aluminos_derp_v1_complete_transfer(view,info.generation,1),0);
    CLOSE_FAIL.with(|v|v.set(true));
    assert_eq!(RUNTIME.finish_close(view,rejected,true),Err(Error::Capacity));
    assert!(RUNTIME.live(view));
    CLOSE_FAIL.with(|v|v.set(false));
    let retry=RUNTIME.begin_close(view).expect("failed stop admission must restore a retryable window");
    RUNTIME.finish_close(view,retry,false).unwrap();
    let mut close=0;assert_eq!(unsafe{aluminos_derp_v1_begin_close(view,&mut close)},0);
    assert_eq!(aluminos_derp_v1_finish_close(999,close,1),1);
    assert_eq!(aluminos_derp_v1_finish_close(view,close,0),0);
    let prior=close;assert_eq!(unsafe{aluminos_derp_v1_begin_close(view,&mut close)},0);assert!(close>prior);
    assert_eq!(aluminos_derp_v1_finish_close(view,prior,1),1);
    assert_eq!(aluminos_derp_v1_finish_close(view,close,1),0);
    assert_eq!(aluminos_derp_v1_live(view),1); // JS reply only queued work.
    assert_eq!(aluminos_derp_v1_finish_close(view,close,1),1); // No duplicate stop.
    assert_eq!(aluminos_derp_v1_finish_close(view,close,0),1); // No late veto.
    assert_eq!(RUNTIME.complete_close_after_stop(view,close),Err(Error::State));
    CLOSES.with(|c|assert_eq!(&*c.borrow(),&[(ViewId(view),close)]));
    STOPPED.with(|s|s.set(true)); // Native task's actual producer-stop proof.
    RUNTIME.complete_close_after_stop(view,close).unwrap();
    assert_eq!(aluminos_derp_v1_live(view),0);
    let next=STATE.with(|s|{let mut state=s.borrow_mut();let(w,d,r)=state.as_mut().unwrap();w.reopen(d,r,app).unwrap().0});
    assert_ne!(next,view);
    assert_eq!(unsafe{aluminos_derp_v1_copy(view,files.as_ptr(),1,0)},1);
    assert_eq!(unsafe{aluminos_derp_v1_clipboard_info(view,&mut info)},1);
    OWNER.with(|o|o.set(false));assert_eq!(aluminos_derp_v1_live(next),0);
    assert_eq!(unsafe{aluminos_derp_v1_open(next,bytes("blocked"),0)},1);
    OWNER.with(|o|o.set(true));assert!(!NATIVE.with(Cell::get));
}

#[test]
fn native_clipboard_output_never_allocates_and_survives_allocator_rejection(){
    let _fixture=TEST_LOCK.lock().unwrap();let mut desktop=Desktop::new(1024,768).unwrap();let mut registry=Registry::new(1);let mut windows=Windows::memory_backed("host-library").unwrap();let app=windows.open(&mut desktop,&mut registry,Target::new("",Kind::Directory,false).unwrap(),aluminos_scene::Rect{x:20,y:40,width:640,height:480}).unwrap();let view=registry.view(app).unwrap().0;STATE.with(|state|*state.borrow_mut()=Some((windows,desktop,registry)));
    let path=format!("folder/{}終.txt","é".repeat(65536));RUNTIME.copy(view,vec![path.clone()],true).unwrap();let generation=STATE.with(|state|{let state=state.borrow();let(windows,_,registry)=state.as_ref().unwrap();windows.file_clipboard(registry,ViewId(view)).unwrap().generation});
    let read=|generation,index,out:&mut TargetOutput,reject|{
        CLIPBOARD_ALLOCS.with(|count|count.set(0));REJECT_CLIPBOARD.with(|flag|flag.set(reject));TRACK_CLIPBOARD.with(|flag|flag.set(true));
        // SAFETY: descriptor/buffer are caller-owned stack/Vec storage with no
        // alias to the native clipboard; demand queries have null, zero capacity.
        let result=unsafe{RUNTIME.clipboard_item_into(view,generation,index,out)};
        TRACK_CLIPBOARD.with(|flag|flag.set(false));REJECT_CLIPBOARD.with(|flag|flag.set(false));assert_eq!(CLIPBOARD_ALLOCS.with(Cell::get),0);assert!(!NATIVE.with(Cell::get));result
    };
    let mut out=TargetOutput{path:core::ptr::null_mut(),capacity:0,size:0,kind:99,reader:99};assert_eq!(read(generation,0,&mut out,false),Err(Error::Capacity));assert_eq!(out.size,path.len());assert_eq!((out.kind,out.reader),(99,99));out.capacity=path.len();assert_eq!(read(generation,0,&mut out,true),Err(Error::Capacity));assert_eq!(out.size,path.len());
    let mut buffer=vec![0;path.len()+1];out.path=buffer.as_mut_ptr();out.capacity=path.len()-1;assert_eq!(read(generation,0,&mut out,true),Err(Error::Capacity));assert!(buffer.iter().all(|byte|*byte==0));out.capacity=path.len();assert_eq!(read(generation,0,&mut out,true),Ok(()));assert_eq!(&buffer[..path.len()],path.as_bytes());assert_eq!(buffer[path.len()],0);assert_eq!((out.kind,out.reader),(4,0));
    out.size=777;assert_eq!(read(generation,1,&mut out,true),Err(Error::Path));assert_eq!(out.size,777);RUNTIME.copy(view,vec!["replacement.txt".into()],false).unwrap();assert_eq!(read(generation,0,&mut out,true),Err(Error::State));assert_eq!(out.size,777);assert!(RUNTIME.has_files(view).unwrap());
}
