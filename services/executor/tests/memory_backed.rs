//! Real executor ownership/admission with fallible host allocator-backed metadata.
use aluminos_executor::{NativeServices, Runtime, Task};
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell,ffi::c_void,
    sync::{atomic::{AtomicU64,AtomicUsize,Ordering},Condvar,Mutex},
    thread::{self,ThreadId},time::{Duration,Instant}};

thread_local! {
    static MASKED:Cell<bool>=const {Cell::new(false)};
    static FAIL_NEXT:Cell<bool>=const {Cell::new(false)};
}
struct Allocator;
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self,layout:Layout)->*mut u8 {
        if FAIL_NEXT.try_with(|flag|flag.replace(false)).unwrap_or(false) {return std::ptr::null_mut();}
        unsafe {System.alloc(layout)}
    }
    unsafe fn dealloc(&self,pointer:*mut u8,layout:Layout) {unsafe {System.dealloc(pointer,layout)}}
}
#[global_allocator] static ALLOCATOR:Allocator=Allocator;
struct Backend {owner:ThreadId,start:Instant,wake:Mutex<()>,cv:Condvar,notifications:AtomicUsize}
struct Mask;
impl Drop for Mask {fn drop(&mut self){assert!(MASKED.replace(false));}}
unsafe impl NativeServices for Backend {
    type Mask<'a>=Mask;
    fn mask(&self)->Mask {assert!(!MASKED.replace(true));Mask}
    fn is_current_context(&self)->bool {true}
    fn is_owner_thread(&self)->bool {thread::current().id()==self.owner}
    fn now_ms(&self)->u64 {self.start.elapsed().as_millis() as u64}
    fn poll(&self){assert!(!MASKED.get());}
    fn wait(&self,epoch:&AtomicU64,observed:u64,deadline:Option<u64>) {
        assert!(!MASKED.get());let guard=self.wake.lock().unwrap();
        if epoch.load(Ordering::Acquire)!=observed{return;}
        if let Some(due)=deadline {
            drop(self.cv.wait_timeout(guard,Duration::from_millis(due.saturating_sub(self.now_ms()))).unwrap());
        } else {drop(self.cv.wait(guard).unwrap());}
    }
    fn notify(&self){let _guard=self.wake.lock().unwrap();self.notifications.fetch_add(1,Ordering::Relaxed);self.cv.notify_one();}
    fn fatal(&self)->! {std::process::exit(73)}
}
type Executor=Runtime<Backend,8>;
fn runtime(reserve:usize,fixed:bool)->(&'static Backend,&'static Executor) {
    let backend=Box::leak(Box::new(Backend {owner:thread::current().id(),start:Instant::now(),
        wake:Mutex::new(()),cv:Condvar::new(),notifications:AtomicUsize::new(0)}));
    let runtime=if fixed {Executor::with_native_capacity(backend,reserve)}
        else {Executor::with_memory_backed_foreign_capacity(backend,reserve)};
    (backend,Box::leak(Box::new(runtime)))
}
struct Capture {run:Option<Box<dyn FnOnce()+Send>>,destroy:Option<Box<dyn FnOnce()+Send>>}
unsafe extern "C" fn run(pointer:*mut c_void) {
    assert!(!MASKED.get());let capture=unsafe {&mut *pointer.cast::<Capture>()};
    capture.run.take().unwrap()();
}
unsafe extern "C" fn destroy(pointer:*mut c_void) {
    assert!(!MASKED.get());let mut capture=unsafe {Box::from_raw(pointer.cast::<Capture>())};
    capture.destroy.take().unwrap()();
}
fn task(run_callback:impl FnOnce()+Send+'static,destroy_callback:impl FnOnce()+Send+'static)->Task {
    Task {capture:Box::into_raw(Box::new(Capture {run:Some(Box::new(run_callback)),
        destroy:Some(Box::new(destroy_callback))})).cast(),run:Some(run),destroy:Some(destroy)}
}
fn logged(log:&'static Mutex<Vec<u32>>,id:u32)->Task {
    task(move||log.lock().unwrap().push(id),move||log.lock().unwrap().push(id+10000))
}

#[test]
fn cancelled_churn_and_more_than_1024_live_timers_retire_once_in_order() {
    const CONTROL:&str="EXECUTOR_FIXED_TIMER_CONTROL";
    let fixed=std::env::var_os(CONTROL).is_some();
    if !fixed {
        let status=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","cancelled_churn_and_more_than_1024_live_timers_retire_once_in_order"])
            .env(CONTROL,"1").status().unwrap();
        assert_eq!(status.code(),Some(73),"original fixed admission must reproduce the fatal");
    }
    let (_,runtime)=runtime(0,fixed);let log:&'static Mutex<Vec<u32>>=Box::leak(Box::new(Mutex::new(Vec::new())));
    let mut previous=0;
    // SAFETY: exclusively boxed Send captures and authentic static callbacks;
    // this actual executor owns each successful transfer until owner retirement.
    unsafe {
        for id in 0..1025 {
            let token=runtime.enqueue_after(60000,logged(log,id));assert!(token>previous);previous=token;
            runtime.cancel_task(token);runtime.cancel_task(token);
        }
        for id in 2000..3025 {
            let token=runtime.enqueue_after(0,logged(log,id));assert!(token>previous);previous=token;
        }
    }
    assert!(log.lock().unwrap().is_empty(),"adoption/cancellation invokes no foreign code inline");
    for _ in 0..2050 {runtime.dispatch_one();}
    let expected:Vec<_>=(0..1025).map(|id|id+10000)
        .chain((2000..3025).flat_map(|id|[id,id+10000])).collect();
    assert_eq!(*log.lock().unwrap(),expected);
    runtime.request_quit();runtime.dispatch_one();assert!(runtime.retired_after_quit());
}

#[test]
fn spillover_preserves_native_reservation_during_run_destroy_and_reentry() {
    let (_,runtime)=runtime(1,false);let log:&'static Mutex<Vec<u32>>=Box::leak(Box::new(Mutex::new(Vec::new())));
    // SAFETY: each task is an exclusive boxed Send capture with these static
    // callbacks; rejected native captures remain owned here for explicit disposal.
    unsafe {
        for id in 100..140 {runtime.enqueue_after(60000,logged(log,id));}
        let native=task(move|| {
            let rejected=logged(log,3);let pointer=rejected.capture;
            let rejected=runtime.try_enqueue_native(rejected).err().expect("active native quota stays held");
            assert_eq!(rejected.capture,pointer);(rejected.destroy.unwrap())(rejected.capture);
            runtime.enqueue(logged(log,4));runtime.dispatch_one();
        },move|| {
            let rejected=runtime.try_enqueue_native(logged(log,5)).err().expect("native destructor retains quota");
            (rejected.destroy.unwrap())(rejected.capture);
            runtime.enqueue(logged(log,6));runtime.dispatch_one();
        });
        assert!(runtime.try_enqueue_native(native).is_ok());
    }
    runtime.dispatch_one();
    assert_eq!(*log.lock().unwrap(),vec![10003,4,10004,10005,6,10006]);
    // Retirement releases the genuine reservation for another native capture.
    assert!(unsafe {runtime.try_enqueue_native(logged(log,7))}.is_ok());
    runtime.dispatch_one();
    assert_eq!(&log.lock().unwrap()[6..],&[7,10007]);
    runtime.request_quit();runtime.dispatch_one();assert!(runtime.retired_after_quit());
    assert_eq!(log.lock().unwrap().len(),48,"quit destroys all forty unrun foreign captures once");
}

#[test]
fn actual_metadata_oom_returns_capture_without_publication_or_native_allocation() {
    let (backend,runtime)=runtime(1,false);let log:&'static Mutex<Vec<u32>>=Box::leak(Box::new(Mutex::new(Vec::new())));
    unsafe {for id in 0..7 {runtime.enqueue(logged(log,id));}}
    let rejected=logged(log,8);let pointer=rejected.capture;
    let notifications=backend.notifications.load(Ordering::Relaxed);
    FAIL_NEXT.set(true);
    let rejected=unsafe {runtime.try_enqueue(rejected)}.err().expect("real allocator failure");
    assert!(!FAIL_NEXT.get(),"fallible spillover reached the actual allocator");
    assert_eq!(rejected.capture,pointer);assert!(log.lock().unwrap().is_empty());
    assert_eq!(backend.notifications.load(Ordering::Relaxed),notifications);
    let native=logged(log,9);
    FAIL_NEXT.set(true);
    let native=unsafe {runtime.try_enqueue_native(native)};
    let did_not_allocate=FAIL_NEXT.replace(false);
    assert!(did_not_allocate&&native.is_ok(),"native preallocated reservation survives foreign OOM");
    assert!(unsafe {runtime.try_enqueue(rejected)}.is_ok());
    for _ in 0..9 {runtime.dispatch_one();}
    let expected:Vec<_>=(0..7).chain([9,8]).flat_map(|id|[id,id+10000]).collect();
    assert_eq!(*log.lock().unwrap(),expected);
    runtime.request_quit();runtime.dispatch_one();assert!(runtime.retired_after_quit());
}

#[test]
fn concurrent_send_producers_spill_without_losing_owner_fifo_or_retirement() {
    let (_,runtime)=runtime(0,false);let log:&'static Mutex<Vec<u32>>=Box::leak(Box::new(Mutex::new(Vec::new())));
    let producers:Vec<_>=(0..4).map(|producer|thread::spawn(move|| {
        for index in 0..512 {
            // SAFETY: Capture's closure storage is Send and all shared fields
            // are genuine Sync owners. Only the fixed owner invokes callbacks.
            unsafe {runtime.enqueue(logged(log,producer*512+index));}
        }
    })).collect();
    for producer in producers {producer.join().unwrap();}
    assert!(log.lock().unwrap().is_empty());
    for _ in 0..2048 {runtime.dispatch_one();}
    let entries=log.lock().unwrap();let mut next=[0;4];
    for pair in entries.chunks_exact(2) {
        let id=pair[0] as usize;let producer=id/512;
        assert!(producer<4);assert_eq!(id%512,next[producer]);next[producer]+=1;
        assert_eq!(pair[1],pair[0]+10000);
    }
    assert_eq!(next,[512;4]);assert_eq!(entries.len(),4096);drop(entries);
    runtime.request_quit();runtime.dispatch_one();assert!(runtime.retired_after_quit());
}
