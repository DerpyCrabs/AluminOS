//! Nested executor quota gate on the authentic owner task (ADR0118).
use alloc::{boxed::Box, vec::Vec};
use core::{ffi::c_void, sync::atomic::{AtomicBool, Ordering}};
use aluminos_executor::{NativeServices, Runtime, Task};
struct Trace {
    events: spin::Mutex<Vec<u8>>,
    outer: AtomicBool,
    native: AtomicBool,
    destroying: AtomicBool,
    failed: AtomicBool,
}
struct Payload<B: NativeServices + 'static> {
    backend: &'static B,
    runtime: &'static Runtime<B, 4>,
    trace: &'static Trace,
    step: u8,
}
fn task<B: NativeServices + 'static>(backend: &'static B, runtime: &'static Runtime<B, 4>, trace: &'static Trace, step: u8) -> Task {
    let _mask = backend.mask();
    let capture = Box::into_raw(Box::new(Payload { backend, runtime, trace, step })).cast();
    Task { capture, run: Some(run::<B>), destroy: Some(destroy::<B>) }
}
unsafe extern "C" fn run<B: NativeServices + 'static>(pointer: *mut c_void) {
    // SAFETY: authentic exclusive test allocation, borrowed only on its owner;
    // Runtime retains it across nested dispatch until this callback returns.
    let p = unsafe { &*pointer.cast::<Payload<B>>() };
    p.runtime.assert_owner_thread();
    p.trace.events.lock().push(p.step);
    let fail = || { p.trace.failed.store(true, Ordering::Release); };
    // SAFETY: every task below is a newly allocated owner-local Payload with
    // these static nonthrowing callbacks. Rejections return the same ownership;
    // each rejected task is retried only after another capture has retired.
    unsafe {
        match p.step {
            0 => {
                p.trace.outer.store(true, Ordering::Release);
                let extra = task(p.backend, p.runtime, p.trace, 5);
                let identity = extra.capture;
                let Err(extra) = p.runtime.try_enqueue(extra) else { fail(); return; };
                if extra.capture != identity { fail(); return; }
                if p.runtime.try_enqueue_native(task(p.backend, p.runtime, p.trace, 2)).is_err() { fail(); return; }
                p.runtime.dispatch_one(); // the queued ordinary callback remains first
                p.runtime.dispatch_one(); // reserved native callback, nested below
                if !p.trace.outer.load(Ordering::Acquire) || p.trace.native.load(Ordering::Acquire) { fail(); return; }
                if p.runtime.try_enqueue(extra).is_err() { fail(); return; }
                p.runtime.dispatch_one();
                p.trace.outer.store(false, Ordering::Release);
            }
            2 => {
                if !p.trace.outer.load(Ordering::Acquire) { fail(); return; }
                p.trace.native.store(true, Ordering::Release);
                if p.runtime.try_enqueue_native(task(p.backend, p.runtime, p.trace, 3)).is_err() { fail(); return; }
                let extra = task(p.backend, p.runtime, p.trace, 4);
                let identity = extra.capture;
                let Err(extra) = p.runtime.try_enqueue_native(extra) else { fail(); return; };
                if extra.capture != identity { fail(); return; }
                p.runtime.dispatch_one();
                if p.runtime.try_enqueue_native(extra).is_err() { fail(); return; }
                p.runtime.dispatch_one();
                p.trace.native.store(false, Ordering::Release);
            }
            1 | 5 => if !p.trace.outer.load(Ordering::Acquire) || p.trace.native.load(Ordering::Acquire) { fail(); },
            3 | 4 => if !p.trace.outer.load(Ordering::Acquire) || !p.trace.native.load(Ordering::Acquire) { fail(); },
            6 | 7 => if !p.trace.outer.load(Ordering::Acquire) || !p.trace.destroying.load(Ordering::Acquire) { fail(); },
            _ => fail(),
        }
    }
}
unsafe extern "C" fn destroy<B: NativeServices + 'static>(pointer: *mut c_void) {
    // SAFETY: Runtime invokes exactly once after all callback borrows, on owner.
    let p = unsafe { Box::from_raw(pointer.cast::<Payload<B>>()) };
    p.runtime.assert_owner_thread();
    p.trace.events.lock().push(p.step + 16);
    if p.step == 2 {
        p.trace.destroying.store(true, Ordering::Release);
        // SAFETY: authentic owner-local owned captures. This destructor remains
        // counted while nested callbacks run; no mask/metadata borrow spans them.
        unsafe {
            if p.runtime.try_enqueue_native(task(p.backend, p.runtime, p.trace, 6)).is_err() { p.backend.fatal(); }
            let extra = task(p.backend, p.runtime, p.trace, 7);
            let identity = extra.capture;
            let Err(extra) = p.runtime.try_enqueue_native(extra) else { p.backend.fatal(); };
            if extra.capture != identity { p.backend.fatal(); }
            p.runtime.dispatch_one();
            if p.runtime.try_enqueue_native(extra).is_err() { p.backend.fatal(); }
            p.runtime.dispatch_one();
        }
        p.trace.destroying.store(false, Ordering::Release);
    }
    let _mask = p.backend.mask();
    drop(p);
}
pub(crate) fn exercise<B: NativeServices + 'static>(backend: &'static B) -> bool {
    let runtime = Box::leak(Box::new(Runtime::<B, 4>::with_native_capacity(backend, 2)));
    let trace = Box::leak(Box::new(Trace { events: spin::Mutex::new(Vec::with_capacity(16)),
        outer: AtomicBool::new(false), native: AtomicBool::new(false), destroying: AtomicBool::new(false), failed: AtomicBool::new(false) }));
    // SAFETY: authentic owner-local test captures and matching callbacks.
    unsafe {
        runtime.enqueue(task(backend, runtime, trace, 0));
        runtime.enqueue(task(backend, runtime, trace, 1));
    }
    runtime.dispatch_one();
    !trace.failed.load(Ordering::Acquire) && !trace.outer.load(Ordering::Acquire)
        && !trace.native.load(Ordering::Acquire) && !trace.destroying.load(Ordering::Acquire)
        && trace.events.lock().as_slice() == [0, 1, 17, 2, 3, 19, 4, 20, 18, 6, 22, 7, 23, 5, 21, 16]
}
