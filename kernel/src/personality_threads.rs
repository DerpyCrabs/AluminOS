//! Actual native foreign task construction. Parent owns activation and termination.
//! No POSIX types or errno values enter this module.
extern crate alloc;
use alloc::boxed::Box;
use aluminos_libc_thread_runtime::mapping::{admits_stack, mapping_result};
use core::{ffi::c_void, sync::atomic::{AtomicUsize,Ordering}};
use core::mem::ManuallyDrop;
use crate::{derpl_bridge, thread_records::{Lease, Records}};
use aluminos_libc_thread_runtime::{Error, NativeServices, PreparedStack, Result, StackInfo, StackRequest};
use aluminos_native_services::{TaskId, Result as RuntimeResult};
use aluminos_scheduler::{context, JoinHandle, PreparedThread, Stack, Task, Thread, ThreadId, Tls};
use crate::{acpi_host::BootstrapHost, arch, frame_owner::Frames, personality_backend::{Backend as Services, NativeScheduler, NativeSchedulerAccess}};
use aluminos_acpi::host::{Host, InterruptState};
use arch::{memory::owned::{OwnedMapping, OwnedReservation, Layout}, personality_tls::{Owner, InitialThread, TcbLayoutV1, TlsMetadata}};

// Child TLS remains owned until both libc releases its joined TCB and the
// scheduler retires its saved context. Unreleased handles stay quarantined.
pub struct Hooks {
    pub context:fn()->core::result::Result<(), &'static str>,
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
    pub fatal_reason:fn(&'static str)->!,
}
struct Mask { host:&'static BootstrapHost, saved:Option<InterruptState> }
impl Mask { fn new(host:&'static BootstrapHost)->Self { Self{host,saved:Some(host.disable_interrupts())} } }
impl Drop for Mask { fn drop(&mut self) { if let Some(s)=self.saved.take(){self.host.restore_interrupts(s);} } }
const NATIVE_STACK_FLOOR: usize = 2 * 1024 * 1024;
const RECYCLED_STACK_CAP: usize = 32;
// DerpL owns the cache order. Keep the native capabilities under the same
// outer lock as each receipt, so another CPU cannot pop before we store one.
struct RecycledStacks {
    slots: [Option<OwnedMapping>; RECYCLED_STACK_CAP],
}
impl RecycledStacks {
    fn pop(&mut self) -> Option<OwnedMapping> {
        let id = derpl_bridge::thl_pop_stack();
        if id == 0 { return None; }
        let slot = self.slots.iter_mut()
            .find(|slot| slot.as_ref().is_some_and(|m| m.address() == id))
            .expect("registered recycled stack");
        slot.take()
    }
}
static RECYCLED_STACKS: spin::Mutex<RecycledStacks> = spin::Mutex::new(RecycledStacks {
    slots: [const { None }; RECYCLED_STACK_CAP],
});

// Order scheduler ID issuance through admission across all lifecycle homes.
// Also prevent a just-freed TCB address from being admitted before retire.
static TLS_ADMISSION: spin::Mutex<()> = spin::Mutex::new(());

pub(crate) fn flush_recycled_stacks(host: &BootstrapHost) {
    loop {
        let next = crate::arch::runtime::with_local_interrupts_masked(|| {
            RECYCLED_STACKS.try_lock().and_then(|mut g| g.pop())
        });
        let Some(mapping) = next else { break };
        let _ = host.unmap_owned(mapping);
    }
}
pub(crate) fn admits_current_mapping_stack(bounds:Option<StackInfo>,sp:usize)->bool {
    let floor=NATIVE_STACK_FLOOR;
    admits_stack(bounds,sp) && bounds.is_some_and(|stack|
        stack.size>=floor && sp.checked_sub(stack.base).is_some_and(|n|n>=floor/2))
}
fn stack_bytes(requested:usize)->usize {
    requested.max(NATIVE_STACK_FLOOR)
}
fn admit_mapping(stack:fn()->Option<StackInfo>)->Result<()> {
    let bounds=stack();
    let sp = context::stack_pointer();
    if admits_current_mapping_stack(bounds,sp){Ok(())}else{Err(Error::Denied)}
}
enum StackBacking {
    Contiguous(OwnedMapping),
    Segmented { reservation: OwnedReservation, base: usize, size: usize },
}
struct OwnedStack { mapping_stack:fn()->Option<StackInfo>, host:&'static BootstrapHost, backing:Option<StackBacking>, fatal:fn()->! }
impl OwnedStack {
    fn info(&self)->StackInfo {
        match self.backing.as_ref().unwrap() {
            StackBacking::Contiguous(m) => StackInfo { base: m.address() as usize, size: m.bytes() as usize },
            StackBacking::Segmented { base, size, .. } => StackInfo { base: *base, size: *size },
        }
    }
}
// try_join drops the scheduler object before returning the joined handle.
// As with RetainedTls, the record keeps the actual mapping until retirement.
struct RetainedStack(StackInfo);
// SAFETY: the record retains exclusive stable backing for the entire scheduler
// lifetime. Only the scheduler accesses its contents while the child is live.
unsafe impl Stack for RetainedStack {
    fn bounds(&self) -> (usize, usize) { (self.0.base, self.0.base + self.0.size) }
}
impl Drop for OwnedStack {
    fn drop(&mut self) {
        // Admission precedes even mask creation; denial is terminal without Host.
        // Every caller releases registry borrows before any potential stack drop.
        admit_mapping(self.mapping_stack).unwrap_or_else(|_|(self.fatal)());
        let _mask=Mask::new(self.host);
        if let Some(backing)=self.backing.take(){
            match backing {
                StackBacking::Contiguous(m) => {
                    drop(mapping_result(self.host.unmap_owned(m),self.fatal));
                }
                StackBacking::Segmented { reservation, .. } => {
                    let retired = mapping_result(self.host.retire_reserved(reservation), self.fatal);
                    retired.release();
                }
            }
        }
    }
}
struct RetainedTls(usize);
// SAFETY: backend retains the corresponding Owner until scheduler retirement
// and libc joiner release (or final component-wide quiescence).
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
    id:ThreadId, home:usize, creation:crate::thread_affinity::Creation, migratable:Option<(u64,u32)>, tls:Owner<'static>, stack:Option<ManuallyDrop<OwnedStack>>, info:StackInfo,
    prepared:Option<PreparedThread>, entry:Option<Entry>, handle:Option<JoinHandle>,
}
#[derive(Clone,Copy)]
struct View { id:ThreadId, home:usize, entry:Option<usize>, tcb:usize, tp:usize, info:StackInfo, live:bool, prepared:bool, has_handle:bool, released:bool, promote_pending:bool }
impl Record {
    fn view(&self) -> View {
        let state = derpl_bridge::thl_view(self.id.get());
        assert_eq!(state.tid, self.id.get());
        assert_eq!(state.home, self.home);
        assert_eq!(state.has_handle, self.handle.is_some());
        assert_eq!(state.prepared, self.prepared.is_some());
        View {
            id: self.id, home: self.home, entry: self.entry.map(|e| e.entry),
            tcb: self.tls.tcb_pointer(), tp: self.tls.thread_pointer(), info: self.info,
            live: state.live, released: state.released, prepared: state.prepared,
            has_handle: state.has_handle, promote_pending: state.promote_pending != 0,
        }
    }

    fn release_stack(&mut self) {
        let mut cache = RECYCLED_STACKS.lock();
        let receipt = derpl_bridge::thl_take_stack(self.id.get(), self.home);
        assert_eq!(receipt.id, self.info.base as u64);
        let mut stack = ManuallyDrop::into_inner(self.stack.take().expect("retained stack"));
        if receipt.recycled {
            let Some(StackBacking::Contiguous(mapping)) = stack.backing.take() else {
                (stack.fatal)()
            };
            let slot = cache.slots.iter_mut().find(|s| s.is_none()).expect("free stack slot");
            *slot = Some(mapping);
        }
        drop(cache);
        drop(stack); // Non-recycled backing is unmapped outside the cache lock.
    }
}
#[derive(Clone,Copy)]
struct Initial { id:ThreadId, creation:crate::thread_affinity::Creation, stack:&'static OwnedMapping, tls:&'static Owner<'static> }
pub struct Backend {
    host:&'static BootstrapHost, frames:&'static Frames, scheduler:NativeSchedulerAccess,
    services:&'static Services, image:TlsMetadata, initialized:&'static [u8], descriptor:&'static TcbLayoutV1,
    reclaimed:aluminos_scheduler::WaitToken, next_worker:AtomicUsize, placement:crate::thread_affinity::Placement, hooks:Hooks, records:Records<Record,View,0>, initial:spin::Mutex<Option<Initial>>,
    default_migratable:core::sync::atomic::AtomicU64,
    publication: [spin::Mutex<()>; 64],
    pending_spawn:[core::sync::atomic::AtomicU64;64],
    drained_spawn:[core::sync::atomic::AtomicU64;64],
    pending_release:[core::sync::atomic::AtomicU64;64],
    reaped_exited:[core::sync::atomic::AtomicU64;64],
    reaped_release:[core::sync::atomic::AtomicU64;64],
}
impl Backend {
    /// # Safety
    /// Authentic same component Host, Frames, scheduler and native Services;
    /// final linked PT_TLS bytes/descriptor/helper from the sole static module.
    /// All retained objects are immortal. Local selects its sole CPU; Homes
    /// authenticates each fixed foreground CPU and shares only locked registries.
    /// No IRQ entry, migration or same-CPU reentry. Hooks never schedule/panic/reenter, except terminate_component
    /// which actually terminates the component and never returns. Registry hooks
    /// invoke the matching live Runtime's unsafe TCB registration/removal with
    /// this adapter's authenticated ownership evidence. Entropy is secure.
    /// mapping_stack authenticates actual running task/FS/owned stack, or the
    /// retained bootstrap dispatcher stack and dispatcher identity. Unknown or
    /// unavailable ownership returns None; no guessed numeric ranges. It may
    /// read current_stack but cannot call construction, reap or other mutation.
    /// fatal is terminal even with poisoned Host: no Host access, unwinding,
    /// scheduling or diagnostics which touch Host. It may abandon IRQ masks.
    pub unsafe fn new(host:&'static BootstrapHost,frames:&'static Frames,scheduler:impl Into<NativeSchedulerAccess>,
        services:&'static Services,image:TlsMetadata,initialized:&'static [u8],descriptor:&'static TcbLayoutV1,reserved_workers:&[usize],hooks:Hooks)->Result<Self> {
        if (hooks.context)().is_err() {return Err(Error::Denied);}
        let scheduler=scheduler.into();
        let owner=scheduler.current().map_err(|_|Error::Denied)?.target().cpu().unwrap_or(0);
        let cpus=match scheduler {aluminos_scheduler::home::Access::Local(_)=>1,aluminos_scheduler::home::Access::Homes(homes)=>homes.cpu_count()};
        let placement=crate::thread_affinity::Placement::excluding_ranked(cpus,reserved_workers,owner,crate::arch::runtime::cpu_performance_rank).ok_or(Error::Unsupported)?;
        arch::personality_tls::Layout::calculate(image,descriptor).map_err(|_|Error::Invalid)?;
        if image.file_size as usize != initialized.len(){return Err(Error::Invalid);}
        Ok(Self{host,frames,scheduler,services,image,initialized,descriptor,hooks,placement,reclaimed:aluminos_scheduler::WaitToken::new().map_err(|_|Error::Exhausted)?,next_worker:AtomicUsize::new(0),records:Records::memory_backed(),initial:spin::Mutex::new(None),
            default_migratable:core::sync::atomic::AtomicU64::new(0),
            publication: [const { spin::Mutex::new(()) }; 64],
            pending_spawn:[const{core::sync::atomic::AtomicU64::new(0)};64],
            drained_spawn:[const{core::sync::atomic::AtomicU64::new(0)};64],
            pending_release:[const{core::sync::atomic::AtomicU64::new(0)};64],
            reaped_exited:[const{core::sync::atomic::AtomicU64::new(0)};64],
            reaped_release:[const{core::sync::atomic::AtomicU64::new(0)};64]})
    }
    pub(crate) fn preferred_worker_home(&self) -> usize {
        self.placement.worker(0)
    }
    pub(crate) fn reset_worker_sequence(&self, start: usize) {
        self.next_worker.store(start, Ordering::Relaxed);
    }
    /// Enable default migratability (`allowed` mask, tag 0) for general pthreads
    /// created without an explicit `creation_home`.
    pub(crate) fn enable_default_migratable(&self, allowed: u64) {
        self.default_migratable.store(allowed, Ordering::Release);
    }
    pub(crate) fn exchange_creation_migratable(&self, cfg: Option<(u64, u32)>) -> Result<Option<(u64, u32)>> {
        self.current_stack()?;
        self.with_current_creation(|c| Ok(c.exchange_migratable(cfg)))
    }
    fn with_current_creation<T>(
        &self,
        mut f: impl FnMut(&mut crate::thread_affinity::Creation) -> Result<T>,
    ) -> Result<T> {
        let id = self.scheduler().current_id();
        loop {
            let outcome = {
                let _mask = Mask::new(self.host);
                if let Some(record) = self.records.find(|v| v.id == id && v.live) {
                    self.with_record(record.tcb, |r| f(&mut r.creation))
                } else {
                    match self.initial.lock().as_mut().filter(|r| r.id == id) {
                        Some(init) => f(&mut init.creation),
                        None => Err(Error::Denied),
                    }
                }
            };
            match outcome {
                Err(Error::Busy) => core::hint::spin_loop(),
                other => return other,
            }
        }
    }
    fn scheduler(&self)->&'static NativeScheduler {
        self.scheduler.current().unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/scheduler"))
    }
    fn spawn_remote(&self,tcb:usize,cookie:usize,homes:&'static aluminos_scheduler::home::Homes<crate::thread_runtime::ClockIrq<'static>>)->Result<i32>{
        let mut lease=self.records.edit(|v|v.tcb==tcb).ok_or_else(||
            if self.records.find(|v|v.tcb==tcb).is_some(){Error::Busy}else{Error::Denied})?;
        let r=lease.value();
        if cookie!=r.info.base+r.info.size || r.entry.is_none() || r.prepared.is_none(){return Err(Error::Invalid);}
        let entry=r.entry.ok_or(Error::Invalid)?;
        let prepared=r.prepared.take().ok_or(Error::Invalid)?;
        let stack=RetainedStack(r.info);
        let id=r.id; let home=r.home;
        // SAFETY: real Clone entry/argument belong to the unchanged pthread ABI;
        // its caller permits child access. Code/TCB/TLS remain retained, entry
        // uses upstream nonreturning cleanup; no Rust borrow crosses that exit.
        let task=unsafe{aluminos_scheduler::SendTask::foreign(entry,enter)};
        let mut package=aluminos_scheduler::TaskTransfer::new(prepared,Box::new(stack),Box::new(RetainedTls(r.tls.thread_pointer())),task);
        if let Some((allowed, tag)) = r.migratable {
            package = package.with_migratable(allowed, tag);
        }
        // SAFETY: this authentic prepared identity is not runnable yet. Complete
        // both registries and stable metadata before any home can consume it.
        let assigned=unsafe{self.services.register_task(id,b"native-cxx-child",true)}.unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/spawn_remote/register-task"));
        unsafe{(self.hooks.register_tcb)(tcb as *mut c_void,assigned)}.unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/spawn_remote/tcb"));
        // The home cannot take this package until both metadata stores commit.
        // On rejection it never left Prepared, so abort is still legal.
        let gate = self.publication[home].lock();
        match homes.submit(home,package){
            Ok(())=>{
                assert!(derpl_bridge::thl_publish(id.get()));
                let view=r.view();lease.update(view);drop(lease);
                self.pending_spawn[home].fetch_add(1, Ordering::Release);
                drop(gate);
                let _ = homes.notify_home(home);
                Ok(id.get() as i32)
            }
            Err((_,package))=>{
                drop(gate);
                // SAFETY: rejection retained all owners and the child was never
                // queued/runnable. Remove TCB first, then its prepared identity.
                unsafe{(self.hooks.unregister_tcb)(tcb as *mut c_void)}.unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/spawn_remote/tcb"));
                unsafe{self.services.unregister_unstarted_task(id)}.unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/spawn_remote"));
                drop(package);
                self.retire_record(lease);
                Err(Error::Exhausted)
            }
        }
    }
    /// Home dispatcher only, before run. Install handles before any queued child
    /// can execute; no queue or record lock spans spawn or stack disposal.
    pub fn drain_ready(&self)->Result<usize>{
        let aluminos_scheduler::home::Access::Homes(homes)=self.scheduler else{return Ok(0)};
        let scheduler=self.scheduler();let home=scheduler.target().cpu().unwrap_or(0);
        let sp = self.pending_spawn[home].load(Ordering::Acquire);
        if sp == self.drained_spawn[home].load(Ordering::Relaxed) {
            return Ok(0);
        }
        self.check("native-threads/drain_ready/context");admit_mapping(self.hooks.mapping_stack)?;
        let _mask=Mask::new(self.host);
        let mut count=0;
        loop {
            let package = {
                let _gate = self.publication[home].lock();
                homes.take().map_err(|_|Error::Denied)?
            };
            let Some(package) = package else { break };
            let id=package.id();
            let view = self.records.find(|v| v.id == id)
                .unwrap_or_else(|| (self.hooks.fatal_reason)("native-threads/drain_ready/record"));
            if view.home != home || !view.live || view.has_handle {
                (self.hooks.fatal_reason)("native-threads/drain_ready");
            }
            // Spawn BEFORE taking the exclusive record lease: a migratable child
            // can start immediately on a remote idle CPU and touch its own record.
            let handle=scheduler.spawn_package(package).unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/drain_ready/spawn"));
            let mut lease = loop {
                if let Some(lease) = self.records.edit(|v| v.id == id) {
                    break lease;
                }
                if self.records.find(|v| v.id == id).is_none() {
                    (self.hooks.fatal_reason)("native-threads/drain_ready/record");
                }
                core::hint::spin_loop();
            };
            let r=lease.value();
            if r.home!=home || r.handle.is_some() || !derpl_bridge::thl_install_handle(id.get(), home){(self.hooks.fatal_reason)("native-threads/drain_ready");}
            r.handle=Some(handle);let view=r.view();lease.update(view);drop(lease);count+=1;
        }
        self.drained_spawn[home].store(sp, Ordering::Release);
        Ok(count)
    }
    #[track_caller]
    fn check(&self, site: &'static str) {
        if let Err(reason) = (self.hooks.context)() {
            crate::boot_journal::record_reason(format_args!("{site}: {reason}"));
            (self.hooks.fatal_reason)(site);
        }
    }
    fn tcb_diagnostic(&self,stage:&str,success:bool,detail:core::fmt::Arguments<'_>) {
        {
            // Only copy counts under the registry borrow. Output never queries
            // Host, execution context, scheduler state or retained TCB pointers.
            let views={ let _mask=Mask::new(self.host); self.records.views() };
            let used=views.iter().flatten().count();
            let handles=views.iter().flatten().filter(|r|r.has_handle).count();
            let prepared=views.iter().flatten().filter(|r|r.prepared).count();
            let quarantined=views.iter().flatten().filter(|r|!r.live && !r.prepared).count();
            if !success || used.is_power_of_two() || used==65 {
                crate::browser_guest::native_failure(format_args!("thread-tcb stage={stage} success={success} records-used={used} quarantined={quarantined} live-handles={handles} prepared={prepared} slots={} {detail}",views.len()));
            }
        }
    }
    /// # Safety
    /// id is an authentic task of this scheduler, using exactly this retained
    /// stack and TLS; parent retains both through component quiescence. Call
    /// before execution; existing initial task/runtime registration stays parent-owned.
    pub unsafe fn register_initial(&self,id:ThreadId,stack:&'static OwnedMapping,tls:&'static Owner<'static>)->Result<()> {
        self.check("native-threads/register_initial/context");let _mask=Mask::new(self.host);
        let mut initial=self.initial.lock();
        if initial.is_some(){return Err(Error::Busy);}
        *initial=Some(Initial{id,creation:Default::default(),stack,tls});Ok(())
    }
    // Keep the slot and copy-only lookup metadata while the owned record is
    // temporarily out of the mutex. No allocation/Host/scheduler call holds it.
    fn with_record<T>(&self,tcb:usize,f:impl FnOnce(&mut Record)->Result<T>)->Result<T> {
        let mut lease=self.records.edit(|v|v.tcb==tcb).ok_or_else(||
            if self.records.find(|v|v.tcb==tcb).is_some(){Error::Busy}else{Error::Denied})?;
        let result=f(lease.value());
        let view=lease.value().view();
        lease.update(view);
        result
    }
    fn allocate_segmented_stack(&self, bytes: usize) -> core::result::Result<OwnedStack, Error> {
        let total_bytes = (bytes as u64).checked_add(4096).ok_or(Error::Unsupported)?;
        let mut res = self.host.reserve_owned(total_bytes, 4096).map_err(|error| {
            self.tcb_diagnostic("stack-seg-reserve", false, format_args!("bytes={bytes} error={error:?}"));
            Error::Exhausted
        })?;
        let total_pages = bytes / 4096;
        let mut committed = 0usize;
        while committed < total_pages {
            let mut chunk = (total_pages - committed).min(512);
            let pages = loop {
                match self.frames.allocate(chunk as u64, 1) {
                    Ok(p) => break p,
                    Err(_) if chunk > 1 => chunk /= 2,
                    Err(error) => {
                        if let Ok(retired) = self.host.retire_reserved(res) {
                            retired.release();
                        }
                        self.tcb_diagnostic(
                            "stack-seg-frames",
                            false,
                            format_args!("bytes={bytes} committed={committed}/{total_pages} error={error:?}"),
                        );
                        return Err(Error::Exhausted);
                    }
                }
            };
            // Leave the leading 4 KiB page uncommitted as a hardware guard page.
            let offset = ((committed + 1) as u64) * 4096;
            if let Err(error) = self.host.commit_owned(&mut res, offset, pages) {
                if let Ok(retired) = self.host.retire_reserved(res) {
                    retired.release();
                }
                self.tcb_diagnostic(
                    "stack-seg-commit",
                    false,
                    format_args!("bytes={bytes} committed={committed}/{total_pages} error={error:?}"),
                );
                return Err(Error::Exhausted);
            }
            committed += chunk;
        }
        let base = (res.address() + 4096) as usize;
        Ok(OwnedStack {
            mapping_stack: self.hooks.mapping_stack,
            host: self.host,
            backing: Some(StackBacking::Segmented { reservation: res, base, size: bytes }),
            fatal: self.hooks.fatal,
        })
    }
    fn stack(&self,bytes:usize)->Result<OwnedStack> {
        let bytes=stack_bytes(bytes);
        admit_mapping(self.hooks.mapping_stack).map_err(|error|{
            self.tcb_diagnostic("stack-admission",false,format_args!("bytes={bytes} error={error:?}"));error
        })?;
        if bytes == NATIVE_STACK_FLOOR {
            if let Some(mapping) = crate::arch::runtime::with_local_interrupts_masked(|| RECYCLED_STACKS.lock().pop()) {
                return Ok(OwnedStack{mapping_stack:self.hooks.mapping_stack,host:self.host,backing:Some(StackBacking::Contiguous(mapping)),fatal:self.hooks.fatal});
            }
        }
        if bytes/4096 > arch::memory::owned::MAX_PAGES as usize {
            self.tcb_diagnostic("stack-size",false,format_args!("bytes={bytes} error=Unsupported"));
            return Err(Error::Unsupported);
        }
        let pages = match self.frames.allocate((bytes/4096) as u64,1) {
            Ok(pages) => pages,
            Err(_) => {
                flush_recycled_stacks(self.host);
                let _ = crate::win64_runtime::reclaim_memory_on_pressure();
                match self.frames.allocate((bytes/4096) as u64,1) {
                    Ok(pages) => pages,
                    Err(_) => return self.allocate_segmented_stack(bytes),
                }
            }
        };
        let mapping=mapping_result(self.host.map_owned(pages,Layout::Guarded).inspect_err(|error|{
            self.tcb_diagnostic("stack-map",false,format_args!("bytes={bytes} error={error:?}"));
        }),self.hooks.fatal);
        Ok(OwnedStack{mapping_stack:self.hooks.mapping_stack,host:self.host,backing:Some(StackBacking::Contiguous(mapping)),fatal:self.hooks.fatal})
    }
    fn retire_record(&self, mut lease: Lease<'_, Record, View, 0>) {
        let mut record = lease.take().expect("reserved native thread");
        let tid = record.id.get();
        // A joined thread already released its stack. Only an unstarted,
        // rejected submission can relinquish both backings in this call.
        if record.stack.is_some() {
            assert!(derpl_bridge::thl_abort(tid));
            record.release_stack();
        }
        let tls = derpl_bridge::thl_claim_tls(tid, record.home);
        assert_ne!(tls, 0);
        assert_eq!(tls, record.tls.tcb_pointer() as u64);
        let _admission = TLS_ADMISSION.lock();
        // SAFETY: an unstarted rejection or both the libc release and a joined
        // scheduler handle. No stack, saved context or registration remains.
        unsafe { record.tls.reclaim(); }
        assert!(derpl_bridge::thl_retire(tid, record.home, tls));
        // Remove the old pointer from lookup before another CPU can reuse it.
        drop(lease);
    }
    /// Nonblocking supervisor reap; never runs destructors itself. try_join only
    /// drops the scheduler view after upstream ThreadExit switched out.
    /// TLS is reclaimed only after the independent libc joiner release.
    pub fn reap(&self)->Result<usize> {
        let _pin = aluminos_scheduler::MigrationGuard::new(self.scheduler());
        let scheduler = self.scheduler();
        let home = scheduler.target().cpu().unwrap_or(0);
        let ex = scheduler.exited_epoch();
        let rel = self.pending_release[home].load(Ordering::Acquire);
        if ex == self.reaped_exited[home].load(Ordering::Relaxed)
            && rel == self.reaped_release[home].load(Ordering::Relaxed)
            && !scheduler.has_pending_zombies()
        {
            return Ok(0);
        }
        self.check("native-threads/reap/context");admit_mapping(self.hooks.mapping_stack)?;
        let _mask=Mask::new(self.host);
        let mut count=0;
        let mut skipped=false;
        for index in 0..self.records.len() {
            // Only take an exclusive lease on threads that have actually exited:
            // live migratable threads running on peer CPUs must never observe
            // `Error::Busy` on their own record during a home-side reap pass.
            let Some(v) = self.records.view(index).filter(|v| v.home == home && v.has_handle) else { continue; };
            if !scheduler.is_exited(v.id) { continue; }
            let Some(mut lease)=self.records.edit(|cur|cur.id==v.id) else{skipped=true;continue;};
            let mut reaped_one = false;
            { let r=lease.value();
                if let Some(handle)=r.handle.as_mut() {
                    if scheduler.try_join(handle).map_err(|_|Error::Invalid)?.is_some() {
                        unsafe {
                            (self.hooks.unregister_tcb)(r.tls.tcb_pointer() as *mut c_void).unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/reap/tcb"));
                            self.services.unregister_joined_task(r.id).unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/reap/unregister-task"));
                        }
                        assert!(derpl_bridge::thl_exit(r.id.get(), home));
                        r.handle=None;
                        assert!(derpl_bridge::thl_retire_handle(r.id.get(), home));
                        r.release_stack();
                        count+=1;reaped_one=true;
                    }
                }
            }
            let view=lease.value().view();lease.update(view);drop(lease);
            if reaped_one {
                scheduler.wake(&self.reclaimed,true);
            }
        }
        // A joiner can release before or after scheduler retirement. Consume
        // the exclusive record only on its home, after both conditions hold.
        for index in 0..self.records.len() {
            let Some(v)=self.records.view(index).filter(|v|v.home==home && v.released && !v.live && !v.prepared && !v.has_handle) else{continue;};
            let Some(lease)=self.records.edit(|current|current.id==v.id) else{skipped=true;continue;};
            self.retire_record(lease);
            scheduler.wake(&self.reclaimed,true);
        }
        if !skipped {
            self.reaped_exited[home].store(ex, Ordering::Release);
            self.reaped_release[home].store(rel, Ordering::Release);
        }
        Ok(count)
    }
    pub fn visit_pending_children(&self, mut visit:impl FnMut(ThreadId,usize,bool,bool,bool,StackInfo,Option<usize>,&[u8])) {
        let count={let _mask=Mask::new(self.host);self.records.len()};
        for index in 0..count {
            let view={let _mask=Mask::new(self.host);self.records.view(index)};
            if let Some(v)=view.filter(|v|v.live||v.prepared||v.has_handle) {
                let mut name = [0; 64];
                let length = u32::try_from(v.id.get()).ok().and_then(|id| TaskId::assigned(id).ok())
                    .and_then(|id| aluminos_native_services::NativeServices::task_name(self.services, id, &mut name).ok())
                    .unwrap_or(0);
                visit(v.id,v.home,v.live,v.prepared,v.has_handle,v.info,v.entry,&name[..length]);
            }
        }
    }
    /// Verify joined application children on every home after producers stop.
    /// # Safety
    /// The caller has closed application services and excluded new child
    /// creation. No finalizer may run concurrently with this check. This is
    /// a validation of completed joins, never a request to stop live tasks.
    pub unsafe fn reap_stopped_children(&self)->Result<()> {
        self.reap()?;
        let _mask=Mask::new(self.host);
        if self.records.all_unleased(|r|!r.live && !r.prepared && !r.has_handle){
            flush_recycled_stacks(self.host);
            Ok(())
        }
        else {Err(Error::Busy)}
    }

}
// SAFETY: all owners are authentic; masking excludes allocator reentry; no
// scheduler dispatch occurs during any registry borrow. Publication is deferred.
unsafe impl NativeServices for Backend {
    fn current_home(&self)->Result<usize>{
        self.current_stack()?;
        let (home, promote_tcb) = {
            let _mask = Mask::new(self.host);
            let scheduler = self.scheduler();
            let home = scheduler.target().cpu().unwrap_or(0);
            let id = scheduler.current_id();
            // Fast path: only take a write lease when a one-shot startup promotion is pending.
            let promote_tcb = self
                .records
                .find(|v| v.id == id && v.live && v.promote_pending)
                .map(|r| r.tcb);
            (home, promote_tcb)
        };
        if let Some(tcb) = promote_tcb {
            let wide = loop {
                let outcome = {
                    let _mask = Mask::new(self.host);
                    self.with_record(tcb, |r| Ok(core::num::NonZeroU64::new(derpl_bridge::thl_promote(r.id.get(), home))))
                };
                match outcome {
                    Ok(v) => break v,
                    Err(Error::Busy) => core::hint::spin_loop(),
                    Err(_) => break None,
                }
            };
            if let Some(wide_allowed) = wide {
                self.scheduler().set_current_allowed(wide_allowed.get());
            }
        }
        Ok(home)
    }
    fn exchange_creation_home(&self,home:Option<usize>)->Result<Option<usize>> {
        self.current_stack()?;
        let cpus=match self.scheduler {aluminos_scheduler::home::Access::Local(_)=>1,aluminos_scheduler::home::Access::Homes(homes)=>{
            if let Some(home)=home{homes.target(home).map_err(|_|Error::Denied)?;}
            homes.cpu_count()
        }};
        self.with_current_creation(|c| c.exchange(home, cpus).map_err(|_| Error::Invalid))
    }
    fn is_current_context(&self)->bool {(self.hooks.context)().is_ok()}
    fn fatal(&self)->! {(self.hooks.fatal_reason)("native-threads/fatal")}
    fn allocate_tcb(&self)->Result<usize> {
        self.check("native-threads/allocate_tcb/context");admit_mapping(self.hooks.mapping_stack).map_err(|error|{
            self.tcb_diagnostic("admission",false,format_args!("error={error:?}"));error
        })?;
        // A component can create and join many workers before returning to its
        // supervisor. Retire completed native handles before admitting another
        // TCB; pthread_join alone does not remove the scheduler registration.
        // No registry lease or allocation mask is held across this reap.
        self.reap()?;
        let creation_snap = match self.scheduler {
            aluminos_scheduler::home::Access::Local(_) => None,
            aluminos_scheduler::home::Access::Homes(_) => {
                Some(self.with_current_creation(|c| {
                    let promote = c.home().and_then(|h| c.take_promote_for(h));
                    Ok((*c, promote))
                })?)
            }
        };
        let _mask=Mask::new(self.host);
        let mut reservation=self.records.reserve().ok_or_else(||{
            self.tcb_diagnostic("record-capacity",false,format_args!("error=Exhausted"));Error::Exhausted
        })?;
        let (target, migratable, promote_allowed)=match self.scheduler {
            aluminos_scheduler::home::Access::Local(s)=>(s.target(), None, None),
            aluminos_scheduler::home::Access::Homes(homes)=>{
                let (creation, armed_promote) = creation_snap.ok_or(Error::Denied)?;
                let (migratable, promote_allowed) = if let Some(explicit) = creation.migratable() {
                    (Some(explicit), None)
                } else if let Some(h) = creation.home() {
                    if let Some(wide_allowed) = armed_promote.filter(|&w| w != 0 && h < 64) {
                        (Some((1u64 << h, 0)), Some(wide_allowed))
                    } else {
                        (None, None)
                    }
                } else {
                    let default_allowed = self.default_migratable.load(Ordering::Acquire);
                    if default_allowed != 0 {
                        (Some((default_allowed, 0)), None)
                    } else {
                        (None, None)
                    }
                };
                let home = creation.home().unwrap_or_else(|| {
                    let seq = self.next_worker.fetch_add(1, Ordering::Relaxed);
                    let cpus = homes.cpu_count();
                    if migratable.is_some() && cpus > 1 {
                        // Spread lifecycle homes across all APs so bursts hit distinct dispatchers.
                        1 + (seq % (cpus - 1))
                    } else {
                        self.placement.worker(seq)
                    }
                });
                (homes.target(home).map_err(|_|Error::Busy)?, migratable, promote_allowed)
            }
        };
        let home=target.cpu().unwrap_or(0);
        let stack=self.stack(1024*1024).map_err(|error|{
            self.tcb_diagnostic("stack",false,format_args!("error={error:?}"));error
        })?;let info=stack.info();
        let mut entropy=[0;8];(self.hooks.entropy)(&mut entropy).map_err(|error|{
            self.tcb_diagnostic("entropy",false,format_args!("error={error:?}"));Error::Exhausted
        })?;
        let canary=usize::from_le_bytes(entropy);
        let admission = TLS_ADMISSION.lock();
        let prepared=target.prepare_thread().map_err(|_|Error::Exhausted)?;
        let id=prepared.id();let tid=i32::try_from(id.get()).map_err(|error|{
            self.tcb_diagnostic("tid",false,format_args!("error={error:?}"));Error::Exhausted
        })?;
        let thread=InitialThread::new(tid,info.base,info.base+info.size,4096,canary).map_err(|error|{
            self.tcb_diagnostic("initial-thread",false,format_args!("error={error:?}"));Error::Invalid
        })?;
        let recyclable = matches!(&stack.backing,
            Some(StackBacking::Contiguous(m)) if m.bytes() == NATIVE_STACK_FLOOR as u64);
        // SAFETY: authentic prepared identity, stack and pinned image. On denied
        // admission no TCB pointer has escaped and no scheduler task exists.
        let tls = unsafe {
            let tls = Owner::construct(self.frames,self.image,self.initialized,self.descriptor,thread).map_err(|error|{
                self.tcb_diagnostic("tls",false,format_args!("error={error:?}"));Error::Exhausted
            })?;
            if !derpl_bridge::thl_prepare(id.get(), home, info.base as u64,
                tls.tcb_pointer() as u64, promote_allowed.unwrap_or(0), recyclable) {
                tls.reclaim();
                return Err(Error::Exhausted);
            }
            tls
        };
        drop(admission);
        let pointer=tls.tcb_pointer();
        let record=Record{id,home,creation:Default::default(),migratable,tls,
            stack:Some(ManuallyDrop::new(stack)),info,prepared:Some(prepared),entry:None,handle:None};
        let view=record.view();
        reservation.set(record,view);
        drop(reservation);
        self.tcb_diagnostic("new-tcb",true,format_args!("id={} tcb={pointer:#x}",id.get()));
        Ok(pointer)
    }
    unsafe fn release_joined_tcb(&self,tcb:usize)->Result<()> {
        self.check("native-threads/release-joined/context");admit_mapping(self.hooks.mapping_stack)?;
        let current=self.scheduler().current_id();
        let deadline=self.host.now_ns().saturating_add(5_000_000_000);
        let (id,home)=loop {
          let released={
            let _mask=Mask::new(self.host);
            self.with_record(tcb,|r|{
                if !derpl_bridge::thl_release(r.id.get(), current.get(), false) {return Err(Error::Denied);}
                Ok((r.id,r.home))
            })
          };
          match released {
            Ok(value)=>break value,
            Err(Error::Busy) if self.host.now_ns()<deadline=>{self.scheduler().wait(&self.reclaimed,Some(deadline),&mut || {
                let _mask=Mask::new(self.host);
                self.records.leased(|r|r.tcb==tcb)
            });},
            Err(error)=>return Err(error),
          }
        };
        self.pending_release[home].fetch_add(1, Ordering::Release);
        if let aluminos_scheduler::home::Access::Homes(homes)=self.scheduler {
            homes.notify_home(home).map_err(|_|Error::Denied)?;
        }
        let still_registered = || {
            let _mask=Mask::new(self.host);
            self.records.find(|r|r.id==id).is_some()
        };
        loop {
            self.reap()?;
            if !still_registered(){return Ok(());}
            if self.host.now_ns()>=deadline{return Err(Error::Busy);}
            self.scheduler().wait(&self.reclaimed,Some(deadline),&mut || still_registered());
        }
    }
    unsafe fn release_detached_tcb(&self,tcb:usize)->Result<()> {
        self.check("native-threads/release-detached/context");admit_mapping(self.hooks.mapping_stack)?;
        let deadline=self.host.now_ns().saturating_add(5_000_000_000);
        let (home,retired)=loop {
          let released={
            let _mask=Mask::new(self.host);
            match self.with_record(tcb,|r|{
                if !derpl_bridge::thl_release(r.id.get(), self.scheduler().current_id().get(), true) {
                    return Err(Error::Denied);
                }
                Ok((r.home,derpl_bridge::thl_view(r.id.get()).exited && r.handle.is_none()))
            }) {
                Err(Error::Denied) if self.initial.lock().as_ref().is_some_and(|i|i.tls.tcb_pointer()==tcb) => {
                    return Ok(());
                }
                other => other,
            }
          };
          match released {
            Ok(value)=>break value,
            Err(Error::Busy) if self.host.now_ns()<deadline=>{self.scheduler().yield_now();},
            Err(error)=>return Err(error),
          }
        };
        self.pending_release[home].fetch_add(1, Ordering::Release);
        if retired {
            let _pin = aluminos_scheduler::MigrationGuard::new(self.scheduler());
            let current_home = self.scheduler().target().cpu().unwrap_or(0);
            if home == current_home {
                let _ = self.reap();
            } else if let aluminos_scheduler::home::Access::Homes(homes)=self.scheduler {
                let _ = homes.notify_home(home);
            }
        }
        Ok(())
    }
    fn prepare_stack(&self,tcb:usize,entry:usize,argument:usize,request:StackRequest)->Result<PreparedStack> {
        self.check("native-threads/prepare_stack/context");admit_mapping(self.hooks.mapping_stack)?;
        let _mask=Mask::new(self.host);
        // Trait callers also cannot bypass ABI policy by constructing the report.
        if entry==0 || StackRequest::new(0,request.bytes,request.guard)? != request {return Err(Error::Invalid);}
        self.with_record(tcb,|r|{
        if r.prepared.is_none() || r.entry.is_some(){return Err(Error::Busy);}
        if r.info.size!=stack_bytes(request.bytes) {
            let stack=self.stack(request.bytes)?;let info=stack.info();
            let thread=InitialThread::new(r.id.get() as i32,info.base,info.base+info.size,4096,r.tls.canary()).map_err(|_|Error::Invalid)?;
            if !derpl_bridge::thl_replace_stack(r.id.get(), r.info.base as u64, info.base as u64) {
                return Err(Error::Denied);
            }
            unsafe {r.tls.rebind_unstarted_stack(thread);}
            let old = r.stack.replace(ManuallyDrop::new(stack)).expect("prepared stack");
            r.info=info;
            drop(ManuallyDrop::into_inner(old));
        }
        r.entry=Some(Entry{entry,argument,tcb});
        Ok(PreparedStack{info:r.info,guard:4096,cookie:r.info.base+r.info.size})
        })
    }
    fn spawn(&self,tcb:usize,cookie:usize)->Result<i32> {
        self.check("native-threads/spawn/context");admit_mapping(self.hooks.mapping_stack)?;
        let _mask=Mask::new(self.host);
        if let aluminos_scheduler::home::Access::Homes(homes)=self.scheduler{return self.spawn_remote(tcb,cookie,homes);}
        let mut lease=self.records.edit(|v|v.tcb==tcb).ok_or_else(||
            if self.records.find(|v|v.tcb==tcb).is_some(){Error::Busy}else{Error::Denied})?;
        let r=lease.value();
        if cookie!=r.info.base+r.info.size || r.entry.is_none() || r.prepared.is_none(){return Err(Error::Invalid);}
        let entry=r.entry.ok_or(Error::Invalid)?;
        let prepared=r.prepared.take().ok_or(Error::Invalid)?;
        let stack=RetainedStack(r.info);
        let task=unsafe{Task::foreign(entry,enter)};
        let handle=match self.scheduler().spawn_prepared(prepared,Box::new(stack),Box::new(RetainedTls(r.tls.thread_pointer())),task) {
            Ok(handle) => handle,
            Err(_) => {
                self.retire_record(lease);
                return Err(Error::Exhausted);
            }
        };
        // Once published, failure is fail-stop; never unregister a ready task or
        // free a TCB still held by scheduler contexts. No task can run here.
        let assigned=unsafe{self.services.register_task(handle.id(),b"native-cxx-child",true)}.unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/spawn/register-task"));
        unsafe{(self.hooks.register_tcb)(tcb as *mut c_void,assigned)}.unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/spawn/tcb"));
        let id = r.id.get();
        assert!(derpl_bridge::thl_publish(id));
        assert!(derpl_bridge::thl_install_handle(id, r.home));
        r.handle=Some(handle);
        let view=r.view();
        lease.update(view);
        Ok(id as i32)
    }
    fn validate_current_tcb(&self,tcb:usize)->Result<()> {
        self.check("native-threads/validate_current_tcb/context");let _mask=Mask::new(self.host);
        if tcb==0 {return Err(Error::Denied);}
        let tp=unsafe{context::thread_pointer()};
        let id=self.scheduler().current_id();
        if self.records.find(|r|r.id==id && r.live && r.tcb==tcb && r.tp==tp).is_some(){return Ok(());}
        let initial=self.initial.lock();
        if initial.as_ref().is_some_and(|r|r.id==id && r.tls.tcb_pointer()==tcb && r.tls.thread_pointer()==tp){Ok(())}else{Err(Error::Denied)}
    }
    fn current_stack(&self)->Result<StackInfo> {
        self.check("native-threads/current_stack/context");let _mask=Mask::new(self.host);
        let tp=unsafe{context::thread_pointer()};
        let id=self.scheduler().current_id();
        if let Some(r)=self.records.find(|r|r.id==id && r.live && r.tp==tp){return Ok(r.info);}
        let initial=self.initial.lock();
        let r=initial.as_ref().filter(|r|r.id==id && r.tls.thread_pointer()==tp).ok_or(Error::Denied)?;
        Ok(StackInfo{base:r.stack.address() as usize,size:r.stack.bytes() as usize})
    }
    fn terminate_component(&self,status:i32)->! {
        self.check("native-threads/terminate_component/context");
        // Leave no registry borrow/mask on the stack abandoned by parent exit.
        self.current_stack().unwrap_or_else(|_|(self.hooks.fatal_reason)("native-threads/terminate_component"));
        (self.hooks.terminate_component)(status)
    }
}
