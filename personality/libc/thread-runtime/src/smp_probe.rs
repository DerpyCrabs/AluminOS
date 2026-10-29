//! Focused caller of the unchanged pinned mlibc public ABI, never native API.
use core::{cell::UnsafeCell, ffi::{c_int, c_void}, ptr, sync::atomic::{AtomicBool, AtomicUsize, Ordering}};

// Pinned bits/posix/pthread_t.h defines an opaque __mlibc_thread_data pointer.
// Attributes are null. Pinned public pthread_sizes/types specify64 opaque bytes
// aligned to8 on this64-bit target; implementation fields are never reproduced.
#[repr(C,align(8))]
struct Opaque([u8;64]);
unsafe extern "C" {
    fn pthread_create(out: *mut *mut c_void, attributes: *const c_void,
        entry: unsafe extern "C" fn(*mut c_void) -> *mut c_void, argument: *mut c_void) -> c_int;
    fn pthread_join(thread: *mut c_void, result: *mut *mut c_void) -> c_int;
    fn pthread_self() -> *mut c_void;
    fn sched_yield() -> c_int;
    fn __errno_location() -> *mut c_int;
    fn write(fd:c_int,buffer:*const c_void,count:usize)->isize;
    fn pthread_mutex_init(mutex:*mut Opaque,attribute:*const c_void)->c_int;
    fn pthread_mutex_destroy(mutex:*mut Opaque)->c_int;
    fn pthread_mutex_lock(mutex:*mut Opaque)->c_int;
    fn pthread_mutex_unlock(mutex:*mut Opaque)->c_int;
    fn pthread_cond_init(condition:*mut Opaque,attribute:*const c_void)->c_int;
    fn pthread_cond_destroy(condition:*mut Opaque)->c_int;
    fn pthread_cond_wait(condition:*mut Opaque,mutex:*mut Opaque)->c_int;
    fn pthread_cond_broadcast(condition:*mut Opaque)->c_int;
}
struct Shared {
    ready:AtomicUsize,cancel:AtomicBool,mutex:UnsafeCell<Opaque>,condition:UnsafeCell<Opaque>,
    sequence:AtomicUsize,critical:AtomicBool,waits:AtomicUsize,
}
struct Worker<'a> {
    shared: &'a Shared,
    cpu: fn() -> usize,
    work: fn(usize) -> usize,
    fatal:fn()->!,
    number: usize,
    home: AtomicUsize,
    tls: AtomicUsize,
    identity: AtomicUsize,
    console:Option<ConsoleProbe>,
}
#[derive(Clone,Copy)]
pub struct ConsoleProbe { pub before:fn(), pub after:fn() }
pub struct Expected { pub owner:usize, pub homes:[usize;4], pub outcomes:[usize;4], pub console:Option<ConsoleProbe> }
pub struct Report {
    pub sync_rounds:usize,
    pub condition_waits:usize,
    pub homes: [usize; 4],
    pub tls: [usize; 4],
    pub identities: [usize; 4],
}
fn rejected(worker:&Worker<'_>,code:usize)->*mut c_void {
    worker.shared.cancel.store(true,Ordering::Release); code as *mut c_void
}
unsafe extern "C" fn worker(argument: *mut c_void) -> *mut c_void {
    // SAFETY: run retains the immutable Worker and Shared on its live owner
    // stack until every successfully created pthread has joined. Only atomic
    // result fields are written; no C callback retains this borrowed record.
    // The only non-atomic interior bytes are opaque C mutex/condition storage,
    // initialized before creation and destroyed after all joins. No Rust byte
    // references or field interpretation alias those concurrent C operations.
    let w = unsafe { &*argument.cast::<Worker<'_>>() };
    let home = (w.cpu)();
    // SAFETY: this callback is invoked by the actual initialized mlibc pthread
    // entry, with its own live TLS. Calls may yield but never migrate its CPU.
    unsafe {
        let tls = __errno_location();
        let identity = pthread_self();
        if tls.is_null() || identity.is_null() { return rejected(w,1); }
        w.home.store(home, Ordering::Release);
        w.tls.store(tls as usize, Ordering::Release);
        w.identity.store(identity as usize, Ordering::Release);
        w.shared.ready.fetch_add(1, Ordering::Release);
        while w.shared.ready.load(Ordering::Acquire) != 4 {
            if w.shared.cancel.load(Ordering::Acquire) { return rejected(w,2); }
            if sched_yield() != 0 { return rejected(w,3); }
        }
        for round in 0..128 {
            let value = (w.number * 1000 + round + 1) as c_int;
            *tls = value;
            if sched_yield() != 0 || *tls != value || __errno_location() != tls
                || pthread_self() != identity || (w.cpu)() != home {
                return rejected(w,4);
            }
        }
        for round in 0..256 {
            if pthread_mutex_lock(w.shared.mutex.get())!=0{(w.fatal)();}
            if w.shared.critical.swap(true,Ordering::AcqRel){(w.fatal)();}
            let expected=round*4+w.number;
            while w.shared.sequence.load(Ordering::Relaxed)!=expected {
                if w.shared.cancel.load(Ordering::Acquire){(w.fatal)();}
                w.shared.critical.store(false,Ordering::Release);
                w.shared.waits.fetch_add(1,Ordering::Relaxed);
                if pthread_cond_wait(w.shared.condition.get(),w.shared.mutex.get())!=0{(w.fatal)();}
                if w.shared.critical.swap(true,Ordering::AcqRel){(w.fatal)();}
            }
            // Force real cross-home contention while holding the public mutex.
            if round%8==0 && sched_yield()!=0{(w.fatal)();}
            if w.shared.sequence.fetch_add(1,Ordering::Relaxed)!=expected{(w.fatal)();}
            if pthread_cond_broadcast(w.shared.condition.get())!=0{(w.fatal)();}
            w.shared.critical.store(false,Ordering::Release);
            if pthread_mutex_unlock(w.shared.mutex.get())!=0{(w.fatal)();}
        }
        if w.number==0 {
            if let Some(probe)=w.console {
                (probe.before)();
                let bytes=b"AluminOS: SMP-CONSOLE peer stdout\n";
                if write(1,bytes.as_ptr().cast(),bytes.len())!=bytes.len() as isize{(w.fatal)();}
                (probe.after)();
            }
        }
    }
    (w.work)(w.number) as *mut c_void
}

/// # Safety
/// Called once by an initialized mlibc owner with live TLS, outside any native
/// mask or lock. cpu authenticates the actual fixed CPU without foreign calls.
/// All child homes must be dispatching; joins may park this owner. No unwind,
/// component termination or image withdrawal may cross these borrowed records.
/// drive/work are authenticated non-unwinding native callbacks; they may schedule
/// but must return before owner/child join retires the shared probe records.
/// expected authenticates each callback outcome through the actual pthread_join result.
pub unsafe fn run(cpu: fn() -> usize, fatal:fn()->!, drive:fn(), work:fn(usize)->usize, expected:Expected) -> Result<Report, &'static str> {
    let shared = Shared { ready:AtomicUsize::new(0),cancel:AtomicBool::new(false),
        mutex:UnsafeCell::new(Opaque([0;64])),condition:UnsafeCell::new(Opaque([0;64])),
        sequence:AtomicUsize::new(0),critical:AtomicBool::new(false),waits:AtomicUsize::new(0) };
    let records: [Worker<'_>; 4] = core::array::from_fn(|number| Worker {
        shared: &shared, cpu, work, fatal, number, home: AtomicUsize::new(usize::MAX),
        tls: AtomicUsize::new(0), identity: AtomicUsize::new(0),console:expected.console,
    });
    let mut threads = [ptr::null_mut(); 4];
    let mut started = 0;
    let mut success = true;
    // SAFETY: public ABI from the pinned mlibc headers; null default attributes,
    // writable out parameters and retained shared records, joined before return.
    unsafe {
        // The address-stable Shared allocation remains on this live parent
        // stack through every join; only C reads/writes its opaque object bytes.
        if pthread_mutex_init(shared.mutex.get(),ptr::null())!=0{return Err("pthread mutex init");}
        if pthread_cond_init(shared.condition.get(),ptr::null())!=0{
            if pthread_mutex_destroy(shared.mutex.get())!=0{fatal();}
            return Err("pthread condition init");
        }
        let owner_tls = __errno_location() as usize;
        for index in 0..4 {
            if pthread_create(&mut threads[index], ptr::null(), worker,
                (&records[index] as *const Worker<'_>).cast_mut().cast()) != 0 {
                shared.cancel.store(true, Ordering::Release);
                success = false;
                break;
            }
            started += 1;
        }
        if success && started==4 {drive();}
        for (index,thread) in threads[..started].iter().enumerate() {
            let mut result = ptr::null_mut();
            // A failed join would leave borrowed records live; returning is
            // forbidden. A broken native runtime therefore fails terminally.
            if pthread_join(*thread, &mut result) != 0 { fatal(); }
            success &= result as usize == expected.outcomes[index];
        }
        if pthread_cond_destroy(shared.condition.get())!=0 || pthread_mutex_destroy(shared.mutex.get())!=0{fatal();}
        if !success || started != 4 || cpu() != expected.owner { return Err("pthread lifecycle"); }
        let sync_rounds=shared.sequence.load(Ordering::Acquire);
        let condition_waits=shared.waits.load(Ordering::Acquire);
        if sync_rounds!=1024 || condition_waits==0 || shared.critical.load(Ordering::Acquire){return Err("pthread synchronization");}
        let report = Report {
            sync_rounds,condition_waits,
            homes: core::array::from_fn(|i| records[i].home.load(Ordering::Acquire)),
            tls: core::array::from_fn(|i| records[i].tls.load(Ordering::Acquire)),
            identities: core::array::from_fn(|i| records[i].identity.load(Ordering::Acquire)),
        };
        for i in 0..4 {
            if report.homes[i] != expected.homes[i] || report.tls[i] == 0 || report.tls[i] == owner_tls
                || report.tls[..i].contains(&report.tls[i]) || report.identities[i] == 0
                || report.identities[..i].contains(&report.identities[i]) {
                return Err("pthread affinity/TLS identity");
            }
        }
        Ok(report)
    }
}
