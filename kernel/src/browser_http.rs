//! Native HTTP worker composition; foreign captures are built only on BrowserOwner.
use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use aluminos_acpi::host::Host;
use aluminos_http::{client::Error, worker::{Supervisor, Work, Key, Delivery, Data, Output, Terminal}};
use aluminos_scheduler::{Exit, JoinHandle, Scheduler, Task, Thread, WaitToken};
use crate::{acpi_host::BootstrapHost, browser_owner::BrowserOwner, frame_owner::Frames,
    net_device::{NativeNet, FixedNet}, thread_runtime::{ClockIrq, PageStack, ProbeTls}};
pub(crate) const REQUESTS: usize = 32;
pub(crate) const DATA: usize = 128;
pub(crate) const RESERVATION: usize = REQUESTS + DATA;
pub(crate) struct Channel {
    supervisor: Arc<spin::Mutex<Supervisor>>,
    owner: spin::Mutex<Option<&'static BrowserOwner>>,
    epoch: AtomicU64,
    token: WaitToken,
    finished: AtomicBool,
}
struct Job { channel: Arc<Channel>, host: &'static BootstrapHost, net: FixedNet, config: aluminos_network::Config, stamp: u64 }
static JOB: spin::Mutex<Option<Job>> = spin::Mutex::new(None);
static LAUNCHED: AtomicBool = AtomicBool::new(false);
impl Channel {
    pub(crate) fn launch(host: &'static BootstrapHost, net: NativeNet, config: aluminos_network::Config, home: usize, stamp: u64) -> Result<Arc<Self>, ()> {
        if crate::arch::runtime::current_cpu_index() != Some(0) || LAUNCHED.swap(true, Ordering::AcqRel) { return Err(()); }
        let channel = Arc::new(Self { supervisor: Arc::new(spin::Mutex::new(Supervisor::new(REQUESTS, DATA, 8*1024*1024).map_err(|_| ())?)),
            owner: spin::Mutex::new(None), epoch: AtomicU64::new(0), token: WaitToken::new().map_err(|_| ())?, finished: AtomicBool::new(false) });
        *JOB.lock() = Some(Job { channel: channel.clone(), host, net: net.into_fixed(home).map_err(|_| ())?, config, stamp });
        crate::browser_smp::notify_home(home);
        Ok(channel)
    }
    pub(crate) fn attach(&self, owner: &'static BrowserOwner) {
        owner.assert_owner();
        assert!(self.owner.lock().replace(owner).is_none());
    }
    fn wake_worker(&self) {
        if self.epoch.fetch_add(1, Ordering::Release) == u64::MAX { crate::browser_guest::smp_fatal(); }
        crate::browser_smp::homes().current().expect("HTTP sender home").wake(&self.token, true);
    }
    fn notify_owner(&self) {
        let owner = *self.owner.lock();
        if let Some(owner) = owner { owner.notify_http(); }
    }
    fn notify_finished(&self) {
        #[cfg(feature="test-smp-browser-owner")]
        crate::browser_http_probe::terminal_publication(self.finished());
        self.notify_owner();
    }
    pub(crate) fn submit(&self, work: Work) -> Result<Key, Error> {
        let result = self.supervisor.lock().submit(work).map_err(|_| Error::Capacity);
        if result.is_ok() { self.wake_worker(); }
        result
    }
    pub(crate) fn cancel(&self, key: Key) {
        self.supervisor.lock().cancel(key);
        self.wake_worker(); self.notify_owner();
    }
    pub(crate) fn shutdown(&self) {
        self.supervisor.lock().shutdown();
        self.wake_worker(); self.notify_owner();
    }
    pub(crate) fn take(&self) -> Option<Delivery> { self.supervisor.lock().take_completion() }
    pub(crate) fn acknowledge(&self, delivery: Delivery) {
        if self.supervisor.lock().complete_delivery(delivery).is_err() { crate::browser_guest::smp_fatal(); }
        self.wake_worker();
    }
    pub(crate) fn retired(&self) -> bool { self.supervisor.lock().retired() }
    pub(crate) fn finished(&self) -> bool { self.finished.load(Ordering::Acquire) }
}
pub(crate) fn spawn(scheduler: &'static Scheduler<'static, ClockIrq<'static>>, frames: &'static Frames) -> Option<JoinHandle> {
    let job = {
        let mut pending = JOB.lock();
        if crate::arch::runtime::current_cpu_index() != Some(pending.as_ref()?.net.home()) { return None; }
        pending.take()?
    };
    let _mask = crate::virtio_device::Mask::new(job.host);
    let stack = PageStack::allocate(frames, 256).expect("HTTP stack");
    let tls = ProbeTls::allocate(frames, job.net.home()).expect("HTTP TLS");
    Some(scheduler.spawn(Box::new(stack), Box::new(tls), Task::new(move |thread| run(job, scheduler, thread))).expect("HTTP task"))
}
fn run(job: Job, scheduler: &Scheduler<'_, ClockIrq<'_>>, thread: &dyn Thread) -> Exit {
    let Job { channel, host, net, config, stamp } = job;
    let mut worker = match crate::native_http::Worker::new(scheduler, host, net, config, stamp, channel.supervisor.clone()) {
        Ok(worker) => worker,
        Err(_) => { channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(42); }
    };
    loop {
        let observed = channel.epoch.load(Ordering::Acquire);
        #[cfg(feature="test-smp-browser-owner")]
        if crate::browser_http_probe::panic_requested() { worker.probe_fail_next(); }
        let result = match worker.drive(scheduler) {
            Ok(result) => result,
            Err(_) => { drop(worker); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(42); }
        };
        if result.published != 0 { channel.notify_owner(); }
        let (closed, pending, cancelling) = {
            let supervisor = channel.supervisor.lock();
            (supervisor.closed(), supervisor.pending() != 0, supervisor.cancellation().is_some())
        };
        if closed && worker.quiescent() {
            drop(worker); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(0);
        }
        if result.published != 0 || cancelling || (pending && !result.blocked) {
            thread.yield_now(); continue;
        }
        // Existing browser networking used a finite10ms poll. Publication and
        // acknowledgments wake immediately; this deadline bounds device polling.
        let deadline = if result.blocked || worker.quiescent() { None }
            else { Some(host.now_ns().checked_add(10_000_000).expect("HTTP deadline")) };
        thread.wait(&channel.token, deadline, &mut || channel.epoch.load(Ordering::Acquire) == observed);
    }
}
struct Capture {
    owner: &'static BrowserOwner,
    channel: Arc<Channel>,
    delivery: Option<Delivery>,
    cpp: u64,
    headers: Vec<aluminos_browser_services::Header>,
}
pub(crate) fn capture(owner: &'static BrowserOwner, channel: Arc<Channel>, cpp: u64, delivery: Delivery) -> aluminos_executor::Task {
    owner.assert_owner();
    let headers = match &delivery.completion().output {
        Output::Data(Data::Headers { fields, .. }) => fields.iter().map(|h| aluminos_browser_services::Header {
            name: aluminos_browser_services::Bytes::from_slice(&h.name), value: aluminos_browser_services::Bytes::from_slice(&h.value),
        }).collect(),
        _ => Vec::new(),
    };
    aluminos_executor::Task { capture: Box::into_raw(Box::new(Capture { owner, channel, delivery: Some(delivery), cpp, headers })).cast(),
        run: Some(deliver), destroy: Some(destroy) }
}
pub(crate) fn terminal_error(terminal: &Terminal) -> u32 {
    match terminal {
        Terminal::Complete => 0, Terminal::Cancelled | Terminal::Shutdown => 6,
        Terminal::WorkerFailed => 8, Terminal::Http(error) => crate::browser_services::error(error),
    }
}
unsafe extern "C" fn deliver(pointer: *mut core::ffi::c_void) {
    // SAFETY: owner-local authentic Capture retained by the reserved executor
    // slot across this callback, including nested dispatch; no mutable borrow.
    let capture = unsafe { &*pointer.cast::<Capture>() };
    capture.owner.assert_owner();
    let callbacks = capture.owner.callbacks();
    crate::browser_guest::native_response_diagnostic(capture.cpp, &capture.delivery.as_ref().expect("HTTP lease").completion().output);
    // SAFETY: admitted synchronous nonthrowing callbacks borrow the retained
    // native buffers/descriptors only for this call; no lock or IRQ mask spans it.
    unsafe {
        match &capture.delivery.as_ref().expect("HTTP lease").completion().output {
            Output::Data(Data::Headers { status, .. }) => (callbacks.headers)(capture.cpp, u32::from(*status), capture.headers.as_ptr(), capture.headers.len()),
            Output::Data(Data::Body(bytes)) => (callbacks.chunk)(capture.cpp, aluminos_browser_services::Bytes::from_slice(bytes)),
            Output::Terminal(terminal) => (callbacks.finish)(capture.cpp, terminal_error(terminal)),
        }
    }
}
unsafe extern "C" fn destroy(pointer: *mut core::ffi::c_void) {
    // SAFETY: matching exactly-once owner destructor after callback return.
    let mut capture = unsafe { Box::from_raw(pointer.cast::<Capture>()) };
    capture.owner.assert_owner();
    let channel = capture.channel.clone();
    let delivery = capture.delivery.take().expect("HTTP lease retirement");
    drop(capture); // release descriptors/capture before lease acknowledgment
    channel.acknowledge(delivery); // final non-reentrant action, no foreign calls
}
