use aluminos_browser_runtime::{Activation, BrowserTask, NativeServices, Runtime, queue::Queue};
use std::{
    ffi::c_void,
    sync::{
        Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, ThreadId},
    time::{Duration, Instant},
};
struct Backend {
    owner: ThreadId,
    lock: Mutex<()>,
    wake: Mutex<()>,
    cv: Condvar,
    start: Instant,
    valid: AtomicBool,
    masked: AtomicBool,
}
struct Mask<'a> {
    b: &'a Backend,
    _lock: MutexGuard<'a, ()>,
}
impl Drop for Mask<'_> {
    fn drop(&mut self) {
        self.b.masked.store(false, Ordering::SeqCst);
    }
}
unsafe impl NativeServices for Backend {
    type Mask<'a> = Mask<'a>;
    fn mask(&self) -> Mask<'_> {
        let l = self.lock.lock().unwrap();
        self.masked.store(true, Ordering::SeqCst);
        Mask { b: self, _lock: l }
    }
    fn is_current_context(&self) -> bool {
        self.valid.load(Ordering::SeqCst)
    }
    fn is_owner_thread(&self) -> bool {
        thread::current().id() == self.owner
    }
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn poll(&self) {
        assert!(!self.masked.load(Ordering::SeqCst));
    }
    fn wait(&self, epoch: &AtomicU64, observed: u64, deadline: Option<u64>) {
        assert!(!self.masked.load(Ordering::SeqCst));
        let guard = self.wake.lock().unwrap();
        if epoch.load(Ordering::Acquire) != observed {
            return;
        }
        if let Some(d) = deadline {
            drop(
                self.cv
                    .wait_timeout(
                        guard,
                        Duration::from_millis(d.saturating_sub(self.now_ms())),
                    )
                    .unwrap(),
            );
        } else {
            drop(self.cv.wait(guard).unwrap());
        }
    }
    fn notify(&self) {
        let _g = self.wake.lock().unwrap();
        self.cv.notify_one();
    }
    fn fatal(&self) -> ! {
        std::process::exit(73)
    }
}
type R = Runtime<Backend, 8>;
fn runtime() -> (&'static Backend, &'static R) {
    let b = Box::leak(Box::new(Backend {
        owner: thread::current().id(),
        lock: Mutex::new(()),
        wake: Mutex::new(()),
        cv: Condvar::new(),
        start: Instant::now(),
        valid: AtomicBool::new(true),
        masked: AtomicBool::new(false),
    }));
    (b, Box::leak(Box::new(Runtime::new(b))))
}
struct Capture {
    b: &'static Backend,
    r: &'static R,
    log: &'static Mutex<Vec<u32>>,
    id: u32,
    nested: bool,
    cancel: u64,
    quit: bool,
}
unsafe extern "C" fn run(p: *mut c_void) {
    let c = unsafe { &*p.cast::<Capture>() };
    assert!(c.b.is_owner_thread());
    assert!(!c.b.masked.load(Ordering::SeqCst));
    c.log.lock().unwrap().push(c.id);
    if c.cancel != 0 {
        c.r.cancel_task(c.cancel);
    }
    if c.nested {
        unsafe {
            c.r.enqueue(task(c.b, c.r, c.log, c.id + 1, false, 0, false));
        }
        c.r.dispatch_one();
    }
    if c.quit {
        c.r.request_quit();
    }
}
unsafe extern "C" fn destroy(p: *mut c_void) {
    let c = unsafe { Box::from_raw(p.cast::<Capture>()) };
    assert!(c.b.is_owner_thread());
    assert!(!c.b.masked.load(Ordering::SeqCst));
    c.log.lock().unwrap().push(c.id + 100);
    if c.id == 20 {
        unsafe {
            c.r.enqueue(task(c.b, c.r, c.log, 21, false, 0, false));
        }
        c.r.dispatch_one();
    }
}
fn task(
    b: &'static Backend,
    r: &'static R,
    log: &'static Mutex<Vec<u32>>,
    id: u32,
    nested: bool,
    cancel: u64,
    quit: bool,
) -> BrowserTask {
    BrowserTask {
        capture: Box::into_raw(Box::new(Capture {
            b,
            r,
            log,
            id,
            nested,
            cancel,
            quit,
        }))
        .cast(),
        run: Some(run),
        destroy: Some(destroy),
    }
}
fn log() -> &'static Mutex<Vec<u32>> {
    Box::leak(Box::new(Mutex::new(Vec::new())))
}
#[test]
fn nested_and_delayed_cancel() {
    let (b, r) = runtime();
    let l = log();
    let t = unsafe { r.enqueue_after(10000, task(b, r, l, 9, false, 0, false)) };
    unsafe {
        r.enqueue(task(b, r, l, 1, true, t, false));
    }
    assert!(l.lock().unwrap().is_empty());
    r.dispatch_one(); // nested dispatch retires the cancelled timer first
    assert_eq!(*l.lock().unwrap(), vec![1, 109, 101]);
    r.cancel_task(t);
    r.dispatch_one();
    assert_eq!(*l.lock().unwrap(), vec![1, 109, 101, 2, 102]);
    let next = unsafe { r.enqueue_after(0, task(b, r, l, 3, false, 0, false)) };
    assert!(next > t);
    r.dispatch_one();
    assert_eq!(&l.lock().unwrap()[5..], &[3, 103]);
}
#[test]
fn callbacks_and_destructors_reenter_without_borrow() {
    let (b, r) = runtime();
    let l = log();
    unsafe {
        r.enqueue(task(b, r, l, 1, true, 0, false));
    }
    r.dispatch_one();
    assert_eq!(*l.lock().unwrap(), vec![1, 2, 102, 101]);
    unsafe {
        r.enqueue(task(b, r, l, 20, false, 0, false));
    }
    r.dispatch_one();
    assert_eq!(&l.lock().unwrap()[4..], &[20, 120, 21, 121]);
}
unsafe extern "C" fn recursive(p: *mut c_void) {
    let c = unsafe { &*p.cast::<Capture>() };
    let mut next = task(c.b, c.r, c.log, 0, false, 0, false);
    next.run = Some(recursive);
    unsafe {
        c.r.enqueue(next);
    }
    c.r.dispatch_one();
}
#[test]
fn producer_transfer_and_real_wait() {
    let (b, r) = runtime();
    let l = log();
    let worker = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        unsafe {
            r.enqueue(task(b, r, l, 4, false, 0, false));
        }
    });
    r.dispatch_one();
    worker.join().unwrap();
    assert_eq!(*l.lock().unwrap(), vec![4, 104]);
    let start = Instant::now();
    unsafe {
        r.enqueue_after(25, task(b, r, l, 5, false, 0, false));
    }
    r.dispatch_one();
    assert!(start.elapsed() >= Duration::from_millis(24));
}
#[test]
fn safe_queue_order_capacity_and_cancel() {
    let mut q: Queue<String, 2> = Queue::default();
    let a = q.enqueue("a".into(), 10).unwrap();
    let b = q.enqueue("b".into(), 0).unwrap();
    assert_eq!(q.enqueue("c".into(), 0).unwrap_err().1, "c");
    assert_eq!(q.take(0).unwrap().task, "b");
    q.cancel(a);
    q.cancel(a);
    let a = q.take(0).unwrap();
    assert!(!a.run);
    assert_eq!(a.task, "a");
    assert!(q.take(100).is_none());
    assert!(q.enqueue("d".into(), 0).unwrap() > b);
    q.quit();
    assert!(!q.take(0).unwrap().run);
}
#[test]
fn fatal_contract() {
    if let Ok(case) = std::env::var("BROWSER_QUEUE_CHILD") {
        let (b, r) = runtime();
        let l = log();
        match case.as_str() {
            "context" => {
                b.valid.store(false, Ordering::SeqCst);
                unsafe {
                    r.enqueue(task(b, r, l, 0, false, 0, false));
                }
            }
            "owner" => {
                thread::spawn(move || r.dispatch_one()).join().unwrap();
            }
            "full" => {
                for _ in 0..9 {
                    unsafe {
                        r.enqueue(task(b, r, l, 0, false, 0, false));
                    }
                }
            }
            "inflight" => {
                let mut t = task(b, r, l, 0, false, 0, false);
                t.run = Some(recursive);
                unsafe {
                    r.enqueue(t);
                }
                r.dispatch_one();
            }
            "overflow" => {
                unsafe {
                    r.enqueue_after(u64::MAX, task(b, r, l, 0, false, 0, false));
                }
                thread::sleep(Duration::from_millis(2));
                unsafe {
                    r.enqueue_after(u64::MAX, task(b, r, l, 0, false, 0, false));
                }
            }
            "activation" => {
                let a = Activation::new(|| std::process::exit(73));
                a.install(r);
                a.install(r);
            }
            _ => panic!(),
        }
        panic!("terminal path returned");
    }
    for case in [
        "context",
        "owner",
        "full",
        "inflight",
        "overflow",
        "activation",
    ] {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fatal_contract", "--nocapture"])
            .env("BROWSER_QUEUE_CHILD", case)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(73), "{case}");
    }
}

mod abi_exports {
    use super::Backend;
    fn early_fatal() -> ! {
        std::process::exit(73)
    }
    aluminos_browser_runtime::export_browser_runtime!(BROWSER, Backend, 8, early_fatal);
}

// Ordinary quit is a returning lifecycle operation, including at nested depth.
struct CallerScope(&'static Mutex<Vec<u32>>);
impl Drop for CallerScope {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(900);
    }
}
unsafe extern "C" fn quit_and_reenter(p: *mut c_void) {
    let c = unsafe { &*p.cast::<Capture>() };
    let _scope = CallerScope(c.log);
    c.log.lock().unwrap().push(c.id);
    c.r.request_quit();
    c.log.lock().unwrap().push(40); // reachable after quit inside callback
    c.r.dispatch_one(); // must return, but cannot retire any queued capture yet
    c.log.lock().unwrap().push(41);
    assert_eq!(*c.log.lock().unwrap(), vec![1, 40, 41]);
}
#[test]
fn quit_preserves_caller_and_destructors() {
    let (b, r) = runtime();
    let l = log();
    {
        let _scope = CallerScope(l);
        unsafe {
            r.enqueue(task(b, r, l, 2, false, 0, false));
        }
        assert!(!r.quit_requested());
        r.request_quit();
        assert!(r.quit_requested());
        l.lock().unwrap().push(40);
        assert_eq!(*l.lock().unwrap(), vec![40]); // quit itself invokes no capture
        r.dispatch_one();
        assert_eq!(*l.lock().unwrap(), vec![40, 102]);
        r.dispatch_one(); // repeated post-quit pump returns without waiting
        r.request_quit(); // irreversible, idempotent state
    }
    assert_eq!(*l.lock().unwrap(), vec![40, 102, 900]);
}
#[test]
fn nested_quit_preserves_active_stack_and_defers_retirement() {
    let (b, r) = runtime();
    let l = log();
    let mut t = task(b, r, l, 1, false, 0, false);
    t.run = Some(quit_and_reenter);
    unsafe {
        r.enqueue(t);
        r.enqueue(task(b, r, l, 2, false, 0, false));
    }
    {
        let _scope = CallerScope(l);
        r.dispatch_one();
        l.lock().unwrap().push(42); // outer pump also returns to lifecycle
    }
    assert_eq!(*l.lock().unwrap(), vec![1, 40, 41, 900, 101, 102, 42, 900]);
}
#[test]
fn quit_from_nested_callback_returns_through_both_dispatches() {
    let (b, r) = runtime();
    let l = log();
    unsafe {
        r.enqueue(task(b, r, l, 1, true, 0, false));
        r.enqueue(task(b, r, l, 2, false, 0, true));
    }
    r.dispatch_one();
    // Inner quit callback returns and is destroyed, then the outer one, then
    // the unrun task enqueued by the outer callback. No stack is abandoned.
    assert_eq!(*l.lock().unwrap(), vec![1, 2, 102, 101, 102]);
    assert!(r.quit_requested());
}
#[test]
fn shutdown_destructor_reentry_and_late_producer_are_retired() {
    let (b, r) = runtime();
    let l = log();
    unsafe {
        r.enqueue(task(b, r, l, 20, false, 0, false));
    }
    r.request_quit();
    r.dispatch_one(); // destructor enqueues 21 then reenters the stopped pump
    assert_eq!(*l.lock().unwrap(), vec![120, 121]);
    thread::spawn(move || unsafe {
        r.enqueue(task(b, r, l, 3, false, 0, false));
    })
    .join()
    .unwrap();
    assert_eq!(*l.lock().unwrap(), vec![120, 121]); // producer never destroys inline
    r.dispatch_one(); // lifecycle's final drain after producers have stopped
    assert_eq!(*l.lock().unwrap(), vec![120, 121, 103]);
}
