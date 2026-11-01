#![no_std]
//! UI-owner-only ABI conversion. Native services exchange typed owned values.
extern crate alloc;
pub mod feed;
pub mod connection;
pub mod web;
pub mod web_route;
mod web_json;
mod preferences;
mod file_mutation;
mod file_transfer;
mod file_jobs;
use alloc::{string::String,vec::Vec};
use aluminos_derp::{Windows,WindowClose,ViewId,Target,Kind,Error,Transfer};
use aluminos_desktop::{Desktop,shell::Registry};
use core::{cell::UnsafeCell,sync::atomic::{AtomicBool,Ordering}};
/// Reopen-only observations contain no paths, references or allocated payloads.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum ReopenStep {#[default] NotObserved,State,Connection,NoHistory,WindowsBorrow,ClosedTarget,Target,Stamp,Url,Enqueue,Queued,Unavailable}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct ReopenObservation {pub step:ReopenStep,pub generation:Option<u64>,pub app:Option<u64>,pub revision:Option<u64>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ReopenAdmission {Owner,Busy,Source,Request}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ReopenJob {Generation,Connection,Revision,Current}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ReopenTrace {
    BridgeBegin,BridgeLive(bool),BridgeResult(bool),
    Runtime{admission:ReopenAdmission,observation:ReopenObservation,result:Result<(),Error>},
    Job{app:u64,generation:u64,revision:Option<u64>,outcome:ReopenJob},
}
#[repr(C)]
#[derive(Clone,Copy)]
pub struct Bytes {pub data:*const u8,pub size:usize}
#[repr(C)]
/// On insufficient capacity, `size` reports the required UTF-8 byte count.
/// A ready demand query does not consume the pending open target.
pub struct TargetOutput {pub path:*mut u8,pub capacity:usize,pub size:usize,pub kind:u32,pub reader:u32}
#[repr(C)]
#[derive(Clone,Copy)]
pub struct ResolvedInput {pub path:Bytes,pub media_type:Bytes,pub directory:u32,pub reader:u32}
#[repr(C)]
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct ClipboardInfo {pub generation:u64,pub count:u32,pub cut:u32}
/// # Safety
/// The actual engine owner and allocator context must be checked. with_windows
/// borrows the ONE persistent composition's app policy, Desktop and Registry;
/// it must not callback, yield, pump or unwind. Mask restores native allocation
/// state on drop. request_open queues owned work without synchronous network
/// polling; metadata resolution/launch completion belongs to that native task.
/// The backend and runtime are retained for image lifetime.
pub unsafe trait NativeServices:Sync+'static {
    type Mask;
    fn is_owner(&self)->bool;
    fn enter_native(&self)->Self::Mask;
    fn with_windows<R>(&self,f:impl FnOnce(&mut Windows,&mut Desktop,&mut Registry)->R)->R;
    /// Read-only policy access needs no composition-change snapshot. Providers
    /// may override this adapter without granting mutable window authority.
    fn with_windows_read<R>(&self,f:impl FnOnce(&Windows,&Registry)->R)->R {
        self.with_windows(|apps,_,registry|f(apps,registry))
    }
    fn request_open(&self,source:ViewId,path:String,reader:bool)->Result<(),Error>;
    fn request_open_resolved(&self,source:ViewId,target:Target)->Result<(),Error>;
    fn request_reopen(&self,_source:ViewId,observation:&mut ReopenObservation)->Result<(),Error>{*observation=ReopenObservation{step:ReopenStep::Unavailable,..ReopenObservation::default()};Err(Error::State)}
    fn reopen_trace_enabled(&self)->bool{false}
    /// Direct non-reentrant logging only, after all native guards/borrows end.
    fn trace_reopen(&self,_source:Option<ViewId>,_event:ReopenTrace){}
    /// Queue stop/drain outside all native borrows. Never invoke completion inline.
    /// An error must admit no stop work, allowing the close handshake to cancel.
    fn request_close(&self,view:ViewId,token:u64)->Result<(),Error>;
    fn feed(&self,_view:ViewId,_command:feed::Command)->Result<feed::Reply,Error>{Err(Error::State)}
    fn connection_snapshot(&self,_view:ViewId)->Result<aluminos_derp::connection::Snapshot,aluminos_derp::connection::Failure>{Err(aluminos_derp::connection::Failure::UnsupportedTransport)}
    fn connection_command(&self,_view:ViewId,_command:aluminos_derp::connection::Command)->Result<(),aluminos_derp::connection::Failure>{Err(aluminos_derp::connection::Failure::UnsupportedTransport)}
    fn close_veto(&self,_view:ViewId){}
    /// Native retained publication state, set only after producer/callback stop.
    fn producer_stopped(&self,view:ViewId)->bool;
}
struct State {next:u64,pending:Vec<(u64,ViewId,WindowClose,bool)>}
pub struct Runtime<B:NativeServices> {backend:&'static B,busy:AtomicBool,state:UnsafeCell<State>}
// Every state access is admitted on the actual owner under the busy gate.
unsafe impl<B:NativeServices> Sync for Runtime<B> {}
struct Enter<'a,B:NativeServices> {runtime:&'a Runtime<B>,_mask:Option<B::Mask>}
impl<B:NativeServices> Drop for Enter<'_,B> {fn drop(&mut self){drop(self._mask.take());self.runtime.busy.store(false,Ordering::Release);}}
impl<B:NativeServices> Runtime<B> {
    pub const fn new(backend:&'static B)->Self {Self {backend,busy:AtomicBool::new(false),state:UnsafeCell::new(State{next:1,pending:Vec::new()})}}
    fn enter(&self)->Result<Enter<'_,B>,Error> {
        self.enter_detailed().map_err(|_|Error::State)
    }
    fn enter_detailed(&self)->Result<Enter<'_,B>,ReopenAdmission> {
        if !self.backend.is_owner() {return Err(ReopenAdmission::Owner);}
        self.busy.compare_exchange(false,true,Ordering::Acquire,Ordering::Relaxed).map_err(|_|ReopenAdmission::Busy)?;
        Ok(Enter{runtime:self,_mask:Some(self.backend.enter_native())})
    }
    fn observe_reopen(&self,source:ViewId,event:ReopenTrace){
        if !self.backend.reopen_trace_enabled(){return;}
        // A nested denial may leave an outer mask live. Omit that observation;
        // never retain diagnostic state or invoke logging from a guard drop.
        if self.busy.load(Ordering::Acquire){return;}
        self.backend.trace_reopen(Some(source),event);
    }
    /// Private diagnostic ABI: stage0 begin/status0, stage1 live, stage2 result;
    /// status0 success/status1 rejection. Invalid values have no side effects.
    pub fn reopen_trace(&self,view:u64,stage:u32,status:u32)->u32{
        if view==0||status>1{return 1;}
        let event=match(stage,status){(0,0)=>ReopenTrace::BridgeBegin,(1,status)=>ReopenTrace::BridgeLive(status==0),(2,status)=>ReopenTrace::BridgeResult(status==0),_=>return 1};
        self.observe_reopen(ViewId(view),event);0
    }
    pub fn live(&self,view:u64)->bool {
        let Ok(_enter)=self.enter() else{return false;};
        self.backend.with_windows_read(|apps,registry|apps.app_for_view(registry,ViewId(view)).is_ok())
    }
    pub fn ready(&self,view:u64)->Result<Target,Error> {
        let _enter=self.enter()?;
        self.backend.with_windows(|apps,_,registry|apps.ready(registry,ViewId(view)))
    }
    pub fn open(&self,view:u64,path:String,reader:bool)->Result<(),Error> {
        let _enter=self.enter()?;
        self.backend.with_windows_read(|apps,registry|apps.app_for_view(registry,ViewId(view)))?;
        Target::new(&path,if path.is_empty(){Kind::Directory}else{Kind::Text},reader)?;
        self.backend.request_open(ViewId(view),path,reader)
    }
    pub fn reopen_closed(&self,view:u64)->Result<(),Error> {
        let mut observation=ReopenObservation::default();let mut admission=ReopenAdmission::Request;
        let result=(||{
            let _enter=self.enter_detailed().map_err(|reason|{admission=reason;Error::State})?;
            admission=ReopenAdmission::Source;
            self.backend.with_windows_read(|apps,registry|apps.app_for_view(registry,ViewId(view)))?;
            admission=ReopenAdmission::Request;
            self.backend.request_reopen(ViewId(view),&mut observation)
        })();
        self.observe_reopen(ViewId(view),ReopenTrace::Runtime{admission,observation,result});result
    }
    pub fn copy(&self,view:u64,paths:Vec<String>,cut:bool)->Result<(),Error> {
        let _enter=self.enter()?;
        self.backend.with_windows(|apps,_,registry|apps.copy(registry,ViewId(view),paths,cut))
    }
    pub fn has_files(&self,view:u64)->Result<bool,Error> {
        let _enter=self.enter()?;
        self.backend.with_windows_read(|apps,registry|apps.has_files(registry,ViewId(view)))
    }
    pub fn complete_file_transfer(&self,view:u64,generation:u64,success:bool)->Result<(),Error> {
        let _enter=self.enter()?;
        self.backend.with_windows(|apps,_,registry|apps.complete_file_transfer(registry,ViewId(view),generation,success))
    }
    pub fn begin_close(&self,view:u64)->Result<u64,Error> {
        let _enter=self.enter()?;
        // SAFETY: actual owner + exclusive gate, never borrowed across JS.
        let state=unsafe{&mut *self.state.get()};
        state.pending.try_reserve(1).map_err(|_|Error::Capacity)?;
        let next=state.next.checked_add(1).ok_or(Error::Exhausted)?;
        let token=self.backend.with_windows(|apps,_,registry|apps.begin_close(registry,ViewId(view)))?;
        let id=state.next;state.next=next;state.pending.push((id,ViewId(view),token,false));Ok(id)
    }
    pub fn finish_close(&self,view:u64,token:u64,ready:bool)->Result<(),Error> {
        let _enter=self.enter()?;
        // SAFETY: actual owner + exclusive gate, never borrowed across JS.
        let state=unsafe{&mut *self.state.get()};
        let index=state.pending.iter().position(|(id,v,_,_)|*id==token&&v.0==view).ok_or(Error::State)?;
        let (_,_,close,queued)=state.pending[index];
        if queued {return Err(Error::State);}
        if ready {
            if let Err(error)=self.backend.request_close(ViewId(view),token) {
                self.backend.with_windows(|apps,desktop,registry|apps.finish_close(desktop,registry,close,false))?;
                state.pending.remove(index);
                self.backend.close_veto(ViewId(view));
                return Err(error);
            }
            state.pending[index].3=true;
        } else {
            self.backend.with_windows(|apps,desktop,registry|apps.finish_close(desktop,registry,close,false))?;
            state.pending.remove(index);
            self.backend.close_veto(ViewId(view));
        }
        Ok(())
    }
    /// Owner task completion only, after foreign stop/drain outside native borrows.
    /// Not exported to JavaScript. Retained surface leases remain embedding-owned.
    pub fn complete_close_after_stop(&self,view:u64,token:u64)->Result<(),Error> {
        let _enter=self.enter()?;
        if !self.backend.producer_stopped(ViewId(view)) {return Err(Error::State);}
        // SAFETY: actual owner and exclusive gate; no foreign calls here.
        let state=unsafe{&mut *self.state.get()};
        let index=state.pending.iter().position(|(id,v,_,queued)|*id==token&&v.0==view&&*queued).ok_or(Error::State)?;
        let (_,_,close,_)=state.pending[index];
        self.backend.with_windows(|apps,desktop,registry|apps.finish_close(desktop,registry,close,true))?;
        state.pending.remove(index);Ok(())
    }
}
/// # Safety
/// Foreign caller lends a readable immutable range for this synchronous call.
/// Null is allowed only for zero length. No borrowed bytes escape this function.
pub unsafe fn text(bytes:Bytes)->Result<String,Error> {
    if bytes.size>isize::MAX as usize || (bytes.size>0&&bytes.data.is_null()) {return Err(Error::Path);}
    let data=if bytes.size==0 {&[]}else{unsafe{core::slice::from_raw_parts(bytes.data,bytes.size)}};
    let text=core::str::from_utf8(data).map_err(|_|Error::Path)?;
    let mut owned=String::new();owned.try_reserve(text.len()).map_err(|_|Error::Capacity)?;
    owned.push_str(text);Ok(owned)
}
/// # Safety
/// Caller lends a writable nonaliasing buffer of capacity bytes for this call.
pub unsafe fn target(target:Target,out:&mut TargetOutput)->Result<(),Error> {
    // SAFETY: inherited caller buffer contract; owned target stays live.
    unsafe{target_fields(&target.path,target.kind,target.reader,out)}
}
/// # Safety
/// Caller lends a writable buffer disjoint from the borrowed immutable path;
/// both ranges stay live through this synchronous copy. No reference escapes.
unsafe fn target_fields(path:&str,kind:Kind,reader:bool,out:&mut TargetOutput)->Result<(),Error>{
    out.size=path.len();
    if out.capacity<out.size || (out.size!=0&&out.path.is_null()) {return Err(Error::Capacity);}
    if !path.is_empty() {unsafe{core::ptr::copy_nonoverlapping(path.as_ptr(),out.path,path.len())};}
    out.kind=match kind {Kind::Directory=>0,Kind::Image=>1,Kind::Video=>2,Kind::Audio=>3,Kind::Text=>4,Kind::Reader=>5,Kind::Pdf=>6,Kind::Document=>7,Kind::Other=>8};out.reader=u32::from(reader);Ok(())
}
impl<B:NativeServices> Runtime<B> {
    /// # Safety
    /// Valid synchronous foreign input/output ranges; actual owner only.
    pub unsafe fn ready_into(&self,view:u64,out:*mut TargetOutput)->Result<(),Error> {
        let _enter=self.enter()?;
        if out.is_null() {return Err(Error::Path);}
        let out=unsafe{&mut *out};
        // Report the actual required allocation before consuming readiness.
        let value=self.backend.with_windows(|apps,_,registry|{
            out.size=apps.target(registry,ViewId(view))?.path.len();
            if out.capacity<out.size || (out.size!=0&&out.path.is_null()) {return Err(Error::Capacity);}
            apps.ready(registry,ViewId(view))
        })?;
        unsafe{target(value,out)}
    }
    /// # Safety
    /// Output is a valid writable nonaliasing ClipboardInfo for this owner call.
    pub unsafe fn clipboard_info_into(&self,view:u64,out:*mut ClipboardInfo)->Result<(),Error> {
        let _enter=self.enter()?;
        if out.is_null(){return Err(Error::Path);}
        let info=self.backend.with_windows_read(|apps,registry|{
            let files=apps.file_clipboard(registry,ViewId(view))?;
            Ok(ClipboardInfo{generation:files.generation,count:u32::try_from(files.paths.len()).map_err(|_|Error::Capacity)?,cut:u32::from(files.transfer==Transfer::Cut)})
        })?;
        unsafe{out.write(info)};Ok(())
    }
    /// # Safety
    /// Output descriptor and its buffer are valid, writable and nonaliasing.
    /// The generation must still match the snapshot admitted by clipboard_info.
    pub unsafe fn clipboard_item_into(&self,view:u64,generation:u64,index:u32,out:*mut TargetOutput)->Result<(),Error> {
        let _enter=self.enter()?;
        if out.is_null(){return Err(Error::Path);}
        let out=unsafe{&mut *out};
        self.backend.with_windows_read(|apps,registry|{
            let files=apps.file_clipboard(registry,ViewId(view))?;
            if files.generation!=generation{return Err(Error::State);}
            let path=files.paths.get(index as usize).ok_or(Error::Path)?;
            // SAFETY: foreign caller's nonaliasing output contract. The native
            // borrow keeps clipboard bytes immutable/alive throughout this copy;
            // no callback/yield/allocation or borrowed reference crosses it.
            unsafe{target_fields(path,Kind::Text,false,out)}
        })
    }
    /// # Safety
    /// Input range is readable, immutable and valid until return.
    pub unsafe fn open_bytes(&self,view:u64,path:Bytes,reader:bool)->Result<(),Error> {
        let _enter=self.enter()?;
        self.backend.with_windows_read(|apps,registry|apps.app_for_view(registry,ViewId(view)))?;
        let path=unsafe{text(path)}?;
        Target::new(&path,if path.is_empty(){Kind::Directory}else{Kind::Text},reader)?;
        self.backend.request_open(ViewId(view),path,reader)
    }
    /// # Safety
    /// Each borrowed string range remains readable/immutable until return.
    pub unsafe fn open_resolved_bytes(&self,view:u64,input:ResolvedInput)->Result<(),Error> {
        let _enter=self.enter()?;
        self.backend.with_windows_read(|apps,registry|apps.app_for_view(registry,ViewId(view)))?;
        if input.directory>1 || input.reader>1 {return Err(Error::Path);}
        let path=unsafe{text(input.path)}?;
        let media_type=unsafe{text(input.media_type)}?;
        let target=Target::resolved(&path,input.directory!=0,&media_type,input.reader!=0)?;
        self.backend.request_open_resolved(ViewId(view),target)
    }
    /// # Safety
    /// Array and each string range are readable and immutable until return.
    pub unsafe fn copy_bytes(&self,view:u64,paths:*const Bytes,count:usize,cut:bool)->Result<(),Error> {
        let _enter=self.enter()?;
        if count==0 || count>isize::MAX as usize/core::mem::size_of::<Bytes>() || paths.is_null() {return Err(Error::Capacity);}
        let paths=unsafe{core::slice::from_raw_parts(paths,count)};
        let mut owned=Vec::new();owned.try_reserve(count).map_err(|_|Error::Capacity)?;
        for path in paths {owned.push(unsafe{text(*path)}?);}
        self.backend.with_windows(|apps,_,registry|apps.copy(registry,ViewId(view),owned,cut))
    }
}
/// Export only against an image-owned Runtime; no new native service is created.
#[macro_export]
macro_rules! export_derp {
    ($runtime:ident) => {
        $crate::export_derp_feed!($runtime);
        $crate::export_derp_connection!($runtime);
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_clipboard_info(view:u64,out:*mut $crate::ClipboardInfo)->u32 {u32::from(unsafe{$runtime.clipboard_info_into(view,out)}.is_err())}
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_clipboard_item(view:u64,generation:u64,index:u32,out:*mut $crate::TargetOutput)->u32 {u32::from(unsafe{$runtime.clipboard_item_into(view,generation,index,out)}.is_err())}
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_complete_transfer(view:u64,generation:u64,success:u32)->u32 {if success>1{return 1;}u32::from($runtime.complete_file_transfer(view,generation,success!=0).is_err())}
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_reopen_closed(view:u64)->u32 {u32::from($runtime.reopen_closed(view).is_err())}
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_reopen_trace(view:u64,stage:u32,status:u32)->u32 {$runtime.reopen_trace(view,stage,status)}
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_live(view:u64)->u32 {u32::from($runtime.live(view))}
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_ready(view:u64,out:*mut $crate::TargetOutput)->u32 {u32::from(unsafe{$runtime.ready_into(view,out)}.is_err())}
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_open(view:u64,path:$crate::Bytes,reader:u32)->u32 {if reader>1{return 1;}u32::from(unsafe{$runtime.open_bytes(view,path,reader!=0)}.is_err())}
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_open_resolved(view:u64,input:$crate::ResolvedInput)->u32 {u32::from(unsafe{$runtime.open_resolved_bytes(view,input)}.is_err())}
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_copy(view:u64,paths:*const $crate::Bytes,count:usize,cut:u32)->u32 {if cut>1{return 1;}u32::from(unsafe{$runtime.copy_bytes(view,paths,count,cut!=0)}.is_err())}
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_has_files(view:u64,out:*mut u32)->u32 {
            if out.is_null(){return 1;}match $runtime.has_files(view){Ok(value)=>{unsafe{out.write(u32::from(value))};0},Err(_)=>1}
        }
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_begin_close(view:u64,out:*mut u64)->u32 {
            if out.is_null(){return 1;}match $runtime.begin_close(view){Ok(value)=>{unsafe{out.write(value)};0},Err(_)=>1}
        }
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_finish_close(view:u64,token:u64,ready:u32)->u32 {if ready>1{return 1;}u32::from($runtime.finish_close(view,token,ready!=0).is_err())}
    }
}
