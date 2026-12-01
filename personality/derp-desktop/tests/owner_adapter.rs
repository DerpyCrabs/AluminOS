//! Executes the real kernel adapter with a deterministic owner/factory harness.
//! These ARM Linux regressions prove ordering/error contracts, not guest teardown.
extern crate alloc;
use aluminos_desktop::{
    Desktop,
    shell::{Registry, WindowRole, ViewId},
};
use aluminos_executor::Task;
use aluminos_scene::{Color, Rect};
use std::cell::{Cell, RefCell};
include!("support/attachment_fixture.rs");
use std::alloc::{GlobalAlloc,Layout,System};
thread_local! {static FAIL_INSTALL_AT:Cell<usize>=const{Cell::new(0)};}
thread_local! {static FAIL_URL_ALLOCATION:Cell<u8>=const{Cell::new(0)};}
thread_local! {static QUERY_ALLOCS:Cell<Option<usize>>=const{Cell::new(None)};}
struct TestAllocator;
fn reject_url_allocation(size:usize,reallocation:bool)->bool{
    QUERY_ALLOCS.try_with(|count|{if let Some(value)=count.get(){count.set(Some(value+1));}}).ok();
    if FAIL_INSTALL_AT.try_with(|value|{let n=value.get();if n==0{return false;}value.set(n-1);n==1}).unwrap_or(false){return true;}
    FAIL_URL_ALLOCATION.try_with(|flag|{
        let reject=match flag.get(){1=>!reallocation&&size==b"https://aluminos.test".len(),2=>reallocation&&size>=b"https://aluminos.test/desktop".len(),3=>true,_=>false};
        if reject{flag.set(0);}reject
    }).unwrap_or(false)
}
// SAFETY: accepted allocations/deallocations preserve the exact System layout;
// only an explicitly selected allocation on this test thread returns null.
unsafe impl GlobalAlloc for TestAllocator {
    unsafe fn alloc(&self,layout:Layout)->*mut u8{if reject_url_allocation(layout.size(),false){return core::ptr::null_mut();}unsafe{System.alloc(layout)}}
    unsafe fn dealloc(&self,pointer:*mut u8,layout:Layout){unsafe{System.dealloc(pointer,layout)}}
    unsafe fn realloc(&self,pointer:*mut u8,layout:Layout,size:usize)->*mut u8{if reject_url_allocation(size,true){return core::ptr::null_mut();}unsafe{System.realloc(pointer,layout,size)}}
}
#[global_allocator]static TEST_ALLOCATOR:TestAllocator=TestAllocator;
thread_local! {
    static SHELL_ATTACHMENT:Cell<Option<u64>>=const{Cell::new(None)};
    static COMPOSITION_STOPPED:Cell<bool>=const{Cell::new(false)};
    static ATTACHMENT_REVISION:Cell<u64>=const{Cell::new(1)};
    static VETO_CONNECTION_CLOSE:Cell<bool>=const{Cell::new(false)};
    static CLOSE_FLUSH_ERROR:Cell<Option<aluminos_derp::Error>>=const{Cell::new(None)};
    static CLOSE_FLUSHES:Cell<usize>=const{Cell::new(0)};
    static CLOSE_REQUESTS:RefCell<Vec<u64>>=const{RefCell::new(Vec::new())};
    static FEED_DELIVERIES:RefCell<Vec<(u64,u64,u64,u32)>>=const{RefCell::new(Vec::new())};
    static FEED_REQUESTS:RefCell<Vec<(u64,u64)>>=const{RefCell::new(Vec::new())};
    static FEED_NEXT:Cell<u64>=const{Cell::new(100)};
    static FINISH_CANCEL:Cell<bool>=const{Cell::new(false)};
    static CHANGES:Cell<usize>=const{Cell::new(0)};
    static FOCUSED:RefCell<Vec<u64>>=const{RefCell::new(Vec::new())};
    static COMPOSITION:RefCell<Option<(Desktop,Registry)>>=const{RefCell::new(None)};
    static QUEUE:RefCell<Vec<Task>>=const{RefCell::new(Vec::new())};
    static REJECT:Cell<bool>=const{Cell::new(false)};
    static MASK:Cell<usize>=const{Cell::new(0)};
    static BORROW:Cell<bool>=const{Cell::new(false)};
    static NOW:Cell<u64>=const{Cell::new(0)};
    static OUTPUT:Cell<(u32,u32)>=const{Cell::new((1024,768))};
    static RUNTIME_STOPPED:Cell<bool>=const{Cell::new(true)};
    static CREATED_RUNTIMES:RefCell<Vec<u64>>=const{RefCell::new(Vec::new())};
    static CREATED_URLS:RefCell<Vec<String>>=const{RefCell::new(Vec::new())};
    static CREATED:RefCell<Vec<(u64,u32,u32)>>=const{RefCell::new(Vec::new())};
    static FACTORY:Cell<(u32,u32)>=const{Cell::new((0,1))};
    static REJECT_AFTER_CREATE:Cell<bool>=const{Cell::new(false)};
    static STOPPED:Cell<bool>=const{Cell::new(false)};
    static STOPS:Cell<usize>=const{Cell::new(0)};
    static FORGOTTEN:RefCell<Vec<u64>>=const{RefCell::new(Vec::new())};
    static LOCAL:RefCell<Option<aluminos_derp_desktop::web_route::Route<aluminos_filesystem::resource::ResourceVolume>>>=const{RefCell::new(None)};
    static REOPEN_TRACE:Cell<bool>=const{Cell::new(false)};
    static REOPEN_TRACE_BITS:Cell<u32>=const{Cell::new(0)};
    static REOPEN_TRACE_COUNT:Cell<usize>=const{Cell::new(0)};
}
fn foreign() {
    assert_eq!(MASK.with(Cell::get), 0);
    assert!(!BORROW.with(Cell::get));
}
mod browser_guest {
    pub fn native_failure(arguments:core::fmt::Arguments<'_>){
        if !super::REOPEN_TRACE.with(core::cell::Cell::get){return;}
        struct Line{bytes:[u8;512],len:usize}
        impl core::fmt::Write for Line{fn write_str(&mut self,text:&str)->core::fmt::Result{let end=self.len+text.len();if end>self.bytes.len(){return Err(core::fmt::Error);}self.bytes[self.len..end].copy_from_slice(text.as_bytes());self.len=end;Ok(())}}
        let mut line=Line{bytes:[0;512],len:0};let written=core::fmt::write(&mut line,arguments);let text=core::str::from_utf8(&line.bytes[..line.len]).unwrap();
        if !text.starts_with("derp-reopen trace "){return;}
        assert!(written.is_ok());super::foreign();assert!(super::adapter::native_borrows_clear());super::COMPOSITION.with(|state|assert!(state.try_borrow_mut().is_ok()));
        let mut bits=0;
        for (needle,flag)in[("Runtime",1),("NoHistory",2),("Enqueue",4),("Err(Capacity)",8),("outcome: Revision",16),("outcome: Generation",32),("outcome: Current",64),("BridgeBegin",128),("BridgeLive(false)",256),("BridgeResult(false)",512)]{if text.contains(needle){bits|=flag;}}
        super::REOPEN_TRACE_BITS.with(|value|value.set(value.get()|bits));super::REOPEN_TRACE_COUNT.with(|value|value.set(value.get()+1));
    }
}
mod browser_diagnostics{pub fn verbose_diagnostics()->bool{super::REOPEN_TRACE.with(core::cell::Cell::get)}}
mod browser_owner {
    use super::*;
    pub struct BrowserOwner;
    static OWNER: BrowserOwner = BrowserOwner;
    pub struct IrqMask<'a>(core::marker::PhantomData<&'a ()>);
    impl Drop for IrqMask<'_> {
        fn drop(&mut self) {
            MASK.with(|n| n.set(n.get() - 1));
        }
    }
    pub fn shell_owner() -> &'static BrowserOwner {
        &OWNER
    }
    impl BrowserOwner {
        pub fn assert_owner(&self) {}
        pub fn state<R>(&self,f:impl FnOnce(&mut AttachmentState<'_>)->R)->R{
            let _mask=self.irq_mask();assert!(!BORROW.with(|b|b.replace(true)));
            let result=COMPOSITION.with(|composition|{
                let mut composition=composition.borrow_mut();let(desktop,registry)=composition.as_mut().unwrap();
                let window=registry.live().find(|(_,_,_,role,_)|*role==WindowRole::Browser).unwrap().2;
                let mut state=AttachmentState{desktop,window,view_id:1,shell_view:SHELL_ATTACHMENT.with(Cell::get),stopped:COMPOSITION_STOPPED.with(Cell::get),scanout:None,scanout_source:None,shell_revision:ATTACHMENT_REVISION.with(Cell::get),local:LOCAL.with(|local|local.borrow_mut().take())};
                let result=f(&mut state);SHELL_ATTACHMENT.with(|v|v.set(state.shell_view));COMPOSITION_STOPPED.with(|v|v.set(state.stopped));ATTACHMENT_REVISION.with(|v|v.set(state.shell_revision));LOCAL.with(|local|*local.borrow_mut()=state.local);result
            });BORROW.with(|b|assert!(b.replace(false)));result
        }

        pub fn composition_changed(&self) {
            assert!(!BORROW.with(Cell::get));
            assert!(adapter::native_borrows_clear());
            COMPOSITION.with(|s| assert!(s.try_borrow_mut().is_ok()));
            CHANGES.with(|n| n.set(n.get() + 1));
        }
        pub fn shell_focus_view(&self,window:aluminos_desktop::WindowId) {
            foreign();assert!(adapter::native_borrows_clear());
            let view=COMPOSITION.with(|s|{
                let s=s.borrow();let (desktop,registry)=s.as_ref().unwrap();
                assert_eq!(desktop.focused(),Some(window));
                registry.live().find(|(_,_,w,_,_)|*w==window).unwrap().1.0
            });
            FOCUSED.with(|f|f.borrow_mut().push(view));
        }
        pub fn die(&self) -> ! {
            panic!("adapter invariant")
        }
        pub fn irq_mask(&self) -> IrqMask<'_> {
            MASK.with(|n| n.set(n.get() + 1));
            IrqMask(core::marker::PhantomData)
        }
        pub fn with_desktop_registry<R>(
            &self,
            f: impl FnOnce(&mut Desktop, &mut Registry) -> R,
        ) -> R {
            let _mask = self.irq_mask();
            assert!(!BORROW.with(|b| b.replace(true)));
            let result = COMPOSITION.with(|s| {
                let mut s = s.borrow_mut();
                let (d, r) = s.as_mut().unwrap();
                f(d, r)
            });
            BORROW.with(|b| assert!(b.replace(false)));
            result
        }
        pub unsafe fn try_enqueue(&self, task: Task) -> Result<(), Task> {
            if REJECT.with(Cell::get) {
                Err(task)
            } else {
                QUEUE.with(|q| q.borrow_mut().push(task));
                Ok(())
            }
        }
    }
    // SAFETY: one synchronous test thread owns all state. Hooks do not dispatch.
    unsafe impl aluminos_browser_interaction::NativeServices for BrowserOwner {
        type Mask = IrqMask<'static>;
        fn is_owner(&self) -> bool {
            true
        }
        fn enter_native(&self) -> Self::Mask {
            shell_owner().irq_mask()
        }
        fn with_interaction<R>(
            &self,
            _: impl FnOnce(&mut aluminos_interaction::Interaction) -> R,
        ) -> R {
            panic!("unused")
        }
        fn fatal(&self) -> ! {
            self.die()
        }
    }
    unsafe impl aluminos_executor::NativeServices for BrowserOwner {
        type Mask<'a> = IrqMask<'a>;
        fn mask(&self) -> Self::Mask<'_> {
            self.irq_mask()
        }
        fn is_current_context(&self) -> bool {
            true
        }
        fn is_owner_thread(&self) -> bool {
            true
        }
        fn now_ms(&self) -> u64 {
            NOW.with(Cell::get)
        }
        fn poll(&self) {}
        fn wait(&self, _: &core::sync::atomic::AtomicU64, _: u64, _: Option<u64>) {
            panic!("unused")
        }
        fn notify(&self) {}
        fn fatal(&self) -> ! {
            self.die()
        }
    }
}
mod adapter {
    static NATIVE_NOTE:&[u8]=b"native note";
    include!("../../../kernel/src/derp_native.rs");
    pub(super) fn snapshot_status(view:u64)->u32{
        let mut output=aluminos_derp_desktop::connection::Output::default();
        // SAFETY: local aligned demand-query output remains valid until return.
        unsafe{aluminos_derp_v1_connection_snapshot(view,&mut output)}
    }
    pub(super) fn has_files(view:u64)->bool{RUNTIME.has_files(view).unwrap()}
    pub(super) fn clipboard_queries_without_composition_snapshot(view:u64){
        use super::{CHANGES,QUERY_ALLOCS,FAIL_URL_ALLOCATION,MASK};
        let path=b"Source/payload.txt";
        RUNTIME.copy(view,vec!["Source/payload.txt".into()],true).unwrap();
        let changes=CHANGES.with(Cell::get);
        for reject in [false,true]{
            let mut info=aluminos_derp_desktop::ClipboardInfo::default();
            let mut bytes=[0u8;18];
            let mut out=aluminos_derp_desktop::TargetOutput{path:core::ptr::null_mut(),capacity:0,size:0,kind:99,reader:99};
            QUERY_ALLOCS.with(|count|count.set(Some(0)));
            if reject{FAIL_URL_ALLOCATION.with(|flag|flag.set(3));}
            let live=RUNTIME.live(view);let has=RUNTIME.has_files(view);
            // SAFETY: synchronous stack descriptors/output never alias the
            // actual native clipboard; null/zero capacity is a demand query.
            let results=unsafe{
                let metadata=RUNTIME.clipboard_info_into(view,&mut info);
                let demand=RUNTIME.clipboard_item_into(view,info.generation,0,&mut out);
                out.path=bytes.as_mut_ptr();out.capacity=bytes.len();
                let exact=RUNTIME.clipboard_item_into(view,info.generation,0,&mut out);
                (metadata,demand,exact)
            };
            let count=QUERY_ALLOCS.with(|count|count.replace(None).unwrap());
            let armed=FAIL_URL_ALLOCATION.with(|flag|flag.replace(0));
            assert_eq!(count,0,"actual Backend query must not allocate a composition snapshot");
            assert_eq!(armed,if reject{3}else{0});assert!(live);assert_eq!(has,Ok(true));
            assert_eq!(results,(Ok(()),Err(Error::Capacity),Ok(())));
            assert_eq!(&bytes,path);assert_eq!(info.count,1);assert_eq!(out.size,path.len());
            assert_eq!(CHANGES.with(Cell::get),changes);assert!(native_borrows_clear());
            assert_eq!(MASK.with(Cell::get),0);
        }
    }
    pub(super) fn connection()->aluminos_derp::connection::Snapshot{RUNTIME.connection_snapshot(2).unwrap()}
    pub(super) fn select(command:aluminos_derp::connection::Command)->Result<(),aluminos_derp::connection::Failure>{BACKEND.connection_command(ViewId(2),command)}
    pub(super) fn install_resources(files:&'static[(&'static str,&'static[u8])])->Result<bool,Error>{
        static ASSETS:&[(&str,&str,&[u8])]=&[("/index.html","text/html",b"native fixture")];install_local_resources(ASSETS,files)
    }
    pub(super) fn install_native_fixture()->Result<bool,Error>{
        static ASSETS:&[(&str,&str,&[u8])]=&[("/index.html","text/html",b"<html>native fixture</html>")];
        static FILES:&[(&str,&[u8])]=&[("/notes.txt",NATIVE_NOTE),("/nested/image.PNG",b"PNG fixture")];
        install_local_resources(ASSETS,FILES)
    }
    pub(super) fn installed_file_workflow(){
        owner().state(|state|{let library=state.local.as_mut().unwrap().library();assert_eq!(library.list("").unwrap().len(),2);let reader=library.reader("notes.txt").unwrap();assert_eq!(reader.bytes(),b"native note");assert_eq!(reader.bytes().as_ptr(),NATIVE_NOTE.as_ptr());assert_eq!(library.read_text("notes.txt").unwrap().content,"native note");library.save_text("notes.txt","saved native note",None).unwrap();assert_eq!(library.read_text("notes.txt").unwrap().content,"saved native note");assert_eq!(reader.bytes(),b"native note");let image=library.reader("nested/image.PNG").unwrap();assert_eq!(image.bytes(),b"PNG fixture");});
    }
    pub(super) fn installed_transfer_workflow(){
        let generation=state().connection.borrow().generation();
        owner().state(|state|try_with_local_windows(generation,|windows|{
            let local=state.local.as_mut().unwrap();
            let old=local.library().reader("notes.txt").unwrap();
            for(path,body)in[("/api/files/rename",br#"{"oldPath":"notes.txt","newPath":"moved.txt"}"#.as_slice()),("/api/files/copy",br#"{"sourcePath":"moved.txt","destinationDir":"nested"}"#.as_slice())]{
                let key=local.start_with_windows(generation,&aluminos_http::client::Request{method:b"POST".to_vec(),path:path.as_bytes().to_vec(),headers:vec![],body:body.to_vec()},windows).unwrap();
                let mut status=0;while let Some(delivery)=local.take_with_windows(windows).unwrap(){assert_eq!(delivery.key(),key);if let aluminos_derp::local::Output::Headers{status:value,..}=delivery.output(){status=*value;}local.complete(delivery).unwrap();}assert_eq!(status,200);
            }
            assert_eq!(local.library().read_text("moved.txt").unwrap().content,"saved native note");
            assert_eq!(local.library().read_text("nested/moved.txt").unwrap().content,"saved native note");
            assert_eq!(local.library().entry("notes.txt"),Err(aluminos_derp::native_backend::BackendError::Missing));
            assert_eq!(old.bytes(),b"saved native note");
            let post=local.start_with_windows(generation,&aluminos_http::client::Request{method:b"POST".to_vec(),path:b"/api/file-jobs".to_vec(),headers:vec![],body:br#"{"operation":"move","paths":["moved.txt"],"destination":"nested","conflict":"keepBoth"}"#.to_vec()},windows).unwrap();
            let mut body=Vec::new();while let Some(delivery)=local.take_with_windows(windows).unwrap(){assert_eq!(delivery.key(),post);match delivery.output(){aluminos_derp::local::Output::Headers{status,..}=>assert_eq!(*status,200),aluminos_derp::local::Output::Body(bytes)=>body.extend_from_slice(bytes),_=>{}}local.complete(delivery).unwrap();}
            let started:serde_json::Value=serde_json::from_slice(&body).unwrap();let id=started["id"].as_str().unwrap();assert!(id.starts_with(&format!("local-{}-",generation.0)));
            let get=local.start_with_windows(generation,&aluminos_http::client::Request{method:b"GET".to_vec(),path:format!("/api/file-jobs/{id}").into_bytes(),headers:vec![],body:vec![]},windows).unwrap();body.clear();
            while let Some(delivery)=local.take_with_windows(windows).unwrap(){assert_eq!(delivery.key(),get);if let aluminos_derp::local::Output::Body(bytes)=delivery.output(){body.extend_from_slice(bytes);}local.complete(delivery).unwrap();}
            let progress:serde_json::Value=serde_json::from_slice(&body).unwrap();assert_eq!(progress["status"],"completed");assert_eq!(progress["bytes"],17);
            assert_eq!(local.library().reader("nested/moved (2).txt").unwrap().bytes().as_ptr(),old.bytes().as_ptr());

        }).unwrap());
    }
    fn native_rename(source:&str,destination:&str){
        let generation=local_generation().unwrap();owner().state(|state|try_with_local_windows(generation,|windows|{
            let local=state.local.as_mut().unwrap();let body=format!("{{\"oldPath\":\"{source}\",\"newPath\":\"{destination}\"}}").into_bytes();local.start_with_windows(generation,&aluminos_http::client::Request{method:b"POST".to_vec(),path:b"/api/files/rename".to_vec(),headers:vec![],body},windows).unwrap();let mut status=0;while let Some(delivery)=local.take_with_windows(windows).unwrap(){if let aluminos_derp::local::Output::Headers{status:value,..}=delivery.output(){status=*value;}local.complete(delivery).unwrap();}assert_eq!(status,200);
        }).unwrap());
    }
    pub(super) fn empty_reopen_observation(){
        let mut observation=ReopenObservation::default();assert_eq!(request_reopen_observed(None,&mut observation),Ok(()));assert_eq!(observation.step,ReopenStep::NoHistory);assert_eq!(observation.app,None);assert_eq!(super::REOPEN_TRACE_COUNT.with(Cell::get),0);
    }
    pub(super) fn reopen_trace_checks(source:u64){
        super::REOPEN_TRACE.with(|value|value.set(true));super::REOPEN_TRACE_BITS.with(|value|value.set(0));
        for(stage,status)in[(0,0),(1,1),(2,1)]{assert_eq!(aluminos_derp_v1_reopen_trace(source,stage,status),0);}
        let factories=super::CREATED.with(|created|created.borrow().len());let before=super::live();let app=state().windows.borrow().last_closed().unwrap();
        super::REJECT.with(|value|value.set(true));assert_eq!(RUNTIME.reopen_closed(source),Err(Error::Capacity));super::REJECT.with(|value|value.set(false));assert_eq!(state().pending.get(),0);assert_eq!(super::live(),before);
        // Same actual composition, real rename response/ACK and typed Runtime
        // callback. A queued old revision cannot admit a window or factory.
        RUNTIME.reopen_closed(source).unwrap();native_rename("notes.txt","trace-notes.txt");super::run_pending();assert_eq!(super::CREATED.with(|created|created.borrow().len()),factories);assert_eq!(super::live(),before);assert_eq!(state().windows.borrow().last_closed(),Some(app));native_rename("trace-notes.txt","notes.txt");
        let generation=local_generation().unwrap();let stale=LaunchStamp{generation:ConnectionGeneration(generation.0-1),native_revision:None};let url={let _mask=owner().irq_mask();selected_app_url().unwrap()};enqueue(Job::Reopen(app,stale,url,Some(ViewId(source)))).unwrap();super::run_pending();assert_eq!(super::CREATED.with(|created|created.borrow().len()),factories);assert_eq!(super::live(),before);
        // Decisive source control for the failed guest's native half: rename
        // BEFORE the callback, then reopen the same closed AppId at fresh path.
        native_rename("notes.txt","trace-notes.txt");RUNTIME.reopen_closed(source).unwrap();super::run_pending();let fresh=super::CREATED.with(|created|created.borrow().last().unwrap().0);assert_eq!(RUNTIME.ready(fresh).unwrap().path,"trace-notes.txt");assert_eq!(super::CREATED.with(|created|created.borrow().len()),factories+1);assert_eq!(owner().with_desktop_registry(|_,registry|state().windows.borrow().view(registry,app)),Some(ViewId(fresh)));
        let token=RUNTIME.begin_close(fresh).unwrap();RUNTIME.finish_close(fresh,token,true).unwrap();super::STOPPED.with(|value|value.set(true));for _ in 0..8{super::tick();super::run_pending();}native_rename("trace-notes.txt","notes.txt");
        let bits=super::REOPEN_TRACE_BITS.with(Cell::get);assert_eq!(bits&1021,1021,"real logger must see Runtime/enqueue/capacity/revision/generation/current and all bridge stages");assert!(super::REOPEN_TRACE_COUNT.with(Cell::get)>=8);super::REOPEN_TRACE.with(|value|value.set(false));
    }
    pub(super) fn queued_launch_checks(){
        let generation=local_generation().unwrap();let factories=super::CREATED.with(|created|created.borrow().len());let before=super::live();
        // Real typed enqueue resolves the current file before any factory/view.
        enqueue_open(Target::new("notes.txt",Kind::Text,true).unwrap()).unwrap();
        owner().state(|state|state.local.as_mut().unwrap().library().save_text("notes.txt","intervening save",None).unwrap());
        super::run_pending();assert_eq!(super::CREATED.with(|created|created.borrow().len()),factories);assert_eq!(super::live(),before);
        owner().state(|state|state.local.as_mut().unwrap().library().create_text("queued.txt","queued bytes").unwrap());enqueue_open(Target::new("queued.txt",Kind::Text,false).unwrap()).unwrap();
        native_rename("queued.txt","queued-renamed.txt");super::run_pending();assert_eq!(super::CREATED.with(|created|created.borrow().len()),factories);assert_eq!(super::live(),before);
        assert_eq!(enqueue_open(Target::new("missing.txt",Kind::Text,false).unwrap()),Err(Error::State));
        assert_eq!(enqueue_open(Target::new("notes.txt",Kind::Image,false).unwrap()),Err(Error::State));
        // Resolve rejection is fallible before admission; the native allocator
        // mask is supplied by enqueue_open, and the rejected capture is owned.
        let target=Target::new("notes.txt",Kind::Text,false).unwrap();super::FAIL_INSTALL_AT.with(|flag|flag.set(1));assert_eq!(enqueue_open(target),Err(Error::Capacity));super::FAIL_INSTALL_AT.with(|flag|assert_eq!(flag.replace(0),0));assert_eq!(super::live(),before);
        enqueue_open(Target::new("notes.txt",Kind::Text,true).unwrap()).unwrap();super::run_pending();let view=super::CREATED.with(|created|created.borrow().last().unwrap().0);super::adapter::ready(view);
        let token=RUNTIME.begin_close(view).unwrap();RUNTIME.finish_close(view,token,true).unwrap();super::STOPPED.with(|stopped|stopped.set(true));for _ in 0..8{super::tick();super::run_pending();}
        let app=state().windows.borrow().last_closed().unwrap();let factories=super::CREATED.with(|created|created.borrow().len());let before=super::live();request_reopen_last().unwrap();owner().state(|state|state.local.as_mut().unwrap().library().save_text("notes.txt","saved native note",None).unwrap());super::run_pending();assert_eq!(super::CREATED.with(|created|created.borrow().len()),factories);assert_eq!(super::live(),before);assert_eq!(state().windows.borrow().last_closed(),Some(app));
        // The cached closed Target itself changes while this reopen is queued.
        // Its old stamp must reject before any Registry::reopen/factory.
        request_reopen_last().unwrap();native_rename("notes.txt","renamed-note.txt");super::run_pending();assert_eq!(super::CREATED.with(|created|created.borrow().len()),factories);assert_eq!(super::live(),before);assert_eq!(state().windows.borrow().closed_target(app).unwrap().path,"renamed-note.txt");
        native_rename("renamed-note.txt","notes.txt");request_reopen_last().unwrap();super::run_pending();let fresh=super::CREATED.with(|created|created.borrow().last().unwrap().0);assert_ne!(fresh,view);assert_eq!(RUNTIME.ready(fresh).unwrap().path,"notes.txt");let close=RUNTIME.begin_close(fresh).unwrap();RUNTIME.finish_close(fresh,close,true).unwrap();for _ in 0..8{super::tick();super::run_pending();}
        // Actual helper called WITHIN the already borrowed production State.
        // It must never reenter owner.state/desktop/registry.
        owner().state(|_|assert!(try_with_local_windows(generation,|windows|windows.namespace()==aluminos_derp_desktop::web_route::NAMESPACE).unwrap()));
        let busy=state().windows.borrow_mut();owner().state(|_|assert_eq!(try_with_local_windows(generation,|_|()),Err(Error::State)));drop(busy);
        let busy=state().connection.borrow_mut();owner().state(|_|assert_eq!(try_with_local_windows(generation,|_|()),Err(Error::State)));drop(busy);
        owner().state(|_|assert_eq!(try_with_local_windows(ConnectionGeneration(generation.0+1),|_|()),Err(Error::State)));
        let saved=state().windows.replace(Windows::memory_backed("wrong").unwrap());owner().state(|_|assert_eq!(try_with_local_windows(generation,|_|()),Err(Error::Namespace)));*state().windows.borrow_mut()=saved;
    }
    pub(super) fn flush_when_native_closing()->Result<(),Error>{
        let Some(generation)=local_generation()else{return Ok(());};assert!(state().connection.borrow().switching());
        owner().state(|state|try_with_local_windows(generation,|windows|{
            let local=state.local.as_mut().unwrap();local.start_with_windows(generation,&aluminos_http::client::Request{method:b"POST".to_vec(),path:b"/api/files/edit".to_vec(),headers:vec![],body:br#"{"path":"nested/moved (2).txt","content":"flushed before veto"}"#.to_vec()},windows).unwrap();
            let mut status=0;while let Some(delivery)=local.take_with_windows(windows).unwrap(){if let aluminos_derp::local::Output::Headers{status:value,..}=delivery.output(){status=*value;}local.complete(delivery).unwrap();}assert_eq!(status,200);
        }))?;super::CLOSE_FLUSHES.with(|count|count.set(count.get()+1));Ok(())
    }
    pub(super) fn local_body()->aluminos_derp::local::Delivery{
        let generation=state().connection.borrow().generation();owner().state(|state|try_with_local_windows(generation,|windows|{let local=state.local.as_mut().unwrap();local.start_with_windows(generation,&aluminos_http::client::Request{method:b"GET".to_vec(),path:b"/desktop".to_vec(),headers:vec![],body:vec![]},windows).unwrap();let headers=local.take_with_windows(windows).unwrap().unwrap();local.complete(headers).unwrap();local.take_with_windows(windows).unwrap().unwrap()}).unwrap())
    }
    pub(super) fn local_complete(delivery:aluminos_derp::local::Delivery){owner().state(|state|state.local.as_mut().unwrap().complete(delivery).unwrap());}
    pub(super) fn local_take()->Option<aluminos_derp::local::Delivery>{owner().state(|state|state.local.as_mut().unwrap().take_without_mutations().unwrap())}
    pub(super) fn native_borrows_clear() -> bool {
        state().windows.try_borrow_mut().is_ok()
    }
    pub(super) fn last_closed() -> Option<AppId> {
        state().windows.borrow().last_closed()
    }
    pub(super) fn pending() -> usize {
        state().pending.get()
    }
    pub(super) fn observed_start(v:u64,id:u64){feed::aluminos_derp_v1_feed_request_started(v,id);}
    pub(super) fn observed_finish(v:u64,id:u64){feed::aluminos_derp_v1_feed_request_finished(v,id);}
    pub(super) fn veto(v:u64,t:u64){RUNTIME.finish_close(v,t,false).unwrap();}
    pub(super) fn producer()->Option<aluminos_derp::feed::Producer>{feed_producer()}
    fn feed_producer()->Option<aluminos_derp::feed::Producer>{feed::test_producer()}
    pub(super) fn ready(v: u64) -> aluminos_derp::Target {
        RUNTIME.ready(v).unwrap()
    }
    pub(super) fn begin(v: u64) -> u64 {
        RUNTIME.begin_close(v).unwrap()
    }
    pub(super) fn finish(v: u64, t: u64) -> Result<(), Error> {
        RUNTIME.finish_close(v, t, true)
    }
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_derp_v1_configure() {
    foreign();
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_derp_v1_request_close(view:u64)->u32 {
    foreign();CLOSE_REQUESTS.with(|c|c.borrow_mut().push(view));
    let token=adapter::begin(view);
    if VETO_CONNECTION_CLOSE.with(Cell::get){let flush=adapter::flush_when_native_closing();CLOSE_FLUSH_ERROR.with(|error|error.set(flush.err()));adapter::veto(view,token);}else{adapter::finish(view,token).unwrap();}
    0
}
#[repr(C)]
struct CreateResult {
    status: u32,
    producer: u32,
    runtime: u32,
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_derp_v1_retire_runtime(runtime:u64)->u32 {
    foreign();assert!(runtime>2);assert_eq!(live(),[1,2]);
    u32::from(RUNTIME_STOPPED.with(Cell::get))
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_derp_v1_create(
    runtime: u64,
    view: u64,
    width: u32,
    height: u32,
    url: *const u8,
    length: usize,
) -> CreateResult {
    foreign();
    assert!(runtime > 2 && runtime < view);
    CREATED_RUNTIMES.with(|ids|ids.borrow_mut().push(runtime));
    assert!(!url.is_null());
    // SAFETY: production launch lends its immutable owned URL through this call.
    let url=std::str::from_utf8(unsafe{core::slice::from_raw_parts(url,length)}).unwrap();
    assert!(url.ends_with("/desktop"));CREATED_URLS.with(|urls|urls.borrow_mut().push(url.into()));
    COMPOSITION.with(|s|{
        let s=s.borrow();let(d,r)=s.as_ref().unwrap();
        let window=r.live().find(|(_,v,_,_,_)|v.0==view).unwrap().2;
        let bounds=d.bounds(window).unwrap();let(w,h)=OUTPUT.with(Cell::get);
        assert!(bounds.x>=0&&bounds.y>=40,"app frame overlaps native panel: {bounds:?}");
        assert!(bounds.x as u32+bounds.width<=w&&bounds.y as u32+bounds.height<=h);
        assert_eq!((width,height),(bounds.width,bounds.height-36));
    });
    CREATED.with(|c|c.borrow_mut().push((view,width,height)));
    if REJECT_AFTER_CREATE.with(Cell::get) {
        REJECT.with(|r| r.set(true));
    }
    let (status, producer) = FACTORY.with(Cell::get);
    CreateResult { status, producer, runtime: 1 }
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_derp_v1_stop(view: u64) -> u32 {
    foreign();
    STOPS.with(|n| n.set(n.get() + 1));
    // Destruction can synchronously reenter an admitted native callback.
    assert_eq!(adapter::aluminos_derp_v1_live(view), 1);
    0
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_derp_v1_quiescent(_: u64) -> u32 {
    foreign();
    u32::from(STOPPED.with(Cell::get))
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_derp_v1_forget(view: u64) {
    foreign();
    assert!(STOPPED.with(Cell::get));
    FORGOTTEN.with(|v| v.borrow_mut().push(view));
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_derp_v1_feed_deliver(view:u64,channel:u64,epoch:u64,kind:u32,_:aluminos_derp_desktop::feed::EventInput, completed:extern "C" fn(u64,u32),sequence:u64)->u32 {
    foreign();
    FEED_DELIVERIES.with(|d|d.borrow_mut().push((view,channel,epoch,kind)));
    if kind==0 {
        let id=FEED_NEXT.with(|n|{let id=n.get();n.set(id+1);id});
        FEED_REQUESTS.with(|r|r.borrow_mut().push((view,id)));
        adapter::observed_start(view,id);
    }else if kind==1 {
        assert_eq!(adapter::aluminos_derp_v1_feed_drain(view,channel,epoch).accepted,1);
    }
    completed(sequence,0);
    0
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_derp_v1_feed_cancel(id:u64){
    foreign();let view=FEED_REQUESTS.with(|r|r.borrow().iter().find(|(_,request)|*request==id).unwrap().0);
    if FINISH_CANCEL.with(Cell::get){adapter::observed_finish(view,id);}
}
fn run_one() {
    let task = QUEUE.with(|q| q.borrow_mut().remove(0));
    // SAFETY: exact production adapter capture, owner-only run then retirement.
    unsafe {
        task.run.unwrap()(task.capture);
        task.destroy.unwrap()(task.capture)
    };
    foreign();
}
fn live()->Vec<u64>{
    let mut views=COMPOSITION.with(|s|s.borrow().as_ref().unwrap().1.live().map(|(_,view,_,_,_)|view.0).collect::<Vec<_>>());
    if let Some(view)=SHELL_ATTACHMENT.with(Cell::get){let index=views.iter().position(|id|*id>=view).unwrap_or(views.len());views.insert(index,view);}views
}

fn tick() {
    NOW.with(|n| n.set(n.get() + 3));
    adapter::poll();
}
fn attempted_view(legacy_id:usize)->u64 {
    CREATED.with(|created|created.borrow()[legacy_id-3].0)
}
#[test]
fn real_adapter_rolls_back_rejections_and_waits_for_stop_proof() {
    let mut desktop = Desktop::new(1024, 768).unwrap();
    let mut registry=Registry::new(3);
    let color=Color::rgba(0,0,0,255);
    let window=desktop.add_window(Rect{x:0,y:0,width:900,height:650},color).unwrap();
    registry.adopt(&desktop,WindowRole::Browser,window,ViewId(1),color).unwrap();
    COMPOSITION.with(|s|*s.borrow_mut()=Some((desktop,registry)));
    adapter::initialize().unwrap();
    assert_eq!(adapter::snapshot_status(2),8,"unattached shell cannot control app service");
    let command=browser_owner::shell_owner().state(|s|s.attach_shell(2,&native_surfaces::Registry::<u64>::new())).unwrap();
    assert!(matches!(command,browser_input::Command::Resize{width:960,height:604}));
    COMPOSITION.with(|s|assert_eq!(s.borrow().as_ref().unwrap().1.live().map(|(_,view,_,role,_)|(view,role)).collect::<Vec<_>>(),[(ViewId(1),WindowRole::Browser)]));
    assert_eq!(adapter::snapshot_status(2),7,"production shell attachment must admit connection demand query without a Registry Shell window");
    assert_eq!(adapter::snapshot_status(0),8);assert_eq!(adapter::snapshot_status(1),8);assert_eq!(adapter::snapshot_status(3),8);
    browser_owner::shell_owner().state(|s|s.shell_view=None);
    assert_eq!(adapter::snapshot_status(2),8,"detached shell loses identity immediately");
    assert_eq!(adapter::select(aluminos_derp::connection::Command::Disconnect),Err(aluminos_derp::connection::Failure::Stale));
    browser_owner::shell_owner().state(|s|{s.shell_view=Some(2);s.stopped=true;});
    assert_eq!(adapter::snapshot_status(2),8,"stopped composition rejects its former shell");
    assert_eq!(adapter::select(aluminos_derp::connection::Command::Retry),Err(aluminos_derp::connection::Failure::Stale));
    browser_owner::shell_owner().state(|s|s.stopped=false);
    // The actual exported snapshot is a nonconsuming demand query. Insufficient
    // output never partially copies bytes, and browser views lack shell control.
    let mut snapshot=aluminos_derp_desktop::connection::Output::default();
    // SAFETY: local aligned output and mutable nonoverlapping byte buffers stay
    // live for each synchronous call; literals are immutable through return.
    unsafe {
        assert_eq!(adapter::aluminos_derp_v1_connection_snapshot(1,&mut snapshot),8);
        assert_eq!(adapter::aluminos_derp_v1_connection_snapshot(2,core::ptr::null_mut()),1);
        assert_eq!(adapter::aluminos_derp_v1_connection_snapshot(2,&mut snapshot),7);
        assert_eq!(snapshot.generation,1);assert_eq!(snapshot.size,b"https://aluminos.test".len());
        assert_eq!(snapshot.in_os_available,0);assert_eq!(core::mem::size_of_val(&snapshot),80);
        let mut bytes=vec![0x55;snapshot.size];snapshot.origin=bytes.as_mut_ptr();snapshot.capacity=1;
        assert_eq!(adapter::aluminos_derp_v1_connection_snapshot(2,&mut snapshot),7);assert!(bytes.iter().all(|b|*b==0x55));
        snapshot.capacity=bytes.len();assert_eq!(adapter::aluminos_derp_v1_connection_snapshot(2,&mut snapshot),0);assert_eq!(bytes,b"https://aluminos.test");
        let bad=[0xff];let input=aluminos_derp_desktop::Bytes{data:bad.as_ptr(),size:1};
        assert_eq!(adapter::aluminos_derp_v1_connection_command(2,1,input),1);
        assert_eq!(adapter::aluminos_derp_v1_connection_command(2,99,input),1);
    }

    foreign();
    let before_state=adapter::connection();
    for allocation in [1,2]{
        FAIL_URL_ALLOCATION.with(|flag|flag.set(allocation));
        let rejected=adapter::request_root();let armed=FAIL_URL_ALLOCATION.with(|flag|flag.replace(0));
        assert_eq!(rejected,Err(aluminos_derp::Error::Capacity));assert_eq!(armed,0,"real URL allocation must be rejected");
        assert_eq!(live(),[1,2]);assert_eq!(adapter::pending(),0);assert!(CREATED.with(|c|c.borrow().is_empty()));assert_eq!(adapter::connection(),before_state);
    }
    // Match Qt's empty closed-history shortcut: successful no-op, no capture.
    assert_eq!(adapter::request_reopen_last(), Ok(()));
    adapter::empty_reopen_observation();
    assert_eq!(adapter::pending(), 0);
    REJECT.with(|r| r.set(true));
    assert_eq!(adapter::request_root(), Err(aluminos_derp::Error::Capacity));
    assert_eq!(adapter::pending(), 0);
    assert_eq!(live(), [1, 2]);
    REJECT.with(|r| r.set(false));
    FACTORY.with(|f| f.set((5, 0)));
    adapter::request_root().unwrap();
    run_one();
    assert_eq!(adapter::pending(), 0);
    assert_eq!(live(), [1, 2]);
    assert_eq!(STOPS.with(Cell::get), 0);
    assert!(FOCUSED.with(|f|f.borrow().is_empty()));
    FACTORY.with(|f| f.set((0, 1)));
    adapter::request_root().unwrap();
    assert_eq!(adapter::pending(), 1);
    assert_eq!(QUEUE.with(|q|q.borrow().len()), 1);
    assert_eq!(live(), [1, 2], "startup remains queued until the owner runs it");
    run_one();
    assert_eq!(live(), [1, 2, attempted_view(4)]);
    assert_eq!(&*FOCUSED.with(|f|f.borrow().clone()),&[attempted_view(4)]);
    assert_eq!(CHANGES.with(Cell::get), 3);
    let opened=adapter::ready(attempted_view(4));
    assert_eq!(opened.kind,aluminos_derp::Kind::Directory);
    assert_eq!(opened.path,"");
    assert!(!opened.reader);
    assert_eq!(CHANGES.with(Cell::get), 3); // Read/ready performs no redundant redraw.
    let token = adapter::begin(attempted_view(4));
    REJECT.with(|r| r.set(true));
    assert_eq!(
        adapter::finish(attempted_view(4), token),
        Err(aluminos_derp::Error::Capacity)
    );
    assert_eq!(adapter::pending(), 0);
    assert_eq!(live(), [1, 2, attempted_view(4)]);
    REJECT.with(|r| r.set(false));
    let token = adapter::begin(attempted_view(4));
    adapter::finish(attempted_view(4), token).unwrap();
    assert_eq!(STOPS.with(Cell::get), 0);
    run_one();
    assert_eq!(STOPS.with(Cell::get), 1);
    assert_eq!(live(), [1, 2, attempted_view(4)]);
    assert!(FORGOTTEN.with(|v| v.borrow().is_empty()));
    STOPPED.with(|s| s.set(true));
    tick();
    run_one();
    assert_eq!(live(), [1, 2]);
    assert_eq!(&*FORGOTTEN.with(|v| v.borrow().clone()), &[attempted_view(4)]);
    // A partial factory failure is draining; rejection of its cleanup capture
    // must restore Loading and retry, never perform a no-producer rollback.
    STOPPED.with(|s| s.set(false));
    FACTORY.with(|f| f.set((6, 2)));
    REJECT_AFTER_CREATE.with(|r| r.set(true));
    adapter::request_root().unwrap();
    run_one();
    assert_eq!(live(), [1, 2, attempted_view(5)]);
    assert_eq!(adapter::pending(), 0);
    REJECT_AFTER_CREATE.with(|r| r.set(false));
    REJECT.with(|r| r.set(false));
    tick();
    run_one();
    assert_eq!(adapter::pending(), 1);
    run_one();
    assert_eq!(live(), [1, 2, attempted_view(5)]);
    STOPPED.with(|s| s.set(true));
    tick();
    run_one();
    assert_eq!(live(), [1, 2]);
    assert_eq!(adapter::pending(), 0);
    assert_eq!(CHANGES.with(Cell::get), 12);
    assert_eq!(FORGOTTEN.with(|v| v.borrow().clone()), [attempted_view(4), attempted_view(5)]);
    assert_eq!(&*FOCUSED.with(|f|f.borrow().clone()),&[attempted_view(4)]);
    let closed = adapter::last_closed().unwrap();
    let before=live();let factories=CREATED.with(|c|c.borrow().len());
    for allocation in [1,2]{
        FAIL_URL_ALLOCATION.with(|flag|flag.set(allocation));
        let rejected=adapter::request_reopen_last();let armed=FAIL_URL_ALLOCATION.with(|flag|flag.replace(0));
        assert_eq!(rejected,Err(aluminos_derp::Error::Capacity));assert_eq!(armed,0);
        assert_eq!(live(),before);assert_eq!(adapter::last_closed(),Some(closed));assert_eq!(CREATED.with(|c|c.borrow().len()),factories);assert_eq!(adapter::pending(),0);
    }

    REJECT.with(|r| r.set(true));
    assert_eq!(
        adapter::request_reopen_last(),
        Err(aluminos_derp::Error::Capacity)
    );
    assert_eq!(adapter::last_closed(), Some(closed));
    assert_eq!(adapter::pending(), 0);
    REJECT.with(|r| r.set(false));
    FACTORY.with(|f| f.set((5, 0)));
    adapter::request_reopen_last().unwrap();
    run_one();
    assert_eq!(adapter::last_closed(), Some(closed));
    assert_eq!(live(), [1, 2]);
    FACTORY.with(|f| f.set((0, 1)));
    adapter::request_reopen_last().unwrap();
    run_one();
    assert_eq!(live(), [1, 2, attempted_view(7)]);
    assert_eq!(&*FOCUSED.with(|f|f.borrow().clone()),&[attempted_view(4), attempted_view(7)]);
    adapter::ready(attempted_view(7));
    COMPOSITION.with(|s| {
        assert_eq!(
            s.borrow()
                .as_ref()
                .unwrap()
                .1
                .app_for_view(aluminos_desktop::shell::ViewId(attempted_view(7))),
            Some(closed)
        )
    });
    assert_eq!(adapter::aluminos_derp_v1_live(attempted_view(5)), 0);
    assert_eq!(adapter::aluminos_derp_v1_live(attempted_view(6)), 0);
    assert_eq!(adapter::aluminos_derp_v1_reopen_closed(1), 1); // Browser is not an app source.
    assert_eq!(adapter::aluminos_derp_v1_reopen_closed(attempted_view(5)), 1); // Retired app view.
    assert_eq!(adapter::aluminos_derp_v1_reopen_closed(attempted_view(7)), 0); // Reopens older closed target.
    run_one();
    assert_eq!(live(), [1, 2, attempted_view(8), attempted_view(7)]);
    adapter::ready(attempted_view(8));
    assert_eq!(adapter::pending(), 0);
    assert_eq!(&*FOCUSED.with(|f|f.borrow().clone()),&[attempted_view(4), attempted_view(7), attempted_view(8)]);
    CREATED_RUNTIMES.with(|ids|assert_eq!(ids.borrow()[4],ids.borrow()[5]));
    // Four real policy/Registry instances share one source. Queue rejection must
    // retain the undispatched control and cannot leak an affine task capture.
    for _ in 0..2{adapter::request_root().unwrap();run_one();}
    for view in [attempted_view(9), attempted_view(10)]{adapter::ready(view);}
    let subscriptions:Vec<_>=[attempted_view(7), attempted_view(8), attempted_view(9), attempted_view(10)].into_iter().map(|v|(v,adapter::aluminos_derp_v1_feed_subscribe(v,0))).collect();
    assert!(subscriptions.iter().all(|(_,s)|s.status==0&&s.accepted==1));
    REJECT.with(|r|r.set(true));tick();assert_eq!(adapter::pending(),0);
    REJECT.with(|r|r.set(false));tick();run_pending();
    assert_eq!(FEED_DELIVERIES.with(|d|d.borrow().iter().filter(|d|d.3==0).count()),1);
    let producer=adapter::producer().unwrap();assert_eq!(producer.view.0,attempted_view(7));
    // An actual Runtime close veto retains the native producer lease.
    let token=adapter::begin(attempted_view(7));adapter::veto(attempted_view(7),token);assert_eq!(adapter::producer(),Some(producer));
    let connected="connected";let empty=aluminos_derp_desktop::Bytes{data:core::ptr::null(),size:0};
    let input=aluminos_derp_desktop::feed::EventInput{kind:aluminos_derp_desktop::Bytes{data:connected.as_ptr(),size:connected.len()},path:empty,old_path:empty,new_path:empty,present:0};
    // SAFETY: bounded immutable literal inputs, retained through synchronous call.
    assert_eq!(unsafe{adapter::aluminos_derp_v1_feed_publish(attempted_view(7),producer.channel.0,producer.lease.0,input)}.accepted,1);
    for _ in 0..4{tick();run_pending();}
    assert_eq!(FEED_DELIVERIES.with(|d|d.borrow().iter().filter(|d|d.3==2).count()),4);
    STOPPED.with(|s|s.set(false));let token=adapter::begin(attempted_view(7));adapter::finish(attempted_view(7),token).unwrap();run_pending();
    assert_eq!(adapter::producer(),Some(producer));
    // SAFETY: same valid borrowed input; actual stop already revoked publication.
    assert_eq!(unsafe{adapter::aluminos_derp_v1_feed_publish(attempted_view(7),producer.channel.0,producer.lease.0,input)}.accepted,0);
    assert_eq!(FEED_DELIVERIES.with(|d|d.borrow().iter().filter(|d|d.3==0).count()),1);
    STOPPED.with(|s|s.set(true));tick();run_pending();tick();run_pending();
    let fresh=adapter::producer().unwrap();assert_eq!(fresh.view.0,attempted_view(8));assert!(fresh.lease.0>producer.lease.0);
    assert_eq!(adapter::aluminos_derp_v1_feed_drain(attempted_view(7),producer.channel.0,producer.lease.0).status,1);
    // Last local unsubscribe requests live transport drain, never handoff by
    // itself. Cancellation without native finish must remain stopped-in-flight.
    for (view,s) in subscriptions.into_iter().filter(|(v,_)|*v!=attempted_view(7)){assert_eq!(adapter::aluminos_derp_v1_feed_unsubscribe(view,s.channel,s.epoch).accepted,1);}
    tick();run_pending();tick();run_pending();tick();run_pending();
    assert_eq!(adapter::producer(),Some(fresh));
    let source=FEED_REQUESTS.with(|r|r.borrow().iter().find(|(v,_)|*v==attempted_view(8)).copied().unwrap());
    adapter::observed_finish(source.0,source.1);
    // Even an empty tracked set does not hand off synchronously in the callback.
    assert_eq!(adapter::producer(),Some(fresh));tick();run_pending();assert!(adapter::producer().is_none());

    // Native mode geometry must be fitted before allocation AND before passing
    // the producer its content dimensions. No frontend setBounds participates.
    COMPOSITION.with(|s|{let mut s=s.borrow_mut();let(d,r)=s.as_mut().unwrap();r.reflow_output(d,640,480).unwrap();});
    OUTPUT.with(|o|o.set((640,480)));adapter::request_root().unwrap();run_one();
    assert_eq!(CREATED.with(|c|c.borrow().last().copied()),Some((attempted_view(11),608,372)));
    COMPOSITION.with(|s|{let s=s.borrow();let(d,r)=s.as_ref().unwrap();let window=r.live().find(|(_,v,_,_,_)|v.0==attempted_view(11)).unwrap().2;assert_eq!(d.bounds(window),Some(Rect{x:16,y:56,width:608,height:408}));});
    let before=live();let history=adapter::last_closed();let factories=CREATED.with(|c|c.borrow().len());
    let placements=COMPOSITION.with(|s|{let mut s=s.borrow_mut();let(d,r)=s.as_mut().unwrap();let saved:Vec<_>=r.live().map(|(_,_,window,_,_)|(window,d.bounds(window).unwrap())).collect();d.resize_output(64,64).unwrap();saved});
    OUTPUT.with(|o|o.set((64,64)));adapter::request_root().unwrap();run_one();
    assert_eq!(live(),before);assert_eq!(adapter::last_closed(),history);assert_eq!(CREATED.with(|c|c.borrow().len()),factories);assert_eq!(adapter::pending(),0);
    // Restore retained native geometry as the reviewed suspension consumer does.
    COMPOSITION.with(|s|{let mut s=s.borrow_mut();let(d,_)=s.as_mut().unwrap();d.resize_output(640,480).unwrap();for(window,bounds)in placements{d.set_bounds(window,bounds).unwrap();}});
    OUTPUT.with(|o|o.set((640,480)));adapter::request_root().unwrap();run_one();
    assert_eq!(CREATED.with(|c|c.borrow().last().copied()),Some((attempted_view(12),608,372)),"failed fit consumed a view identity");

    // Ordinary native open now resolves app HTTP metadata first. Its typed
    // result must reach the actual owner factory without suffix inference.
    adapter::ready(attempted_view(12));
    let path="metadata-identifies-image";let media="image";
    let input=aluminos_derp_desktop::ResolvedInput{
        path:aluminos_derp_desktop::Bytes{data:path.as_ptr(),size:path.len()},
        media_type:aluminos_derp_desktop::Bytes{data:media.as_ptr(),size:media.len()},
        directory:0,reader:0,
    };
    let before=live();
    // SAFETY: immutable literal ranges remain valid throughout this owner call.
    assert_eq!(unsafe{
        // The legacy root-only native route cannot resolve a file. Bindings
        // must supply metadata through this typed route instead.
        assert_eq!(adapter::aluminos_derp_v1_open(attempted_view(12),input.path,0),1);
        adapter::aluminos_derp_v1_open_resolved(attempted_view(12),input)
    },0);
    assert_eq!(adapter::pending(),1);assert_eq!(live(),before);
    run_one();
    let view=CREATED.with(|c|c.borrow().last().unwrap().0);
    let target=adapter::ready(view);
    assert_eq!(target,aluminos_derp::Target::resolved(path,false,media,false).unwrap());
    assert_eq!(target.kind,aluminos_derp::Kind::Image);

    use aluminos_derp::connection::{Command,Origin,Failure,ConnectionState};
    let old=adapter::connection().generation;
    let clip_path=b"old-server-file";let clip=aluminos_derp_desktop::Bytes{data:clip_path.as_ptr(),size:clip_path.len()};
    // SAFETY: local array and immutable UTF-8 literal retained during the call.
    assert_eq!(unsafe{adapter::aluminos_derp_v1_copy(view,&clip,1,1)},0);assert!(adapter::has_files(view));

    // Unsupported native selection does not close or rename the external session.
    assert_eq!(adapter::select(Command::InOs),Err(Failure::InOsUnavailable));
    assert!(CLOSE_REQUESTS.with(|c|c.borrow().is_empty()));
    // Rejection must restore the old generation and permit another attempt.
    REJECT.with(|r|r.set(true));
    assert_eq!(adapter::select(Command::External(Origin::parse("https://new.example").unwrap())),Err(Failure::Capacity));
    REJECT.with(|r|r.set(false));assert_eq!(adapter::connection().generation,old);
    VETO_CONNECTION_CLOSE.with(|v|v.set(true));
    adapter::select(Command::External(Origin::parse("https://new.example").unwrap())).unwrap();run_pending();
    assert_eq!(adapter::connection().generation,old);assert!(!adapter::connection().switching);assert_eq!(adapter::connection().error,Some(Failure::CloseVeto));
    VETO_CONNECTION_CLOSE.with(|v|v.set(false));STOPPED.with(|v|v.set(false));
    // An already queued old open must not construct a new producer during switch.
    adapter::request_root().unwrap();let factories=CREATED.with(|c|c.borrow().len());
    adapter::select(Command::Disconnect).unwrap();run_pending();
    assert_eq!(CREATED.with(|c|c.borrow().len()),factories);
    assert_eq!(adapter::connection().generation,old);assert!(adapter::connection().switching);
    assert_eq!(adapter::request_root(),Err(aluminos_derp::Error::State));
    // C++ stop admission is insufficient: every retained producer must join.
    for _ in 0..3{tick();run_pending();}assert_eq!(adapter::connection().generation,old);
    STOPPED.with(|v|v.set(true));RUNTIME_STOPPED.with(|v|v.set(false));
    for _ in 0..30{tick();run_pending();}
    assert_eq!(live(),[1,2]);assert_eq!(adapter::connection().generation,old);
    assert!(adapter::connection().switching,"service runtime must join before switching generations");
    RUNTIME_STOPPED.with(|v|v.set(true));
    for _ in 0..30{tick();run_pending();if !adapter::connection().switching{break;}}
    let snapshot=adapter::connection();assert_ne!(snapshot.generation,old);assert_eq!(snapshot.state,ConnectionState::Disconnected);assert!(!snapshot.switching);
    assert_eq!(live(),[1,2]);assert_eq!(adapter::last_closed(),None);
    assert_eq!(adapter::request_root(),Err(aluminos_derp::Error::State));
    adapter::select(Command::External(Origin::parse("https://new.example:8443").unwrap())).unwrap();run_pending();
    assert_eq!(adapter::connection().state,ConnectionState::Connecting);
    adapter::request_root().unwrap();run_pending();
    assert!(live().iter().any(|v|*v>view));
    let latest=CREATED.with(|c|c.borrow().last().unwrap().0);assert!(!adapter::has_files(latest));
    CREATED_RUNTIMES.with(|ids|assert_ne!(ids.borrow().last(),ids.borrow().get(4)));
    adapter::clipboard_queries_without_composition_snapshot(latest);
    assert_eq!(CREATED_URLS.with(|urls|urls.borrow().last().cloned()),Some("https://new.example:8443/desktop".into()));

    // Actual native Library + frontend + route installation, not a capability
    // boolean alone. The fixture uses the production typed owner composition.
    assert!(!adapter::connection().in_os_available);
    FAIL_URL_ALLOCATION.with(|flag|flag.set(3));let rejected=adapter::install_native_fixture();let armed=FAIL_URL_ALLOCATION.with(|flag|flag.replace(0));assert_eq!(rejected,Err(aluminos_derp::Error::Capacity));assert_eq!(armed,0);assert!(!adapter::connection().in_os_available);
    static INVALID_FILES:&[&[(&str,&[u8])]]=&[&[("/notes.txt",b"first"),("/notes.txt",b"duplicate")],&[("/../escape",b"bad")],&[("/",b"bad")]];
    for files in INVALID_FILES{assert_eq!(adapter::install_resources(files),Err(aluminos_derp::Error::State));assert!(!adapter::connection().in_os_available);assert!(!browser_owner::shell_owner().state(|s|s.local_available()));}
    let mut installed=false;let mut failures=0;
    for allocation in 1..64{FAIL_INSTALL_AT.with(|flag|flag.set(allocation));let result=adapter::install_native_fixture();let left=FAIL_INSTALL_AT.with(|flag|flag.replace(0));if left!=0{assert_eq!(result,Ok(true));installed=true;break;}failures+=1;assert_eq!(result,Err(aluminos_derp::Error::Capacity));assert!(!adapter::connection().in_os_available);assert!(!browser_owner::shell_owner().state(|s|s.local_available()));}
    assert!(installed);assert!(failures>=5,"rejected {failures} allocations");assert!(adapter::connection().in_os_available);
    adapter::installed_file_workflow();
    let before=adapter::connection().generation;let closes=CLOSE_REQUESTS.with(|requests|requests.borrow().len());FAIL_URL_ALLOCATION.with(|flag|flag.set(3));let rejected=adapter::select(Command::InOs);let armed=FAIL_URL_ALLOCATION.with(|flag|flag.replace(0));assert_eq!(rejected,Err(Failure::Capacity));assert_eq!(armed,0);assert_eq!(adapter::connection().generation,before);assert!(!adapter::connection().switching);assert_eq!(CLOSE_REQUESTS.with(|requests|requests.borrow().len()),closes);
    let external=adapter::connection().generation;VETO_CONNECTION_CLOSE.with(|veto|veto.set(true));adapter::select(Command::InOs).unwrap();run_pending();assert_eq!(adapter::connection().generation,external);assert_eq!(adapter::connection().error,Some(Failure::CloseVeto));
    VETO_CONNECTION_CLOSE.with(|veto|veto.set(false));adapter::select(Command::InOs).unwrap();
    for _ in 0..30{tick();run_pending();if !adapter::connection().switching{break;}}
    let native=adapter::connection();assert_ne!(native.generation,external);assert_eq!(native.selected,Some(aluminos_derp::connection::ServerChoice::InOs));assert_eq!(native.state,ConnectionState::Connecting);
    adapter::request_root().unwrap();run_pending();assert_eq!(CREATED_URLS.with(|urls|urls.borrow().last().cloned()),Some("https://derp.in-os.aluminos.test/desktop".into()));
    let native_source=CREATED.with(|created|created.borrow().last().unwrap().0);adapter::ready(native_source);
    adapter::queued_launch_checks();
    adapter::reopen_trace_checks(native_source);
    adapter::installed_transfer_workflow();
    VETO_CONNECTION_CLOSE.with(|veto|veto.set(true));adapter::select(Command::External(Origin::parse("https://other.example").unwrap())).unwrap();run_pending();assert_eq!(adapter::connection().generation,native.generation);assert_eq!(adapter::connection().error,Some(Failure::CloseVeto));assert_eq!(CLOSE_FLUSH_ERROR.with(Cell::get),None);assert_eq!(CLOSE_FLUSHES.with(Cell::get),1);VETO_CONNECTION_CLOSE.with(|veto|veto.set(false));
    let body=adapter::local_body();adapter::select(Command::External(Origin::parse("https://derp.in-os.aluminos.test").unwrap())).unwrap();
    for _ in 0..30{tick();run_pending();}assert_eq!(adapter::connection().generation,native.generation);assert!(adapter::connection().switching,"old generation owns the in-flight body");
    adapter::local_complete(body);let terminal=adapter::local_take().unwrap();assert!(matches!(terminal.output(),aluminos_derp::local::Output::Finish));for _ in 0..3{tick();run_pending();}assert_eq!(adapter::connection().generation,native.generation);
    adapter::local_complete(terminal);for _ in 0..30{tick();run_pending();if !adapter::connection().switching{break;}}assert_ne!(adapter::connection().generation,native.generation);assert!(!adapter::connection().switching);

}
fn run_pending(){while QUEUE.with(|q|!q.borrow().is_empty()){run_one();}}
