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
    supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>,
    owner: crate::local_lock::LocalLock<Option<&'static BrowserOwner>>,
    epoch: AtomicU64,
    token: WaitToken,
    finished: AtomicBool,
    irq: Option<crate::arch::smp::ServiceIrq>,
    pending: spin::Mutex<Option<Pending>>,
    #[cfg(feature="test-worker-panic")] remote_notified:AtomicBool,
}
struct Pending { host: &'static BootstrapHost, net: Option<FixedNet>, home: usize, config: aluminos_network::Config }
struct Job {channel:Arc<Channel>,pending:Pending}
static JOB: spin::Mutex<Option<Job>> = spin::Mutex::new(None);
static LAUNCHED: AtomicBool = AtomicBool::new(false);
impl Channel {
    /// Prepare the channel before BrowserOwner construction. Publish its worker
    /// job only after device-owner registration, via start().
    pub(crate) fn launch(host: &'static BootstrapHost, net: Option<NativeNet>, config: aluminos_network::Config, home: usize) -> Result<Arc<Self>, ()> {
        if crate::arch::runtime::current_cpu_index() != Some(0) || LAUNCHED.swap(true, Ordering::AcqRel) { return Err(()); }
        let channel = Arc::new(Self { supervisor: Arc::new(crate::local_lock::LocalLock::new(Supervisor::new(REQUESTS, DATA, 8*1024*1024).map_err(|_| ())?)),
            owner: crate::local_lock::LocalLock::new(None), epoch: AtomicU64::new(0), token: WaitToken::new().map_err(|_| ())?, finished: AtomicBool::new(false), irq: net.as_ref().and_then(NativeNet::irq), pending:spin::Mutex::new(None), #[cfg(feature="test-worker-panic")] remote_notified:AtomicBool::new(false) });
        *channel.pending.lock()=Some(Pending{host,net:net.map(|n|n.into_fixed(home)).transpose().map_err(|_|())?,home,config});
        Ok(channel)
    }
    pub(crate) fn start(self:&Arc<Self>)->Result<(),()> {
        if crate::arch::runtime::current_cpu_index()!=Some(0){return Err(());}
        let pending=self.pending.lock().take().ok_or(())?;let home=pending.home;
        {let mut job=JOB.lock();if job.is_some(){return Err(());}*job=Some(Job{channel:self.clone(),pending});}
        crate::application_runtime::record(format_args!("HTTP worker job published home={home}"));
        crate::browser_smp::notify_home(home);Ok(())
    }
    pub(crate) fn attach(&self, owner: &'static BrowserOwner) {
        owner.assert_owner();
        assert!(self.owner.with(|slot|slot.replace(owner)).is_none());
    }
    fn wake_worker(&self) {
        if self.epoch.fetch_add(1, Ordering::Release) == u64::MAX { crate::browser_guest::smp_fatal(); }
        crate::browser_smp::homes().current().expect("HTTP sender home").wake(&self.token, true);
    }
    fn notify_owner(&self) {
        let owner = self.owner.with(|slot|*slot);
        if let Some(owner) = owner {
            owner.notify_http();
            #[cfg(feature="test-worker-panic")]
            if let Some(cpu)=crate::arch::runtime::current_cpu_index().filter(|cpu|*cpu!=0){
                if !self.remote_notified.swap(true,Ordering::AcqRel){
                    crate::browser_guest::probe_response_console_hold();
                    crate::browser_guest::smp_log(format_args!("AluminOS: SMP-EXECUTOR NOTIFY source={cpu} owner=0 after-publication=true wake=ipi"));
                }
            }
        }
    }
    fn notify_finished(&self) {
        #[cfg(feature="test-smp-browser-owner")]
        crate::browser_http_probe::terminal_publication(self.finished());
        self.notify_owner();
    }
    pub(crate) fn submit(&self, work: Work) -> Result<Key, Error> {
        let result = self.supervisor.with(|state| state.submit(work)).map_err(|_| Error::Capacity);
        if result.is_ok() { self.wake_worker(); }
        result
    }
    pub(crate) fn submit_streamed(&self, work: Work) -> Result<Key, Error> {
        let result = self.supervisor.with(|state| state.submit_streamed(work)).map_err(|_| Error::Capacity);
        if result.is_ok() { self.wake_worker(); }
        result
    }
    pub(crate) fn pause_response(&self, key: Key, paused: bool) -> bool {
        let changed = self.supervisor.with(|state| state.pause_response(key, paused));
        if changed { self.wake_worker(); }
        changed
    }
    pub(crate) fn cancel(&self, key: Key) {
        self.supervisor.with(|state| state.cancel(key));
        self.wake_worker(); self.notify_owner();
    }
    pub(crate) fn shutdown(&self) {
        self.supervisor.with(|state| state.shutdown());
        self.wake_worker(); self.notify_owner();
    }
    pub(crate) fn take(&self) -> Option<Delivery> { self.supervisor.with(|state| state.take_completion()) }
    pub(crate) fn acknowledge(&self, delivery: Delivery) {
        if self.supervisor.with(|state| state.complete_delivery(delivery)).is_err() { crate::browser_guest::smp_fatal(); }
        self.wake_worker();
    }
    pub(crate) fn retired(&self) -> bool { self.supervisor.with(|state| state.retired()) }
    #[cfg(feature="test-smp-http-stress")]
    pub(crate) fn probe_retirement(&self) -> (usize, usize, bool, bool) {
        self.supervisor.with(|supervisor|
            (supervisor.active(), supervisor.pending(), supervisor.cancellation().is_some(), supervisor.retired()))
    }
    pub(crate) fn finished(&self) -> bool { self.finished.load(Ordering::Acquire) }
    pub(crate) fn irq_observation(&self) -> Option<aluminos_platform::IrqObservation> { self.irq.map(|i| i.observe()) }
    pub(crate) fn irq_wake(&self) { if !self.finished() { self.wake_worker(); } }
    pub(crate) fn irq_counts(&self) -> Option<(usize, u64, u64)> { self.irq.map(|i| (i.home(), i.count(), i.delivered())) }
}
pub(crate) fn spawn(scheduler: &'static Scheduler<'static, ClockIrq<'static>>, frames: &'static Frames) -> Option<(JoinHandle, Arc<Channel>)> {
    let job = {
        let mut pending = JOB.lock();
        if crate::arch::runtime::current_cpu_index() != Some(pending.as_ref()?.pending.home) { return None; }
        pending.take()?
    };
    let _mask = crate::virtio_device::Mask::new(job.pending.host);
    let stack = PageStack::allocate(frames, 256).expect("HTTP stack");
    let tls = ProbeTls::allocate(frames, job.pending.home).expect("HTTP TLS");
    let channel = job.channel.clone();
    Some((scheduler.spawn(Box::new(stack), Box::new(tls), Task::new(move |thread| run(job, scheduler, thread))).expect("HTTP task"), channel))
}
fn offline(channel: &Arc<Channel>, thread: &dyn Thread, home:usize) -> Result<crate::native_http::Net,Exit> {
    #[cfg(feature="test-browser-shell")]
    crate::wifi_network::subscribe(channel);
    loop {
        let observed = channel.epoch.load(Ordering::Acquire);
        #[cfg(feature="test-browser-shell")]
        if let Some((device,network)) = crate::wifi_network::claim() { return Ok(crate::native_http::Net::Wifi { device, home,network }); }
        let (closed, published) = channel.supervisor.with(|supervisor| {
            let mut published = false;
            while let Some(request) = supervisor.take_work() {
                published |= supervisor.worker_finished(request.key, Terminal::Http(Error::InvalidRoute));
            }
            (supervisor.closed(), published)
        });
        if published { channel.notify_owner(); }
        if closed {
            channel.finished.store(true, Ordering::Release);
            channel.notify_finished();
            return Err(Exit(0));
        }
        thread.wait(&channel.token, None, &mut || channel.epoch.load(Ordering::Acquire) == observed);
    }
}

fn run(job: Job, scheduler: &Scheduler<'_, ClockIrq<'_>>, thread: &dyn Thread) -> Exit {
    let Job {channel,pending:Pending{host,net,home,config}}=job;
    #[cfg(all(feature="test-input",feature="native-smp"))]
    let net = if crate::usb_network::requested() {
        let device = crate::usb_network::attach_worker(channel.clone())
            .and_then(|_| crate::usb_network::await_device(host));
        match device {
            Ok(device) => {
                crate::application_runtime::record(format_args!("HTTP network transport=usb home={home}"));
                Some(crate::native_http::Net::Usb { device, home })
            }
            Err(_) => net.map(Into::into),
        }
    } else { net.map(Into::into) };
    #[cfg(not(all(feature="test-input",feature="native-smp")))]
    let net = net.map(Into::into);
    let net = match net {
        Some(net) => net,
        None => match offline(&channel, thread, home) { Ok(net) => net, Err(exit) => return exit },
    };
    let unix_time = |now| crate::application_runtime::services()?.clock.read(now).map(|(seconds, _)| seconds);
    let mut worker = match crate::native_http::Worker::new(scheduler, host, net, config, unix_time, channel.supervisor.clone()) {
        Ok(worker) => worker,
        Err(_) => { channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(42); }
    };
    #[cfg(feature="test-browser-shell")]
    crate::wifi_network::subscribe(&channel);
    let mut ready_polls = 0u8;
    loop {
        let observed = channel.epoch.load(Ordering::Acquire);
        let irq_observed = channel.irq_observation();
        #[cfg(feature="test-smp-browser-owner")]
        if crate::browser_http_probe::panic_requested() { worker.probe_fail_next(); }
        let result = match worker.drive(scheduler) {
            Ok(result) => result,
            Err(_) => { drop(worker); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(42); }
        };
        if result.published != 0 { channel.notify_owner(); }
        let (closed, pending, cancelling) = channel.supervisor.with(|supervisor|
            (supervisor.closed(), supervisor.pending() != 0, supervisor.cancellation().is_some()));
        if closed && worker.quiescent() {
            drop(worker); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(0);
        }
        if result.published != 0 || cancelling || (pending && !result.blocked) {
            ready_polls = 0;
            thread.yield_now(); continue;
        }
        let now = host.now_ns();
        let due = worker.poll_at().and_then(|ms| ms.checked_mul(1_000_000));
        // Drain ready stack/TLS work with a yield between bounded operations.
        // Eight immediate polls cap a persistent Busy/immediate-deadline loop;
        // external ingress still has the existing finite 10ms fallback.
        if !result.blocked && !worker.quiescent() && due.is_some_and(|at| at <= now)
            && ready_polls < 8 {
            ready_polls += 1;
            thread.yield_now(); continue;
        }
        ready_polls = 0;
        let background = worker.background_network_active();
        let deadline = if result.blocked || worker.quiescent() { due.filter(|_| background) }
            else {
                let cap = now.checked_add(10_000_000).expect("HTTP deadline");
                Some(due.filter(|at| *at > now).map_or(cap, |at| at.min(cap)))
            };
        match worker.prepare_wait(background || (!result.blocked && !worker.quiescent())) {
            Ok(true) => { thread.yield_now(); continue; }
            Ok(false) => (),
            Err(_) => { drop(worker); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(42); }
        }
        thread.wait(&channel.token, deadline, &mut || channel.epoch.load(Ordering::Acquire) == observed
            && irq_observed.is_none_or(|irq| irq.is_current()));
    }
}
struct Capture {
    owner: &'static BrowserOwner,
    channel: Arc<Channel>,
    delivery: Option<Delivery>,
    cpp: u64,
    total: u64,
    headers: Vec<aluminos_browser_services::Header>,
}
pub(crate) fn capture(owner: &'static BrowserOwner, channel: Arc<Channel>, cpp: u64, total: u64, delivery: Delivery) -> aluminos_executor::Task {
    owner.assert_owner();
    let headers = match &delivery.completion().output {
        Output::Data(Data::Headers { fields, .. }) => fields.iter().map(|h| aluminos_browser_services::Header {
            name: aluminos_browser_services::Bytes::from_slice(&h.name), value: aluminos_browser_services::Bytes::from_slice(&h.value),
        }).collect(),
        _ => Vec::new(),
    };
    aluminos_executor::Task { capture: Box::into_raw(Box::new(Capture { owner, channel, delivery: Some(delivery), cpp, total, headers })).cast(),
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
    crate::browser_guest::native_response_diagnostic(capture.cpp, capture.total, &capture.delivery.as_ref().expect("HTTP lease").completion().output);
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

#[cfg(all(feature="test-input",feature="native-smp"))]
impl crate::usb_storage::RequestWake for Channel{fn request(&self){self.irq_wake();}}
