//! Native HTTP worker composition; system network and application requests.
use alloc::{
    boxed::Box,
    collections::BTreeMap,
    string::String,
    sync::Arc,
    vec::Vec,
};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use aluminos_acpi::host::Host;
use aluminos_http::{client::Error, worker::{Supervisor, Work, Key, Data, Output, Terminal}};
use aluminos_scheduler::{Exit, JoinHandle, Scheduler, Task, Thread, WaitToken};
use crate::{acpi_host::BootstrapHost, browser_owner::BrowserOwner, frame_owner::Frames,
    net_device::{NativeNet, FixedNet}, thread_runtime::{ClockIrq, PageStack, ProbeTls}};
pub(crate) const REQUESTS: usize = 32;
pub(crate) const DATA: usize = 128;
pub(crate) const RESERVATION: usize = REQUESTS + DATA;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KernelHttpError {
    CannotConnect,
    NameNotResolved,
    Timeout,
    SecureFailure,
    InvalidUrl,
    InvalidServerResponse,
}

#[derive(Default)]
pub(crate) struct KernelHttpResponse {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
    pub(crate) done: bool,
    pub(crate) error: Option<KernelHttpError>,
    abandoned: bool,
}

struct KernelMailbox {
    requests: BTreeMap<u64, KernelHttpResponse>,
}

pub(crate) struct Channel {
    kernel_http: crate::local_lock::LocalLock<KernelMailbox>,
    supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>,
    owner: crate::local_lock::LocalLock<Option<&'static BrowserOwner>>,
    epoch: AtomicU64,
    token: WaitToken,
    finished: AtomicBool,
    irq: Option<crate::arch::smp::ServiceIrq>,
    pending: crate::local_lock::LocalLock<Option<Pending>>,
}
struct Pending { host: &'static BootstrapHost, net: Option<FixedNet>, home: usize, config: aluminos_network::Config }
struct Job {channel:Arc<Channel>,pending:Pending}
static JOB: crate::local_lock::LocalLock<Option<Job>> = crate::local_lock::LocalLock::new(None);
static JOB_HOME: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);
static LAUNCHED: AtomicBool = AtomicBool::new(false);
static ACTIVE_DNS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static GLOBAL_CHANNEL: crate::local_lock::LocalLock<Option<Arc<Channel>>> = crate::local_lock::LocalLock::new(None);

pub(crate) fn global() -> Option<Arc<Channel>> {
    GLOBAL_CHANNEL.with(|slot| slot.clone())
}

pub(crate) fn publish_dns_server(dns: Option<[u8; 4]>) {
    ACTIVE_DNS.store(dns.map_or(0, u32::from_be_bytes), Ordering::Release);
}

pub(crate) fn active_dns_server() -> [u8; 4] {
    let packed = ACTIVE_DNS.load(Ordering::Acquire);
    if packed != 0 {
        packed.to_be_bytes()
    } else {
        [10, 0, 2, 3]
    }
}

fn map_terminal_error(terminal: &Terminal) -> Option<KernelHttpError> {
    match terminal {
        Terminal::Complete => None,
        Terminal::Cancelled | Terminal::Shutdown | Terminal::WorkerFailed => Some(KernelHttpError::CannotConnect),
        Terminal::Http(error) => Some(match error {
            Error::Timeout => KernelHttpError::Timeout,
            Error::Tls(_) => KernelHttpError::SecureFailure,
            Error::Http(_) => KernelHttpError::InvalidServerResponse,
            Error::InvalidRoute => KernelHttpError::InvalidUrl,
            Error::Network(
                aluminos_network::Error::InvalidName
                | aluminos_network::Error::DnsFailed
                | aluminos_network::Error::DnsTimeout,
            ) => KernelHttpError::NameNotResolved,
            _ => KernelHttpError::CannotConnect,
        }),
    }
}

impl Channel {
    /// Prepare the channel before BrowserOwner construction. Publish its worker
    /// job only after device-owner registration, via start().
    pub(crate) fn launch(host: &'static BootstrapHost, net: Option<NativeNet>, config: aluminos_network::Config, home: usize) -> Result<Arc<Self>, ()> {
        if crate::arch::runtime::current_cpu_index() != Some(0) || LAUNCHED.swap(true, Ordering::AcqRel) { return Err(()); }
        let channel = Arc::new(Self {
            kernel_http: crate::local_lock::LocalLock::new(KernelMailbox { requests: BTreeMap::new() }),
            supervisor: Arc::new(crate::local_lock::LocalLock::new(Supervisor::new(REQUESTS, DATA, 8*1024*1024).map_err(|_| ())?)),
            owner: crate::local_lock::LocalLock::new(None), epoch: AtomicU64::new(0), token: WaitToken::new().map_err(|_| ())?, finished: AtomicBool::new(false), irq: net.as_ref().and_then(NativeNet::irq), pending:crate::local_lock::LocalLock::new(None)
        });
        let pending = Pending{host,net:net.map(|n|n.into_fixed(home)).transpose().map_err(|_|())?,home,config};
        channel.pending.with(|slot| *slot = Some(pending));
        GLOBAL_CHANNEL.with(|slot| *slot = Some(channel.clone()));
        Ok(channel)
    }
    pub(crate) fn start(self:&Arc<Self>)->Result<(),()> {
        if crate::arch::runtime::current_cpu_index()!=Some(0){return Err(());}
        let pending=self.pending.with(Option::take).ok_or(())?;let home=pending.home;
        JOB.with(|job| {
            if job.is_some() { return Err(()); }
            *job = Some(Job { channel: self.clone(), pending });
            JOB_HOME.store(home, Ordering::Release);
            Ok(())
        })?;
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
        }
    }
    pub(crate) fn cancel(&self, key: Key) {
        self.supervisor.with(|state| state.cancel(key));
        self.wake_worker(); self.notify_owner();
    }
    fn record_kernel_completion(entry: &mut KernelHttpResponse, output: &Output) {
        match output {
            Output::Data(Data::Headers { status, fields }) => {
                entry.status = *status;
                entry.headers.clear();
                for h in fields {
                    entry.headers.push((
                        String::from_utf8_lossy(&h.name).into_owned(),
                        String::from_utf8_lossy(&h.value).into_owned(),
                    ));
                }
            }
            Output::Data(Data::Body(bytes)) => {
                if !entry.abandoned {
                    entry.body.extend_from_slice(bytes);
                }
            }
            Output::Data(Data::Destination(_)) => {}
            Output::Terminal(terminal) => {
                entry.error = map_terminal_error(terminal);
                entry.done = true;
            }
        }
    }
    pub(crate) fn submit_kernel(&self, work: Work) -> Result<Key, Error> {
        let result = self.kernel_http.with(|mailbox| {
            let key = self
                .supervisor
                .with(|state| state.submit(work))
                .map_err(|_| Error::Capacity)?;
            mailbox.requests.insert(key.get(), KernelHttpResponse::default());
            Ok(key)
        });
        if result.is_ok() {
            self.wake_worker();
        }
        result
    }
    pub(crate) fn poll_kernel(&self, key: Key) -> Option<KernelHttpResponse> {
        self.drain();
        self.kernel_http.with(|mailbox| {
            if mailbox.requests.get(&key.get()).is_some_and(|e| e.done) {
                mailbox.requests.remove(&key.get())
            } else {
                None
            }
        })
    }

    pub(crate) fn drain(&self) {
        let mut progress = false;
        self.kernel_http.with(|mailbox| {
            while let Some(delivery) = self.supervisor.with(|state| state.take_completion()) {
                let key = delivery.completion().key.get();
                if let Some(entry) = mailbox.requests.get_mut(&key) {
                    Self::record_kernel_completion(entry, &delivery.completion().output);
                    if entry.done && entry.abandoned { mailbox.requests.remove(&key); }
                }
                if self.supervisor.with(|state| state.complete_delivery(delivery)).is_err() {
                    crate::browser_guest::smp_fatal();
                }
                progress = true;
            }
        });
        if progress { self.wake_worker(); }
    }
    pub(crate) fn abandon_kernel(&self, key: Key) {
        let needs_cancel = self.kernel_http.with(|mailbox| {
            if let Some(entry) = mailbox.requests.get_mut(&key.get()) {
                if entry.done {
                    mailbox.requests.remove(&key.get());
                    false
                } else {
                    entry.abandoned = true;
                    entry.body.clear();
                    true
                }
            } else {
                false
            }
        });
        if needs_cancel {
            self.cancel(key);
        }
    }
    pub(crate) fn shutdown(&self) {
        self.supervisor.with(|state| state.shutdown());
        self.wake_worker(); self.notify_owner();
    }
    pub(crate) fn retired(&self) -> bool {
        self.supervisor.with(|state| state.retired())
    }
    pub(crate) fn finished(&self) -> bool { self.finished.load(Ordering::Acquire) }
    pub(crate) fn irq_observation(&self) -> Option<aluminos_platform::IrqObservation> { self.irq.map(|i| i.observe()) }
    pub(crate) fn irq_wake(&self) { if !self.finished() { self.wake_worker(); } }
    pub(crate) fn irq_counts(&self) -> Option<(usize, u64, u64)> { self.irq.map(|i| (i.home(), i.count(), i.delivered())) }
}
pub(crate) fn spawn(scheduler: &'static Scheduler<'static, ClockIrq<'static>>, frames: &'static Frames) -> Option<(JoinHandle, Arc<Channel>)> {
    let target = JOB_HOME.load(Ordering::Acquire);
    if target == usize::MAX || crate::arch::runtime::current_cpu_index() != Some(target) {
        return None;
    }
    let job = JOB.with(|pending| {
        if crate::arch::runtime::current_cpu_index() != Some(pending.as_ref()?.pending.home) { return None; }
        JOB_HOME.store(usize::MAX, Ordering::Release);
        pending.take()
    })?;
    let _mask = crate::virtio_device::Mask::new(job.pending.host);
    let stack = PageStack::allocate(frames, 256).expect("HTTP stack");
    let tls = ProbeTls::allocate(frames, job.pending.home).expect("HTTP TLS");
    let channel = job.channel.clone();
    Some((scheduler.spawn(Box::new(stack), Box::new(tls), Task::new(move |thread| run(job, scheduler, thread))).expect("HTTP task"), channel))
}
fn offline(channel: &Arc<Channel>, thread: &dyn Thread, home:usize) -> Result<crate::native_http::Net,Exit> {
    crate::wifi_network::subscribe(channel);
    loop {
        let observed = channel.epoch.load(Ordering::Acquire);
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
            channel.notify_owner();
            return Err(Exit(0));
        }
        thread.wait(&channel.token, None, &mut || channel.epoch.load(Ordering::Acquire) == observed);
    }
}

fn run(job: Job, scheduler: &Scheduler<'_, ClockIrq<'_>>, thread: &dyn Thread) -> Exit {
    let Job {channel,pending:Pending{host,net,home,config}}=job;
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
    let net = match net {
        Some(net) => net,
        None => match offline(&channel, thread, home) { Ok(net) => net, Err(exit) => return exit },
    };
    let unix_time = |now| crate::application_runtime::services()?.clock.read(now).map(|(seconds, _)| seconds);
    let mut worker = match crate::native_http::Worker::new(scheduler, host, net, config, unix_time, channel.supervisor.clone()) {
        Ok(worker) => worker,
        Err(_) => { channel.finished.store(true, Ordering::Release); channel.notify_owner(); return Exit(42); }
    };
    crate::wifi_network::subscribe(&channel);
    let mut ready_polls = 0u8;
    loop {
        let observed = channel.epoch.load(Ordering::Acquire);
        let irq_observed = channel.irq_observation();
        let result = match worker.drive(scheduler) {
            Ok(result) => result,
            Err(err) => {
                crate::application_runtime::log_line(format_args!("AluminOS: network-owner-exit stage=drive err={err:?}"));
                drop(worker); channel.finished.store(true, Ordering::Release); channel.notify_owner(); return Exit(42);
            }
        };
        // Persist terminal faults AFTER driving ControlServer so `journal`/`reboot`
        // RPCs are served immediately even if ext4/NVMe is slow or contended.
        crate::fault_log::observe_terminal(thread);
        if result.published != 0 { channel.notify_owner(); }
        let (closed, pending, cancelling) = channel.supervisor.with(|supervisor|
            (supervisor.closed(), supervisor.pending() != 0, supervisor.cancellation().is_some()));
        if closed && worker.quiescent() {
            drop(worker); channel.finished.store(true, Ordering::Release); channel.notify_owner(); return Exit(0);
        }
        if result.published != 0 || cancelling || (pending && !result.blocked) {
            ready_polls = 0;
            thread.yield_now(); continue;
        }
        let now = host.now_ns();
        let due = worker.poll_at().and_then(|ms| ms.checked_mul(1_000_000));
        let background = worker.background_network_active();
        // Drain ready stack/TLS/Linux/Win64 bulk download bursts without parking
        // between batches (up to 32 x 64-frame batches = ~3 MiB before yielding to wait).
        if !result.blocked && (!worker.quiescent() || background) && due.is_some_and(|at| at <= now)
            && ready_polls < 32 {
            ready_polls += 1;
            thread.yield_now(); continue;
        }
        ready_polls = 0;
        let mut deadline = if result.blocked || worker.quiescent() { due.filter(|_| background) }
            else {
                let cap = now.checked_add(10_000_000).expect("HTTP deadline");
                Some(due.filter(|at| *at > now).map_or(cap, |at| at.min(cap)))
            };
        if crate::arch::idle_deadline(now, None).is_some() {
            let fault_poll = now.saturating_add(200_000_000);
            deadline = Some(deadline.map_or(fault_poll, |at| at.min(fault_poll)));
        }
        match worker.prepare_wait(background || (!result.blocked && !worker.quiescent())) {
            Ok(true) => { thread.yield_now(); continue; }
            Ok(false) => (),
            Err(err) => {
                crate::application_runtime::log_line(format_args!("AluminOS: network-owner-exit stage=prepare_wait err={err:?}"));
                drop(worker); channel.finished.store(true, Ordering::Release); channel.notify_owner(); return Exit(42);
            }
        }
        thread.wait(&channel.token, deadline, &mut || channel.epoch.load(Ordering::Acquire) == observed
            && irq_observed.is_none_or(|irq| irq.is_current()));
    }
}
impl crate::usb_storage::RequestWake for Channel { fn request(&self) { self.irq_wake(); } }
