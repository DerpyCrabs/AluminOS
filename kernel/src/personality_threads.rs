//! Actual native foreign task construction. Parent owns activation and termination.
//! No POSIX types or errno values enter this module.
extern crate alloc;
use alloc::boxed::Box;
use aluminos_libc_thread_runtime::mapping::{admits_stack, mapping_result};
use core::{cell::RefCell, ffi::c_void};
use aluminos_libc_thread_runtime::{Error, NativeServices, PreparedStack, Result, StackInfo, StackRequest};
use aluminos_native_services::{TaskId, Result as RuntimeResult};
use aluminos_scheduler::{context, JoinHandle, PreparedThread, Stack, Task, Thread, ThreadId, Tls};
use crate::{acpi_host::BootstrapHost, arch, frame_owner::Frames, personality_backend::{Backend as Services, NativeScheduler}};
use aluminos_acpi::host::{Host, InterruptState};
use arch::{memory::owned::{OwnedMapping, Layout}, personality_tls::{Owner, InitialThread, TcbLayoutV1, TlsMetadata}};

// Child TLS/TCBs remain quarantined after off-stack reap. The ARM-only Google
// profile allows160 suite loads plus finite headroom, not general reclamation.
const LIMIT:usize=if cfg!(feature="test-browser-google") {256} else {64};
pub struct Hooks {
    pub is_current_context:fn()->bool,
    pub entropy:fn(&mut [u8])->RuntimeResult<()>,
    pub register_tcb:unsafe fn(*mut c_void,TaskId)->RuntimeResult<()>,
    pub unregister_tcb:unsafe fn(*mut c_void)->RuntimeResult<()>,
    pub terminate_component:fn(i32)->!,
    /// Authenticated executing task or retained dispatcher stack, never C bounds.
    /// May call current_stack; invoked with no records borrow or Host::with live.
    pub mapping_stack:fn()->Option<StackInfo>,
    /// Terminal after Host poison: no Host calls (even logging/context checks),
    /// no scheduling and no unwinding. Masks intentionally remain held on fatal.
    pub fatal:fn()->!,
}
struct Mask { host:&'static BootstrapHost, saved:Option<InterruptState> }
impl Mask { fn new(host:&'static BootstrapHost)->Self { Self{host,saved:Some(host.disable_interrupts())} } }
impl Drop for Mask { fn drop(&mut self) { if let Some(s)=self.saved.take(){self.host.restore_interrupts(s);} } }
// Public Google has a separate finite metadata/stack budget. Keep the completed
// Speedometer profile's4MiB floor/2MiB remaining admission unchanged.
const GOOGLE_STACK_BYTES:usize=if cfg!(feature="test-browser-speedometer") {4*1024*1024} else {8*1024*1024};
const GOOGLE_MAPPING_REMAINING:usize=if cfg!(feature="test-browser-speedometer") {2*1024*1024} else {4*1024*1024};
pub(crate) fn admits_current_mapping_stack(bounds:Option<StackInfo>,sp:usize)->bool {
    admits_stack(bounds,sp) && (!cfg!(feature="test-browser-google") || bounds.is_some_and(|stack|
        stack.size>=GOOGLE_STACK_BYTES && sp.checked_sub(stack.base).is_some_and(|n|n>=GOOGLE_MAPPING_REMAINING)))
}
fn stack_bytes(requested:usize)->usize {
    // The ABI reports actual size to libc. Stronger backend headroom does not
    // weaken the native request floor or grant authority to caller-owned memory.
    if cfg!(feature="test-browser-google") {requested.max(GOOGLE_STACK_BYTES)} else {requested}
}
fn admit_mapping(stack:fn()->Option<StackInfo>)->Result<()> {
    let bounds=stack();
    let sp = context::stack_pointer();
    if admits_current_mapping_stack(bounds,sp){Ok(())}else{Err(Error::Denied)}
}
struct OwnedStack { mapping_stack:fn()->Option<StackInfo>, host:&'static BootstrapHost, mapping:Option<OwnedMapping>, fatal:fn()->! }
impl OwnedStack { fn info(&self)->StackInfo { let m=self.mapping.as_ref().unwrap(); StackInfo{base:m.address() as usize,size:m.bytes() as usize} } }
// SAFETY: exclusive real owned virtual mapping, alive until off-stack destruction.
unsafe impl Stack for OwnedStack { fn bounds(&self)->(usize,usize) { let s=self.info();(s.base,s.base+s.size) } }
impl Drop for OwnedStack {
    fn drop(&mut self) {
        // Admission precedes even mask creation; denial is terminal without Host.
        // Every caller releases registry borrows before any potential stack drop.
        admit_mapping(self.mapping_stack).unwrap_or_else(|_|(self.fatal)());
        let _mask=Mask::new(self.host);
        if let Some(m)=self.mapping.take(){drop(mapping_result(self.host.unmap_owned(m),self.fatal));}
    }
}
struct RetainedTls(usize);
// SAFETY: backend permanently retains the corresponding Owner until every task
// is joined and the parent explicitly proves component-wide quiescence.
unsafe impl Tls for RetainedTls { fn thread_pointer(&self)->usize { self.0 } }
#[derive(Clone,Copy)]
struct Entry { entry:usize, argument:usize, tcb:usize }
unsafe extern "C" { fn aluminos_libc_thread_enter_v1(entry:*mut c_void,argument:*mut c_void,tcb:*mut c_void)->!; }
unsafe fn enter(pointer:*mut Entry,_thread:&dyn Thread)->! {
    // Only Copy values; no reference to scheduler-retained context, mask, Rc or
    // owned Rust local remains when upstream destructors reach ThreadExit.
    let Entry{entry,argument,tcb}=unsafe { pointer.read() };
    unsafe { aluminos_libc_thread_enter_v1(entry as *mut c_void,argument as *mut c_void,tcb as *mut c_void) }
}
struct Record {
    id:ThreadId, tls:Owner<'static>, stack:Option<OwnedStack>, info:StackInfo,
    prepared:Option<PreparedThread>, entry:Option<Entry>, handle:Option<JoinHandle>,
}
struct Initial { id:ThreadId, stack:&'static OwnedMapping, tls:&'static Owner<'static> }
pub struct Backend {
    host:&'static BootstrapHost, frames:&'static Frames, scheduler:&'static NativeScheduler,
    services:&'static Services, image:TlsMetadata, initialized:&'static [u8], descriptor:&'static TcbLayoutV1,
    hooks:Hooks, records:RefCell<[Option<Record>;LIMIT]>, initial:RefCell<Option<Initial>>,
}
impl Backend {
    /// # Safety
    /// Authentic same component Host, Frames, scheduler and native Services;
    /// final linked PT_TLS bytes/descriptor/helper from the sole static module.
    /// All retained objects are immortal. Sole CPU, foreground only, no migration
    /// or reentry. Hooks never schedule/panic/reenter, except terminate_component
    /// which actually terminates the component and never returns. Registry hooks
    /// invoke the matching live Runtime's unsafe TCB registration/removal with
    /// this adapter's authenticated ownership evidence. Entropy is secure.
    /// mapping_stack authenticates actual running task/FS/owned stack, or the
    /// retained bootstrap dispatcher stack and dispatcher identity. Unknown or
    /// unavailable ownership returns None; no guessed numeric ranges. It may
    /// read current_stack but cannot call construction, reap or other mutation.
    /// fatal is terminal even with poisoned Host: no Host access, unwinding,
    /// scheduling or diagnostics which touch Host. It may abandon IRQ masks.
    pub unsafe fn new(host:&'static BootstrapHost,frames:&'static Frames,scheduler:&'static NativeScheduler,
        services:&'static Services,image:TlsMetadata,initialized:&'static [u8],descriptor:&'static TcbLayoutV1,hooks:Hooks)->Result<Self> {
        if !(hooks.is_current_context)() {return Err(Error::Denied);}
        arch::personality_tls::Layout::calculate(image,descriptor).map_err(|_|Error::Invalid)?;
        if image.file_size as usize != initialized.len(){return Err(Error::Invalid);}
        Ok(Self{host,frames,scheduler,services,image,initialized,descriptor,hooks,records:RefCell::new(core::array::from_fn(|_|None)),initial:RefCell::new(None)})
    }
    fn check(&self) {if !(self.hooks.is_current_context)(){(self.hooks.fatal)();}}
    fn tcb_diagnostic(&self,stage:&str,success:bool,detail:core::fmt::Arguments<'_>) {
        #[cfg(feature="test-browser-google")]
        {
            // Only copy counts under the registry borrow. Output never queries
            // Host, execution context, scheduler state or retained TCB pointers.
            let stats={self.records.try_borrow().ok().map(|records| {
                let used=records.iter().flatten().count();
                let handles=records.iter().flatten().filter(|r|r.handle.is_some()).count();
                let prepared=records.iter().flatten().filter(|r|r.prepared.is_some()).count();
                let quarantined=records.iter().flatten().filter(|r|r.handle.is_none() && r.prepared.is_none()).count();
                (used,handles,prepared,quarantined)
            })};
            if let Some((used,handles,prepared,quarantined))=stats {
                if !success || used.is_power_of_two() || used==65 {
                    crate::browser_guest::native_failure(format_args!("thread-tcb stage={stage} success={success} records-used={used} quarantined={quarantined} live-handles={handles} prepared={prepared} limit={LIMIT} {detail}"));
                }
            } else {
                crate::browser_guest::native_failure(format_args!("thread-tcb stage={stage} success={success} records-unavailable limit={LIMIT} {detail}"));
            }
        }
        #[cfg(not(feature="test-browser-google"))]
        let _=(stage,success,detail);
    }
    /// # Safety
    /// id is an authentic task of this scheduler, using exactly this retained
    /// stack and TLS; parent retains both through component quiescence. Call
    /// before execution; existing initial task/runtime registration stays parent-owned.
    pub unsafe fn register_initial(&self,id:ThreadId,stack:&'static OwnedMapping,tls:&'static Owner<'static>)->Result<()> {
        self.check();let _mask=Mask::new(self.host);
        let mut initial=self.initial.try_borrow_mut().map_err(|_|Error::Busy)?;
        if initial.is_some(){return Err(Error::Busy);}
        *initial=Some(Initial{id,stack,tls});Ok(())
    }
    // Remove a target briefly so all fallible work and owner drops happen with
    // no registry borrow. No dispatch/reentrant mutation is permitted by hooks.
    fn with_record<T>(&self,tcb:usize,f:impl FnOnce(&mut Record)->Result<T>)->Result<T> {
        let (index,mut record)={
            let mut records=self.records.try_borrow_mut().map_err(|_|Error::Busy)?;
            let index=records.iter().position(|r|r.as_ref().is_some_and(|r|r.tls.tcb_pointer()==tcb)).ok_or(Error::Denied)?;
            (index,records[index].take().ok_or(Error::Denied)?)
        };
        let result=f(&mut record);
        self.records.try_borrow_mut().unwrap_or_else(|_|(self.hooks.fatal)())[index]=Some(record);
        result
    }
    fn stack(&self,bytes:usize)->Result<OwnedStack> {
        let bytes=stack_bytes(bytes);
        admit_mapping(self.hooks.mapping_stack).map_err(|error|{
            self.tcb_diagnostic("stack-admission",false,format_args!("bytes={bytes} error={error:?}"));error
        })?;
        if bytes/4096 > arch::memory::owned::MAX_PAGES as usize {
            self.tcb_diagnostic("stack-size",false,format_args!("bytes={bytes} error=Unsupported"));
            return Err(Error::Unsupported);
        }
        let pages=self.frames.allocate((bytes/4096) as u64,1).map_err(|error|{
            self.tcb_diagnostic("stack-frames",false,format_args!("bytes={bytes} error={error:?}"));Error::Exhausted
        })?;
        let mapping=mapping_result(self.host.map_owned(pages,Layout::Guarded).inspect_err(|error|{
            self.tcb_diagnostic("stack-map",false,format_args!("bytes={bytes} error={error:?}"));
        }),self.hooks.fatal);
        Ok(OwnedStack{mapping_stack:self.hooks.mapping_stack,host:self.host,mapping:Some(mapping),fatal:self.hooks.fatal})
    }
    /// Nonblocking supervisor reap; never runs destructors itself. try_join only
    /// drops the departed scheduler stack after upstream ThreadExit switched out.
    /// TLS remains in the finite quarantine even after registry removal.
    pub fn reap(&self)->Result<usize> {
        self.check();admit_mapping(self.hooks.mapping_stack)?;
        let _mask=Mask::new(self.host);
        let mut count=0;
        for index in 0..LIMIT {
            let tcb={self.records.try_borrow().map_err(|_|Error::Busy)?[index].as_ref().map(|r|r.tls.tcb_pointer())};
            let Some(tcb)=tcb else{continue;};
            self.with_record(tcb,|r|{
                if let Some(handle)=r.handle.as_mut() {
                    if self.scheduler.try_join(handle).map_err(|_|Error::Invalid)?.is_some() {
                        unsafe {
                            (self.hooks.unregister_tcb)(r.tls.tcb_pointer() as *mut c_void).unwrap_or_else(|_|(self.hooks.fatal)());
                            self.services.unregister_joined_task(r.id).unwrap_or_else(|_|(self.hooks.fatal)());
                        }
                        r.handle=None;count+=1;
                    }
                }
                Ok(())
            })?;
        }
        Ok(count)
    }
    /// # Safety
    /// Parent has stopped the whole component: no live/saved foreign execution,
    /// joiner, TCB/TLS pointer or destructor can access any child, including
    /// failed construction TCBs. Initial TLS remains parent-owned. Never call
    /// while a Runtime or foreign caller can enter these exports again.
    pub unsafe fn reclaim_quiescent(&self)->Result<()> {
        self.check();admit_mapping(self.hooks.mapping_stack)?;
        let _mask=Mask::new(self.host);
        if self.records.try_borrow().map_err(|_|Error::Busy)?.iter().flatten().any(|r|r.handle.is_some()){return Err(Error::Busy);}
        for index in 0..LIMIT {
            let record={self.records.try_borrow_mut().map_err(|_|Error::Busy)?[index].take()};
            if let Some(r)=record {unsafe{r.tls.reclaim();} drop(r.stack);}
        }
        Ok(())
    }
}
// SAFETY: all owners are authentic; masking excludes allocator reentry; no
// scheduler dispatch occurs during any registry borrow. Publication is deferred.
unsafe impl NativeServices for Backend {
    fn is_current_context(&self)->bool {(self.hooks.is_current_context)()}
    fn fatal(&self)->! {(self.hooks.fatal)()}
    fn allocate_tcb(&self)->Result<usize> {
        self.check();admit_mapping(self.hooks.mapping_stack).map_err(|error|{
            self.tcb_diagnostic("admission",false,format_args!("error={error:?}"));error
        })?;
        let _mask=Mask::new(self.host);
        let available={self.records.try_borrow().map_err(|error|{
            self.tcb_diagnostic("registry",false,format_args!("error={error:?}"));Error::Busy
        })?.iter().position(|r|r.is_none())};
        let index=available.ok_or_else(||{
            self.tcb_diagnostic("record-capacity",false,format_args!("error=Exhausted"));Error::Exhausted
        })?;
        let prepared=self.scheduler.prepare_thread().map_err(|error|{
            self.tcb_diagnostic("scheduler",false,format_args!("error={error:?}"));Error::Exhausted
        })?;
        let id=prepared.id();let tid=i32::try_from(id.get()).map_err(|error|{
            self.tcb_diagnostic("tid",false,format_args!("error={error:?}"));Error::Exhausted
        })?;
        let stack=self.stack(1024*1024).map_err(|error|{
            self.tcb_diagnostic("stack",false,format_args!("error={error:?}"));error
        })?;let info=stack.info();
        let mut entropy=[0;8];(self.hooks.entropy)(&mut entropy).map_err(|error|{
            self.tcb_diagnostic("entropy",false,format_args!("error={error:?}"));Error::Exhausted
        })?;
        let canary=usize::from_le_bytes(entropy);
        let thread=InitialThread::new(tid,info.base,info.base+info.size,4096,canary).map_err(|error|{
            self.tcb_diagnostic("initial-thread",false,format_args!("error={error:?}"));Error::Invalid
        })?;
        let tls=unsafe{Owner::construct(self.frames,self.image,self.initialized,self.descriptor,thread)}.map_err(|error|{
            self.tcb_diagnostic("tls",false,format_args!("error={error:?}"));Error::Exhausted
        })?;
        let pointer=tls.tcb_pointer();
        self.records.try_borrow_mut().unwrap_or_else(|_|{
            self.tcb_diagnostic("publication",false,format_args!("error=Busy"));(self.hooks.fatal)()
        })[index]=Some(Record{id,tls,stack:Some(stack),info,prepared:Some(prepared),entry:None,handle:None});
        self.tcb_diagnostic("new-tcb",true,format_args!("id={} tcb={pointer:#x}",id.get()));
        Ok(pointer)
    }
    fn prepare_stack(&self,tcb:usize,entry:usize,argument:usize,request:StackRequest)->Result<PreparedStack> {
        self.check();admit_mapping(self.hooks.mapping_stack)?;
        let _mask=Mask::new(self.host);
        // Trait callers also cannot bypass ABI policy by constructing the report.
        if entry==0 || StackRequest::new(0,request.bytes,request.guard)? != request {return Err(Error::Invalid);}
        self.with_record(tcb,|r|{
        if r.prepared.is_none() || r.entry.is_some(){return Err(Error::Busy);}
        if r.info.size!=stack_bytes(request.bytes) {
            let stack=self.stack(request.bytes)?;let info=stack.info();
            let thread=InitialThread::new(r.id.get() as i32,info.base,info.base+info.size,4096,r.tls.canary()).map_err(|_|Error::Invalid)?;
            unsafe {r.tls.rebind_unstarted_stack(thread);}
            r.stack=Some(stack);r.info=info;
        }
        r.entry=Some(Entry{entry,argument,tcb});
        Ok(PreparedStack{info:r.info,guard:4096,cookie:r.info.base+r.info.size})
        })
    }
    fn spawn(&self,tcb:usize,cookie:usize)->Result<i32> {
        self.check();admit_mapping(self.hooks.mapping_stack)?;
        let _mask=Mask::new(self.host);
        self.with_record(tcb,|r|{
        if cookie!=r.info.base+r.info.size || r.entry.is_none() || r.prepared.is_none(){return Err(Error::Invalid);}
        let entry=r.entry.take().ok_or(Error::Invalid)?;
        let prepared=r.prepared.take().ok_or(Error::Invalid)?;
        let stack=r.stack.take().ok_or(Error::Invalid)?;
        let task=unsafe{Task::foreign(entry,enter)};
        let handle=self.scheduler.spawn_prepared(prepared,Box::new(stack),Box::new(RetainedTls(r.tls.thread_pointer())),task).map_err(|_|Error::Exhausted)?;
        // Once published, failure is fail-stop; never unregister a ready task or
        // free a TCB still held by scheduler contexts. No task can run here.
        let assigned=unsafe{self.services.register_task(handle.id(),b"native-cxx-child",true)}.unwrap_or_else(|_|(self.hooks.fatal)());
        unsafe{(self.hooks.register_tcb)(tcb as *mut c_void,assigned)}.unwrap_or_else(|_|(self.hooks.fatal)());
        r.handle=Some(handle);Ok(r.id.get() as i32)
        })
    }
    fn validate_current_tcb(&self,tcb:usize)->Result<()> {
        self.check();let _mask=Mask::new(self.host);
        if tcb==0 {return Err(Error::Denied);}
        let tp=unsafe{context::thread_pointer()};
        let id=self.scheduler.current_id();
        let records=self.records.try_borrow().map_err(|_|Error::Busy)?;
        if records.iter().flatten().any(|r|r.id==id && r.handle.is_some() && r.tls.tcb_pointer()==tcb && r.tls.thread_pointer()==tp){return Ok(());}
        let initial=self.initial.try_borrow().map_err(|_|Error::Busy)?;
        if initial.as_ref().is_some_and(|r|r.id==id && r.tls.tcb_pointer()==tcb && r.tls.thread_pointer()==tp){Ok(())}else{Err(Error::Denied)}
    }
    fn current_stack(&self)->Result<StackInfo> {
        self.check();let _mask=Mask::new(self.host);
        let tp=unsafe{context::thread_pointer()};
        let id=self.scheduler.current_id();
        let records=self.records.try_borrow().map_err(|_|Error::Busy)?;
        if let Some(r)=records.iter().flatten().find(|r|r.id==id && r.handle.is_some() && r.tls.thread_pointer()==tp){return Ok(r.info);}
        let initial=self.initial.try_borrow().map_err(|_|Error::Busy)?;
        let r=initial.as_ref().filter(|r|r.id==id && r.tls.thread_pointer()==tp).ok_or(Error::Denied)?;
        Ok(StackInfo{base:r.stack.address() as usize,size:r.stack.bytes() as usize})
    }
    fn terminate_component(&self,status:i32)->! {
        self.check();
        // Leave no registry borrow/mask on the stack abandoned by parent exit.
        self.current_stack().unwrap_or_else(|_|(self.hooks.fatal)());
        (self.hooks.terminate_component)(status)
    }
}
