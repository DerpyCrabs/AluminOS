//! Finite real executor/Host deadline measurement. No browser archives.
use alloc::{boxed::Box, vec::Vec};
use core::{ffi::c_void, fmt::Write, sync::atomic::{AtomicBool, AtomicU64, Ordering}};
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_executor::{NativeServices, Runtime, Task};
use aluminos_scheduler::{Exit, JoinHandle, RunResult, Scheduler, SendTask, TaskTransfer, Thread};
use crate::{acpi_host::BootstrapHost, arch, board, executor_wake::ExecutorWake,
    frame_owner::Frames, smp_runtime::{self, HomeService, Hooks}, thread_runtime::{ClockIrq, PageStack, ProbeTls}};
const SAMPLES: usize = 100_000;
type Executor = Runtime<Backend, 1>;
static BACKEND: spin::Mutex<Option<&'static Backend>> = spin::Mutex::new(None);
static EXECUTOR: spin::Mutex<Option<&'static Executor>> = spin::Mutex::new(None);
static RESULTS: spin::Mutex<Vec<Record>> = spin::Mutex::new(Vec::new());
static WAITING: AtomicBool = AtomicBool::new(false);
static IDLE_GOAL: AtomicU64 = AtomicU64::new(0);
static CALLBACK: AtomicU64 = AtomicU64::new(0);
static SENT: AtomicU64 = AtomicU64::new(0);
static REMOTE: AtomicBool = AtomicBool::new(false);
static RECEIVED: AtomicU64 = AtomicU64::new(0);
static REMOTE_TOKEN: spin::Mutex<Option<&'static aluminos_scheduler::WaitToken>> = spin::Mutex::new(None);
fn remote_token() -> &'static aluminos_scheduler::WaitToken { REMOTE_TOKEN.lock().unwrap() }
static AP_CHECKED: AtomicBool = AtomicBool::new(false);
static JOINED: AtomicU64 = AtomicU64::new(0);
struct Backend { host: &'static BootstrapHost, wake: ExecutorWake }
// SAFETY: authentic fixed native homes; ExecutorWake resolves caller-local
// scheduler access. Shared observations are atomic, owner alone waits/dispatches.
unsafe impl Sync for Backend {}
struct Mask(&'static BootstrapHost, Option<InterruptState>);
impl Drop for Mask { fn drop(&mut self) { self.0.restore_interrupts(self.1.take().unwrap()); } }
fn mask(host: &'static BootstrapHost) -> Mask { Mask(host, Some(host.disable_interrupts())) }
fn backend() -> &'static Backend { BACKEND.lock().expect("probe backend") }
fn executor() -> &'static Executor { EXECUTOR.lock().expect("probe executor") }
// SAFETY: permanent authentic Host/clock, fixed owner and native wait/SGI
// adapter; no queue guard spans scheduling, callbacks or external notification.
unsafe impl NativeServices for Backend {
    type Mask<'a> = Mask;
    fn mask(&self) -> Mask { mask(self.host) }
    fn is_current_context(&self) -> bool { smp_runtime::admitted() }
    fn is_owner_thread(&self) -> bool { self.wake.is_owner().expect("owner check") }
    fn now_ms(&self) -> u64 { self.host.now_ns()/1_000_000 }
    fn now_ns(&self) -> u64 { self.host.now_ns() }
    fn poll(&self) {}
    fn wait(&self, epoch: &AtomicU64, observed: u64, deadline: Option<u64>) {
        self.wait_ns(epoch, observed, deadline.map(|ms|ms.checked_mul(1_000_000).unwrap()));
    }
    fn wait_ns(&self, epoch: &AtomicU64, observed: u64, deadline: Option<u64>) {
        IDLE_GOAL.store(arch::smp::idle_counts(0).0+1, Ordering::Relaxed);
        WAITING.store(true, Ordering::Release);
        self.wake.wait(epoch, observed, deadline).expect("executor wait");
        WAITING.store(false, Ordering::Release);
    }
    fn notify(&self) { self.wake.notify().expect("executor notify"); }
    fn fatal(&self) -> ! { crate::component_runtime::fatal("deadline probe executor") }
}
unsafe extern "C" fn callback(_: *mut c_void) {
    let b=backend();
    let now=b.host.now_ns();
    assert_eq!(arch::runtime::current_cpu_index(),Some(0));
    assert!(b.is_owner_thread());
    CALLBACK.store(now,Ordering::Release);
}
unsafe extern "C" fn destroy(_: *mut c_void) {}
fn task() -> Task { Task { capture: core::ptr::null_mut(), run: Some(callback), destroy: Some(destroy) } }
struct Record { class: u64, remote: bool, elapsed: [u64;3], late: [u64;3], total: u64, wfi: u64, sgi: u64 }
fn quantiles(values: &mut [u64]) -> [u64;3] {
    assert_eq!(values.len(),SAMPLES); values.sort_unstable();
    [values[SAMPLES/2-1], values[SAMPLES*99/100-1], values[SAMPLES-1]]
}
fn measure(host: &'static BootstrapHost) {
    let scheduler=smp_runtime::homes().current().expect("owner home");
    let b=Box::leak(Box::new(Backend {host,wake:ExecutorWake::new(smp_runtime::homes(),scheduler.current_id()).expect("wake")}));
    *BACKEND.lock()=Some(b);
    let e=Box::leak(Box::new(Executor::new(b))); *EXECUTOR.lock()=Some(e);
    for class in [0,50,200,1000,5000] {
        let mut elapsed=Vec::with_capacity(SAMPLES); let mut late=Vec::with_capacity(SAMPLES);
        let before=arch::smp::idle_counts(0);
        for _ in 0..SAMPLES {
            let arm=host.now_ns(); let due=arm+class*1000;
            // SAFETY: immortal executor, stateless callbacks, no capture ownership.
            unsafe { e.enqueue_at_ns(due,task()); }
            e.dispatch_one();
            let fired=CALLBACK.load(Ordering::Acquire);
            assert!(fired>=due,"early timer callback");
            elapsed.push(fired-arm); late.push(fired-due);
        }
        let total=late.iter().sum(); let after=arch::smp::idle_counts(0);
        RESULTS.lock().push(Record {class,remote:false,elapsed:quantiles(&mut elapsed),late:quantiles(&mut late),total,wfi:after.0-before.0,sgi:after.1-before.1});
    }
    let mut elapsed=Vec::with_capacity(SAMPLES);
    let before=arch::smp::idle_counts(0);
    REMOTE.store(true,Ordering::Release);
    scheduler.wake(remote_token(),true);
    for i in 0..SAMPLES {
        e.dispatch_one();
        let fired=CALLBACK.load(Ordering::Acquire); let sent=SENT.load(Ordering::Acquire);
        assert!(fired>=sent); elapsed.push(fired-sent);
        RECEIVED.store(i as u64+1,Ordering::Release);
    }
    let total=elapsed.iter().sum(); let after=arch::smp::idle_counts(0);
    let q=quantiles(&mut elapsed);
    RESULTS.lock().push(Record {class:0,remote:true,elapsed:q,late:q,total,wfi:after.0-before.0,sgi:after.1-before.1});
}
fn produce(host: &'static BootstrapHost) {
    let scheduler=smp_runtime::homes().current().expect("producer home");
    scheduler.wait(remote_token(),None,&mut || !REMOTE.load(Ordering::Acquire));
    let e=executor();
    for i in 0..SAMPLES {
        let start=host.now_ns();
        while RECEIVED.load(Ordering::Acquire)!=i as u64 || !WAITING.load(Ordering::Acquire)
            || arch::smp::idle_counts(0).0<IDLE_GOAL.load(Ordering::Acquire) {
            assert!(host.now_ns()-start<5_000_000_000,"remote handshake timeout");
            scheduler.yield_now();
        }
        WAITING.store(false,Ordering::Release);
        SENT.store(host.now_ns(),Ordering::Release);
        // SAFETY: stateless callbacks, no borrowed payload, authenticated home1
        // transfers to the sole owner0 of this permanent native executor.
        unsafe { e.enqueue(task()); }
    }
    while RECEIVED.load(Ordering::Acquire)!=SAMPLES as u64 {scheduler.yield_now();}
    // Functional qualification of the AP-owned generic timer after all latency
    // samples, so this workload cannot alter their distributions.
    let token=aluminos_scheduler::WaitToken::new().unwrap();
    for us in [0,50,200,1000,5000] {
        for _ in 0..200 {
            let due=host.now_ns()+us*1000;
            assert_eq!(scheduler.wait(&token,Some(due),&mut ||true),aluminos_scheduler::WaitResult::TimedOut);
            assert!(host.now_ns()>=due);
        }
    }
    AP_CHECKED.store(true,Ordering::Release);
}
fn log(_:core::fmt::Arguments<'_>) {}
pub(crate) fn initialize(cpus:usize)->Hooks {
    arch::smp::enable_idle_timing();
    assert!(cpus>=2,"remote wake measurement needs two CPUs");
    *REMOTE_TOKEN.lock()=Some(Box::leak(Box::new(aluminos_scheduler::WaitToken::new().unwrap())));
    Hooks {service,log}
}
struct Service { scheduler:&'static Scheduler<'static,ClockIrq<'static>>, handles:Vec<JoinHandle> }
fn service(scheduler:&'static Scheduler<'static,ClockIrq<'static>>,_:&'static Frames)->Box<dyn HomeService> {
    Box::new(Service {scheduler,handles:Vec::with_capacity(1)})
}
impl HomeService for Service {
    fn before_run(&mut self) {
        while let Some(package)=smp_runtime::homes().take().expect("probe inbox") {
            self.handles.push(self.scheduler.spawn_transfer(package).expect("probe spawn"));
        }
    }
    fn after_run(&mut self) {
        let mut i=0;
        while i<self.handles.len() {
            match self.scheduler.try_join(&mut self.handles[i]).expect("probe join") {
                Some(Exit(0))=>{let _joined=self.handles.swap_remove(i);JOINED.fetch_add(1,Ordering::Release);smp_runtime::notify_home(0);}
                Some(_)=>panic!("probe exit"), None=>i+=1,
            }
        }
    }
}
pub(crate) fn run(running:arch::smp::Running,host:&'static BootstrapHost,frames:&'static Frames,
    mut console:board::Console,psci:aluminos_acpi::Psci)->! {
    smp_runtime::enter_primary(move || {
        for home in 0..2 {
            let prepared=smp_runtime::homes().target(home).unwrap().prepare_thread().unwrap();
            let _mask=mask(host);
            let stack=Box::new(PageStack::allocate(frames,256).unwrap());
            let tls=Box::new(ProbeTls::allocate(frames,home).unwrap());
            let task=SendTask::new(move |_| { if home==0 {measure(host);} else {produce(host);} Exit(0) });
            assert!(smp_runtime::homes().submit(home,TaskTransfer::new(prepared,stack,tls,task)).is_ok());
        }
        let scheduler=smp_runtime::homes().current().unwrap(); let mut primary=service(scheduler,frames);
        let start=host.now_ns(); let mut printed=0;
        while JOINED.load(Ordering::Acquire)!=2 {
            let observed=smp_runtime::epoch(); primary.before_run();
            let result=scheduler.run(1).unwrap(); primary.after_run(); host.dispatch().unwrap();
            let records=RESULTS.lock();
            for r in &records[printed..] {
                writeln!(console,"AluminOS: DEADLINE kind={} us={} n={} elapsed-p50={} elapsed-p99={} elapsed-max={} late-p50={} late-p99={} late-max={} late-total={} wfi={} sgi={}",if r.remote {"remote"} else {"timer"},r.class,SAMPLES,r.elapsed[0],r.elapsed[1],r.elapsed[2],r.late[0],r.late[1],r.late[2],r.total,r.wfi,r.sgi).unwrap();
            }
            printed=records.len(); drop(records);
            assert!(host.now_ns()-start<1_200_000_000_000,"deadline probe timeout");
            if let RunResult::Idle{next_deadline}=result {smp_runtime::primary_idle(observed,next_deadline,None);}
        }
        assert_eq!(printed,6);
        assert!(AP_CHECKED.load(Ordering::Acquire));
        writeln!(console,"AluminOS: DEADLINE-AP PASS owner=1 samples=1000 early=0").unwrap();
        smp_runtime::stop_joined(); running.finish(&mut console).unwrap();
        for cpu in 0..smp_runtime::homes().cpu_count() {
            let stats=arch::smp::idle_accounting(cpu);
            let (spins,spin_ns)=arch::smp::spin_accounting(cpu);
            writeln!(console,"AluminOS: SPIN cpu={cpu} threshold-ns={} entries={spins} elapsed-ns={spin_ns}",arch::smp::SHORT_DEADLINE_SPIN_NS).unwrap();
            let (entries,sgi)=arch::smp::idle_counts(cpu);
            assert_eq!(entries,stats[0],"unaccounted WFI return");
            writeln!(console,"AluminOS: WFI cpu={cpu} entries={entries} returns={} elapsed-ns={} exit-late-total={} exit-late-max={} timer={} sgi={sgi}",stats[0],stats[1],stats[2],stats[3],stats[4]).unwrap();
        }
        writeln!(console,"AluminOS: DEADLINE PASS samples=600000 owner=0 producer=1 early=0").unwrap();
        writeln!(console,"AluminOS: TEST PASS").unwrap(); console.drain().ok(); board::exit(true,psci)
    })
}
