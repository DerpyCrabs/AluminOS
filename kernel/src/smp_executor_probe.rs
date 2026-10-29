//! Real executor producer/owner integration using native pthread scheduler homes.
use alloc::boxed::Box;
use core::{ffi::c_void, ptr, sync::atomic::{AtomicBool,AtomicPtr,AtomicU64,Ordering}};
use aluminos_acpi::host::{Host,InterruptState};
use aluminos_executor::{NativeServices,Runtime,Task};
use aluminos_scheduler::{home::Homes,Thread,ThreadId};
use crate::{acpi_host::BootstrapHost,executor_wake::ExecutorWake,thread_runtime::ClockIrq};
const TASKS:u64=64;
type Executor=Runtime<Backend,64>;
struct Backend {
    host:&'static BootstrapHost,
    homes:&'static Homes<ClockIrq<'static>>,
    wake:ExecutorWake,
    context:fn()->bool,
    fatal:fn()->!,
}
// SAFETY: only authenticated fixed foreground homes access this permanent
// backend. Mutable counters are atomic; wake resolves the caller's own home.
unsafe impl Sync for Backend {}
struct Mask<'a>(&'a BootstrapHost,Option<InterruptState>);
impl Drop for Mask<'_>{fn drop(&mut self){self.0.restore_interrupts(self.1.take().unwrap());}}
static EXECUTOR:AtomicPtr<Executor>=AtomicPtr::new(ptr::null_mut());
static BACKEND:AtomicPtr<Backend>=AtomicPtr::new(ptr::null_mut());
static WAITING:AtomicBool=AtomicBool::new(false);
static IDLE_GOAL:AtomicU64=AtomicU64::new(0);
static TURN:AtomicU64=AtomicU64::new(0);
static RUN:AtomicU64=AtomicU64::new(0);
static RETIRED:AtomicU64=AtomicU64::new(0);
static SOURCE:AtomicBool=AtomicBool::new(false);
static SOURCE_CHECKED:AtomicBool=AtomicBool::new(false);
static SOURCE_PUBLISHED:AtomicBool=AtomicBool::new(false);
static SOURCE_PASSED:AtomicBool=AtomicBool::new(false);
static RESERVED_PASSED:AtomicBool=AtomicBool::new(false);
static PASSED:AtomicBool=AtomicBool::new(false);
fn backend()->&'static Backend{
    // SAFETY: initialized once by the actual owner before any producer starts;
    // release/acquire publication and permanent retained ownership.
    unsafe{BACKEND.load(Ordering::Acquire).as_ref()}.expect("executor backend published")
}
fn executor()->&'static Executor{
    // SAFETY: same permanent publication, before any pthread creation.
    unsafe{EXECUTOR.load(Ordering::Acquire).as_ref()}.expect("executor published")
}
// SAFETY: real Native Host masks/clock and authentic home scheduler; no hook
// holds a queue/metadata lock over dispatch. Owner-only wait uses the same
// ExecutorWake adapter as BrowserOwner, and notify is real WaitDomain/SGI wake.
unsafe impl NativeServices for Backend{
    type Mask<'a>=Mask<'a>;
    fn mask(&self)->Mask<'_>{Mask(self.host,Some(self.host.disable_interrupts()))}
    fn is_current_context(&self)->bool{(self.context)()}
    fn is_owner_thread(&self)->bool{self.wake.is_owner().unwrap_or_else(|_|(self.fatal)())}
    fn now_ms(&self)->u64{self.host.now_ns()/1_000_000}
    fn now_ns(&self)->u64{self.host.now_ns()}
    // Model a separately owned native source, with a deterministic publication
    // after its empty check. Actual HTTP/device guests run earlier in this image.
    fn poll(&self){
        if SOURCE.swap(false,Ordering::AcqRel) {
            let pointer={let _mask=self.mask();Box::into_raw(Box::new(Payload{sequence:TASKS})).cast()};
            // SAFETY: owner-local exclusive Send payload and existing callbacks;
            // the remote producer publishes only a native source flag.
            unsafe{executor().enqueue(Task{capture:pointer,run:Some(run),destroy:Some(destroy)});}
        } else if RETIRED.load(Ordering::Acquire)==TASKS && !SOURCE_PUBLISHED.load(Ordering::Acquire) {
            SOURCE_CHECKED.store(true,Ordering::Release);
            let started=self.host.now_ns();
            while !SOURCE_PUBLISHED.load(Ordering::Acquire) {
                if self.host.now_ns().saturating_sub(started)>5_000_000_000{self.fatal();}
                core::hint::spin_loop();
            }
            // Deliberately return without re-reading the just-published source.
        }
    }
    fn wait(&self,epoch:&AtomicU64,observed:u64,deadline_ms:Option<u64>){
        self.wait_ns(epoch,observed,deadline_ms.map(|ms|ms.checked_mul(1_000_000).unwrap_or_else(||(self.fatal)())));
    }
    fn wait_ns(&self,epoch:&AtomicU64,observed:u64,deadline:Option<u64>){
        if !self.is_owner_thread(){(self.fatal)();}
        if SOURCE.load(Ordering::Acquire) && SOURCE_PUBLISHED.load(Ordering::Acquire)
            && epoch.load(Ordering::Acquire)==observed {
            crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-SOURCE FAIL publication lost after poll"));
            self.fatal();
        }
        IDLE_GOAL.store(crate::arch::smp::idle_counts(1).0+1,Ordering::Relaxed);
        WAITING.store(true,Ordering::Release);
        self.wake.wait(epoch,observed,deadline).unwrap_or_else(|_|(self.fatal)());
        WAITING.store(false,Ordering::Release);
    }
    fn notify(&self){self.wake.notify().unwrap_or_else(|_|(self.fatal)());}
    fn fatal(&self)->!{(self.fatal)()}
}
pub(crate) fn initialize(host:&'static BootstrapHost,homes:&'static Homes<ClockIrq<'static>>,
    owner:ThreadId,context:fn()->bool,fatal:fn()->!){
    let wake=ExecutorWake::new(homes,owner).unwrap_or_else(|_|fatal());
    let backend:&'static Backend=Box::leak(Box::new(Backend{host,homes,wake,context,fatal}));
    let executor=Box::leak(Box::new(Executor::new(backend)));
    BACKEND.store(core::ptr::from_ref(backend).cast_mut(),Ordering::Release);EXECUTOR.store(executor,Ordering::Release);
}
struct Payload{sequence:u64}
unsafe extern "C" fn run(pointer:*mut c_void){
    let b=backend();if !b.is_owner_thread(){b.fatal();}
    // SAFETY: producer transferred one exclusive Send Box<Payload>. Runtime
    // lends it only to its owner run callback, before exactly-once destruction.
    let payload=unsafe{&*pointer.cast::<Payload>()};
    if RUN.fetch_add(1,Ordering::AcqRel)!=payload.sequence{b.fatal();}
}
unsafe extern "C" fn destroy(pointer:*mut c_void){
    let b=backend();if !b.is_owner_thread(){b.fatal();}
    let _mask=b.mask();
    // SAFETY: authentic transferred Box, no producer access remains. Runtime
    // invokes destroy exactly once on the owner, after run's borrow has ended.
    let payload=unsafe{Box::from_raw(pointer.cast::<Payload>())};
    if RETIRED.fetch_add(1,Ordering::AcqRel)!=payload.sequence{b.fatal();}
    drop(payload);
}
pub(crate) fn produce(worker:usize)->usize{
    let b=backend();let e=executor();let started=b.host.now_ns();
    if crate::arch::runtime::current_cpu_index()!=Some(2+worker%2){b.fatal();}
    for round in 0..TASKS/4{
        let sequence=round*4+worker as u64;
        loop{
            if TURN.load(Ordering::Acquire)==sequence && RETIRED.load(Ordering::Acquire)==sequence
                && WAITING.load(Ordering::Acquire)
                && crate::arch::smp::idle_counts(1).0>=IDLE_GOAL.load(Ordering::Acquire)
                && WAITING.compare_exchange(true,false,Ordering::AcqRel,Ordering::Acquire).is_ok(){break;}
            if b.host.now_ns().saturating_sub(started)>10_000_000_000{b.fatal();}
            b.homes.current().unwrap_or_else(|_|b.fatal()).yield_now();
        }
        let pointer={let _mask=b.mask();Box::into_raw(Box::new(Payload{sequence})).cast()};
        // SAFETY: exclusive owned Send payload; producer gives up all access.
        // Authentic static callbacks run/destroy only on the fixed ownerCPU1.
        unsafe{e.enqueue(Task{capture:pointer,run:Some(run),destroy:Some(destroy)});}
        TURN.store(sequence+1,Ordering::Release);
    }
    let outcome=crate::worker_panic::exercise(worker,b.homes);
    if worker==1 {
        while !SOURCE_CHECKED.load(Ordering::Acquire) {
            if b.host.now_ns().saturating_sub(started)>10_000_000_000{b.fatal();}
            b.homes.current().unwrap_or_else(|_|b.fatal()).yield_now();
        }
        SOURCE.store(true,Ordering::Release);
        e.notify_source();
        SOURCE_PUBLISHED.store(true,Ordering::Release);
    }
    outcome
}
pub(crate) fn drive(){
    let b=backend();let e=executor();if !b.is_owner_thread(){b.fatal();}
    let before=crate::arch::smp::idle_counts(1);
    for _ in 0..TASKS{e.dispatch_one();}
    let after=crate::arch::smp::idle_counts(1);
    let wfi=after.0-before.0;let sgi=after.1-before.1;
    if RUN.load(Ordering::Acquire)!=TASKS || RETIRED.load(Ordering::Acquire)!=TASKS || wfi<TASKS || sgi==0{b.fatal();}
    crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-EXECUTOR IDLE wfi={wfi} sgi={sgi}"));
    PASSED.store(true,Ordering::Release);
    e.dispatch_one();
    if RUN.load(Ordering::Acquire)!=TASKS+1 || RETIRED.load(Ordering::Acquire)!=TASKS+1
        || !SOURCE_PUBLISHED.load(Ordering::Acquire) {b.fatal();}
    SOURCE_PASSED.store(true,Ordering::Release);
    if !crate::smp_reservation_probe::exercise(b) {
        crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-RESERVATION FAIL nested capacity accounting"));
        b.fatal();
    }
    RESERVED_PASSED.store(true,Ordering::Release);
}
pub(crate) fn finish(){
    crate::worker_panic::finish();
    if !RESERVED_PASSED.load(Ordering::Acquire)||!SOURCE_PASSED.load(Ordering::Acquire)||!PASSED.load(Ordering::Acquire)||TURN.load(Ordering::Acquire)!=TASKS{backend().fatal();}
    crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-RESERVATION PASS ordinary=2 native=2 active=counted nesting=3 captures=8 destroyed=8 fifo=true retry=identical destructor=counted"));
    crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-SOURCE PASS producer=3 owner=1 race=poll-notify preserved=true retired=1"));
    crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-EXECUTOR PASS owner=1 tasks=64 retired=64 ordering=fifo parked=true wake=sgi"));
}
