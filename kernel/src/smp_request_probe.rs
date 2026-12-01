//! Real cross-CPU owned request accounting; no HTTP transport is simulated.
#![forbid(unsafe_code)]
use alloc::{vec, vec::Vec};
use aluminos_http::{client::{Limits, Request}, worker::{Supervisor, Work, Destination, Key, Data, Output, Terminal, Rejection}};
use aluminos_scheduler::{Scheduler, Thread};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use crate::thread_runtime::ClockIrq;
struct State { supervisor: Supervisor, keys: [Key; 4] }
static STATE: spin::Mutex<Option<State>> = spin::Mutex::new(None);
static IN_DROP: AtomicBool = AtomicBool::new(false);
static PEERS: AtomicU64 = AtomicU64::new(0);
static FAILED_OPERATION: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);
static PASSED: AtomicBool = AtomicBool::new(false);
static DROPS: AtomicUsize = AtomicUsize::new(0);
static BUFFER: AtomicUsize = AtomicUsize::new(0);
fn work() -> Work {
    Work { destination: Destination::Resolve {
        server_name: "aluminos.test".into(), authority: b"aluminos.test".to_vec(),
        port: 443, dns_server: [10, 0, 2, 3],
    }, request: Request { method: b"GET".to_vec(), path: b"/".to_vec(), headers: Vec::new(), body: Vec::new() },
    roots: Vec::new(), limits: Limits { timeout_ms: 1000, max_polls: 100, max_body: 1024 } }
}
fn with<T>(f: impl FnOnce(&mut State) -> T) -> T { f(STATE.lock().as_mut().expect("request supervisor")) }
pub(crate) fn initialize() -> Result<(), &'static str> {
    let mut supervisor = Supervisor::new_bounded(4, 1, 64).map_err(|_| "request capacity")?;
    let mut admit = || supervisor.submit(work()).map_err(|_| "request admission");
    let keys = [admit()?, admit()?, admit()?, admit()?];
    let rejected = supervisor.submit(work()).err().ok_or("input capacity accepted")?;
    if rejected.reason != Rejection::Capacity { return Err("input capacity reason"); }
    *STATE.lock() = Some(State { supervisor, keys });
    Ok(())
}
struct OwnedRequests(Vec<Work>);
impl Drop for OwnedRequests {
    fn drop(&mut self) {
        IN_DROP.store(true, Ordering::Release);
        while PEERS.load(Ordering::Acquire) != 0b1010 { core::hint::spin_loop(); }
        DROPS.fetch_add(self.0.len(), Ordering::Release);
    }
}
pub(crate) fn exercise(cpu: usize, thread: &dyn Thread, scheduler: &Scheduler<'_, ClockIrq<'_>>) -> bool {
    let keys = with(|s| s.keys);
    if cpu == 2 {
        let first = with(|s| s.supervisor.take_work()).expect("first request");
        let second = with(|s| s.supervisor.take_work()).expect("second request");
        assert_eq!((first.key, second.key), (keys[0], keys[1]));
        let body = vec![0x5a; 16];
        BUFFER.store(body.as_ptr() as usize, Ordering::Release);
        assert!(with(|s| s.supervisor.publish(keys[0], Data::Body(body))).is_ok());
        let rejected = vec![0x6b; 16];
        let address = rejected.as_ptr() as usize;
        let rejected = with(|s| s.supervisor.publish(keys[1], Data::Body(rejected))).err().expect("output full");
        assert_eq!(rejected.reason, Rejection::OutputFull);
        match rejected.value { Data::Body(bytes) => assert_eq!(bytes.as_ptr() as usize, address), _ => panic!("body rejection type") }
        let result = crate::native_operation::run_owned(scheduler, move || {
            let _owned = OwnedRequests(vec![first.work, second.work]);
            panic!("request operation failed with accepted work");
        });
        assert!(result.is_err());
        drop(result);
        assert_eq!(DROPS.load(Ordering::Acquire), 2);
        with(|s| s.supervisor.fail());
        FAILED_OPERATION.store(true, Ordering::Release);
    } else if cpu == 1 || cpu == 3 {
        while !IN_DROP.load(Ordering::Acquire) { thread.yield_now(); }
        if cpu == 1 { assert!(with(|s| s.supervisor.cancel(keys[1]))); }
        else {
            let completed = with(|s| s.supervisor.take_work()).expect("peer work");
            assert_eq!(completed.key, keys[2]);
            drop(completed);
            assert!(with(|s| s.supervisor.worker_finished(keys[2], Terminal::Complete)));
        }
        thread.yield_now();
        PEERS.fetch_or(1 << cpu, Ordering::Release);
    } else {
        while !FAILED_OPERATION.load(Ordering::Acquire) { thread.yield_now(); }
        let passed = with(|s| {
            let supervisor = &mut s.supervisor;
            let mut terminals = [0; 4];
            let mut bodies = 0;
            let mut valid = supervisor.closed() && supervisor.pending() == 0;
            while let Some(delivery) = supervisor.take_completion() {
                let completion = delivery.completion();
                let Some(index) = keys.iter().position(|key| *key == completion.key) else { return false; };
                match &completion.output {
                    Output::Data(Data::Body(bytes)) => {
                        valid &= index == 0 && terminals[0] == 0 && bytes.as_ptr() as usize == BUFFER.load(Ordering::Acquire) && bytes.as_slice() == [0x5a; 16];
                        bodies += 1;
                    }
                    Output::Terminal(terminal) => {
                        terminals[index] += 1;
                        valid &= match index { 0|3 => *terminal == Terminal::WorkerFailed, 2 => *terminal == Terminal::Complete, _ => *terminal == Terminal::Cancelled };
                    }
                    _ => valid = false,
                }
                valid &= supervisor.complete_delivery(delivery).is_ok();
            }
            valid &= terminals == [1; 4] && bodies == 1 && supervisor.active() == 0;
            valid &= !supervisor.cancel(keys[0]);
            valid &= supervisor.submit(work()).err().is_some_and(|r| r.reason == Rejection::Closed);
            valid &= supervisor.publish(keys[0], Data::Body(Vec::new())).err().is_some_and(|r| r.reason == Rejection::Unknown);
            supervisor.shutdown(); supervisor.fail();
            valid && !supervisor.has_output()
        });
        let retained = delayed_retirement();
        PASSED.store(passed && retained, Ordering::Release);
        DONE.store(true, Ordering::Release);
    }
    while !DONE.load(Ordering::Acquire) { thread.yield_now(); }
    PASSED.load(Ordering::Acquire)
}
pub(crate) fn passed() -> bool { DONE.load(Ordering::Acquire) && PASSED.load(Ordering::Acquire) }

// Admission must account for a cancelled worker until it acknowledges release;
// data capacity must also include a completion awaiting owner delivery.
fn delayed_retirement() -> bool {
    let mut s = Supervisor::new_bounded(1, 1, 64).unwrap();
    let key = s.submit(work()).unwrap_or_else(|_| panic!("retirement admission"));
    let active = s.take_work().unwrap();
    assert!(s.publish(key, Data::Body(vec![1; 16])).is_ok());
    let held = s.take_completion().unwrap();
    let data_retained = s.publish(key, Data::Body(vec![2; 16])).err().is_some_and(|r| r.reason == Rejection::OutputFull);
    let delivered = s.complete_delivery(held).is_ok();
    drop(active);
    s.worker_finished(key, Terminal::Complete);
    let terminal = s.take_completion().unwrap();
    let delivered = delivered && s.complete_delivery(terminal).is_ok();
    let mut s = Supervisor::new_bounded(1, 1, 64).unwrap();
    let key = s.submit(work()).unwrap_or_else(|_| panic!("cancel admission"));
    let old = s.take_work().unwrap();
    assert!(s.cancel(key));
    let terminal = s.take_completion().unwrap();
    let delivered = delivered && s.complete_delivery(terminal).is_ok();
    let worker_retained = s.active() == 1 && s.cancellation() == Some(key)
        && s.submit(work()).err().is_some_and(|r| r.reason == Rejection::Capacity);
    drop(old);
    s.worker_finished(key, Terminal::Cancelled);
    let new = s.submit(work()).unwrap_or_else(|_| panic!("acknowledged capacity"));
    let stale = new != key && s.publish(key, Data::Body(Vec::new())).err().is_some_and(|r| r.reason == Rejection::Unknown);
    s.shutdown();
    let terminal = s.take_completion().unwrap();
    data_retained && worker_retained && delivered && stale && s.complete_delivery(terminal).is_ok() && s.active() == 0
}
