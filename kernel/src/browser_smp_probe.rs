//! Actual BrowserOwner executor and immutable mlibc pthread integration.
use alloc::boxed::Box;
use core::{ffi::c_void,ptr,sync::atomic::{AtomicBool,AtomicPtr,AtomicU64,Ordering}};
use aluminos_scheduler::Thread;
use aluminos_executor::{NativeServices,Task};
use crate::{browser_owner::BrowserOwner,browser_smp,browser_guest};
static OWNER:AtomicPtr<BrowserOwner>=AtomicPtr::new(ptr::null_mut());
static WAITING:AtomicBool=AtomicBool::new(false);
static TURN:AtomicU64=AtomicU64::new(0);
static RUN:AtomicU64=AtomicU64::new(0);
static RETIRED:AtomicU64=AtomicU64::new(0);
static NOTIFY:AtomicU64=AtomicU64::new(0);
static SOURCE_NOTIFY:AtomicU64=AtomicU64::new(0);
static ENQUEUE_ACTIVE:[AtomicBool;crate::arch::CPU_CAPACITY]=[const{AtomicBool::new(false)};crate::arch::CPU_CAPACITY];
static SOURCE_ACTIVE:[AtomicBool;crate::arch::CPU_CAPACITY]=[const{AtomicBool::new(false)};crate::arch::CPU_CAPACITY];
static WAITS:AtomicU64=AtomicU64::new(0);
static IDLE_GOAL:AtomicU64=AtomicU64::new(0);
static STDOUT_READY:AtomicBool=AtomicBool::new(false);
static CONSOLE_HELD:AtomicBool=AtomicBool::new(false);
static STDOUT_CONTENDED:AtomicBool=AtomicBool::new(false);
static STDOUT_DONE:AtomicBool=AtomicBool::new(false);
fn before_stdout(){
    STDOUT_READY.store(true,Ordering::Release);
    while !CONSOLE_HELD.load(Ordering::Acquire){core::hint::spin_loop();}
}
fn after_stdout(){STDOUT_DONE.store(true,Ordering::Release);}
pub(crate) fn stdout_contended(){
    if cpu()!=0 && CONSOLE_HELD.load(Ordering::Acquire){STDOUT_CONTENDED.store(true,Ordering::Release);}
}
fn owner()->&'static BrowserOwner{
    // SAFETY: actual permanently retained owner, release-published by CPU0
    // before public pthread creation. Producers only use its qualified API.
    unsafe{OWNER.load(Ordering::Acquire).as_ref()}.expect("probe owner publication")
}
pub(crate) fn before_wait(){IDLE_GOAL.store(crate::arch::smp::idle_counts(0).0+1,Ordering::Relaxed);WAITS.fetch_add(1,Ordering::Relaxed);WAITING.store(true,Ordering::Release);}
pub(crate) fn after_wait(){WAITING.store(false,Ordering::Release);}
pub(crate) fn notified(){
    let home=cpu();
    if SOURCE_ACTIVE[home].load(Ordering::Acquire){SOURCE_NOTIFY.fetch_add(1,Ordering::Release);}
    if home!=0&&ENQUEUE_ACTIVE[home].load(Ordering::Acquire){NOTIFY.fetch_add(1,Ordering::Release);}
}
fn cpu()->usize{crate::arch::runtime::current_cpu_index().unwrap_or_else(||browser_guest::smp_fatal())}
struct Payload{sequence:u64}
unsafe extern "C" fn run(pointer:*mut c_void){
    owner().assert_owner();
    // SAFETY: exclusively transferred owned Send payload; borrowed only on the
    // real owner by Runtime before its paired destroy callback.
    let payload=unsafe{&*pointer.cast::<Payload>()};
    assert_eq!(RUN.fetch_add(1,Ordering::AcqRel),payload.sequence);
}
unsafe extern "C" fn destroy(pointer:*mut c_void){
    owner().assert_owner();let _mask=owner().irq_mask();
    // SAFETY: paired exactly-once retirement by the actual owner Runtime;
    // producer gave up the Box and no run borrow remains.
    let payload=unsafe{Box::from_raw(pointer.cast::<Payload>())};
    assert_eq!(RETIRED.fetch_add(1,Ordering::AcqRel),payload.sequence);
    drop(payload);
}
fn shared()->bool{browser_smp::homes().cpu_count()==1}
fn produce(worker:usize)->usize{
    let placement=crate::thread_affinity::Placement::new(browser_smp::homes().cpu_count(),0).unwrap();
    assert_eq!(cpu(),placement.worker(worker));
    let o=owner();let start=o.now_ms();
    for round in 0..16 {
        let sequence=round*4+worker as u64;
        loop {
            if TURN.load(Ordering::Acquire)==sequence && RETIRED.load(Ordering::Acquire)==sequence
                && (shared() || crate::arch::smp::idle_counts(0).0>=IDLE_GOAL.load(Ordering::Acquire))
                && WAITING.compare_exchange(true,false,Ordering::AcqRel,Ordering::Acquire).is_ok(){break;}
            if o.now_ms().saturating_sub(start)>10_000{browser_guest::smp_fatal();}
            browser_smp::homes().current().unwrap().yield_now();
        }
        let pointer={let _mask=o.irq_mask();Box::into_raw(Box::new(Payload{sequence})).cast()};
        let home=cpu();
        // A real source wake may precede queue publication. It must neither be
        // counted as an enqueue nor consume the later task's owner wake.
        SOURCE_ACTIVE[home].store(true,Ordering::Release);
        o.notify_input();
        SOURCE_ACTIVE[home].store(false,Ordering::Release);
        // enqueue's native notify is synchronous and never schedules or calls
        // foreign code; counter-only IRQs cannot run this Rust observation hook.
        ENQUEUE_ACTIVE[home].store(true,Ordering::Release);
        // SAFETY: actual owner queue, static authentic callbacks, exclusive Send
        // Box ownership transfer; no producer reference survives this enqueue.
        unsafe{o.probe_runtime().enqueue(Task{capture:pointer,run:Some(run),destroy:Some(destroy)});}
        ENQUEUE_ACTIVE[home].store(false,Ordering::Release);
        TURN.store(sequence+1,Ordering::Release);
    }
    0
}
fn drive(){
    let o=owner();o.assert_owner();let start=o.now_ms();
    if !shared(){
    while !STDOUT_READY.load(Ordering::Acquire){
        if o.now_ms().saturating_sub(start)>10_000{browser_guest::smp_fatal();}
    }
    browser_guest::smp_hold_console(||{
        CONSOLE_HELD.store(true,Ordering::Release);
        // Controlled bounded guest experiment: the peer has already reached
        // public write. No Host call, scheduling or lock acquisition here.
        // A broken peer is bounded by the external focused-guest deadline.
        while !STDOUT_CONTENDED.load(Ordering::Acquire){core::hint::spin_loop();}
    });
    while !STDOUT_DONE.load(Ordering::Acquire){
        if o.now_ms().saturating_sub(start)>10_000{browser_guest::smp_fatal();}
    }
    browser_guest::smp_log(format_args!("AluminOS: SMP-BROWSER-CONSOLE PASS stdout=peer diagnostic=held progress=true"));
    }
    let before=crate::arch::smp::idle_counts(0);
    while RETIRED.load(Ordering::Acquire)<64{
        o.probe_runtime().dispatch_one();
        if o.now_ms().saturating_sub(start)>10_000{browser_guest::smp_fatal();}
    }
    let after=crate::arch::smp::idle_counts(0);
    let wfi=after.0-before.0;let sgi=after.1-before.1;
    if !shared(){assert!(wfi>=64 && sgi>0);}
    browser_guest::smp_log(format_args!("AluminOS: SMP-BROWSER-IDLE wfi={wfi} sgi={sgi}"));
}
pub(crate) fn exercise(o:&'static BrowserOwner){
    o.assert_owner();assert_eq!(cpu(),0);
    assert!(OWNER.compare_exchange(ptr::null_mut(),core::ptr::from_ref(o).cast_mut(),Ordering::Release,Ordering::Relaxed).is_ok());
    let placement=crate::thread_affinity::Placement::new(browser_smp::homes().cpu_count(),0).unwrap();
    let console=(!shared()).then_some(aluminos_libc_thread_runtime::smp_probe::ConsoleProbe{before:before_stdout,after:after_stdout});
    // SAFETY: initialized authentic mlibc owner/exports; callbacks unwind nowhere
    // and actual joins retain every borrowed probe record until child teardown.
    let report=unsafe{aluminos_libc_thread_runtime::smp_probe::run(cpu,browser_guest::smp_fatal,drive,produce,
        aluminos_libc_thread_runtime::smp_probe::Expected{owner:0,homes:core::array::from_fn(|id|placement.worker(id)),outcomes:[0;4],console})}.unwrap_or_else(|_|browser_guest::smp_fatal());
    assert_eq!(report.sync_rounds,1024);assert!(report.condition_waits>0);
    browser_guest::smp_log(format_args!("AluminOS: SMP-BROWSER-SYNC mutex=true condvar=true rounds=1024"));
    browser_guest::smp_log(format_args!("AluminOS: SMP-BROWSER-SYNC-WAITS count={}",report.condition_waits));
    let start=o.now_ms();
    while browser_smp::reaped()!=4{
        if o.now_ms().saturating_sub(start)>5_000{browser_guest::smp_fatal();}
        browser_smp::homes().current().unwrap().yield_now();
    }
    assert_eq!(RUN.load(Ordering::Acquire),64);assert_eq!(RETIRED.load(Ordering::Acquire),64);
    assert_eq!(TURN.load(Ordering::Acquire),64);assert_eq!(NOTIFY.load(Ordering::Acquire),if shared(){0}else{64});
    assert_eq!(SOURCE_NOTIFY.load(Ordering::Acquire),64);
    assert!(WAITS.load(Ordering::Acquire)>=64);
    for id in 0..4{browser_guest::smp_log(format_args!("AluminOS: SMP-BROWSER-WORKER id={id} home={} tls={} identity={} rounds=128",report.homes[id],report.tls[id],report.identities[id]));}
    browser_guest::smp_log(format_args!("AluminOS: SMP-BROWSER-EXECUTOR owner=0 tasks=64 retired=64 remote-notify={} waits={}",NOTIFY.load(Ordering::Acquire),WAITS.load(Ordering::Acquire)));
    browser_guest::smp_log(format_args!("AluminOS: SMP-BROWSER-NOTIFY PASS enqueues=64 sources=64 distinguished=true"));
    crate::browser_http_probe::exercise(o);
    if shared(){
        browser_guest::smp_log(format_args!("AluminOS: SMP-BROWSER-SHARED PASS owner=0 workers=0 executor=owner devices=retained"));
        return;
    }
    #[cfg(not(feature="test-smp-http-stress"))]
    crate::browser_http_probe::failure(o);
    browser_guest::smp_log(format_args!("AluminOS: SMP-BROWSER-OWNER PASS owner=0 workers=1,2,3 executor=owner devices=retained"));
}
