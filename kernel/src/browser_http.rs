//! Native HTTP worker composition; foreign captures are built only on BrowserOwner.
use aluminos_http::worker::{WsCommand, WsError, WsEvent, WsOutput, WsWork};
use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    string::String,
    sync::Arc,
    vec::Vec,
};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use aluminos_acpi::host::Host;
use aluminos_http::{client::Error, worker::{Supervisor, Work, Key, Delivery, Data, Output, Terminal}};
use aluminos_scheduler::{Exit, JoinHandle, Scheduler, Task, Thread, WaitToken};
use crate::{acpi_host::BootstrapHost, browser_owner::BrowserOwner, frame_owner::Frames,
    net_device::{NativeNet, FixedNet}, thread_runtime::{ClockIrq, PageStack, ProbeTls}};
pub(crate) const REQUESTS: usize = 32;
pub(crate) const DATA: usize = 128;
const WS_SLOTS: usize = 16;
pub(crate) const RESERVATION: usize = REQUESTS + DATA + WS_SLOTS;
pub(crate) enum WsAction { Start(WsWork), Decide(bool), Command(WsCommand), Cancel }
struct WsMailbox {
    next: u64,
    live: Vec<u64>,
    commands: VecDeque<(u64, WsAction)>,
    events: VecDeque<(u64, WsOutput)>,
    leases: usize,
    closed: bool,
}
impl WsAction {
    fn payload_len(&self) -> usize {
        match self { Self::Command(WsCommand::Send { data, .. }) => data.len(), _ => 0 }
    }
}
impl WsMailbox {
    fn fail(&mut self, id: u64, error: WsError) {
        self.events.push_back((id, WsOutput::Event(WsEvent::Error(error))));
        self.events.push_back((id, WsOutput::Event(WsEvent::Closed { code: 1006, reason: Default::default(), clean: false })));
    }
}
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
    browser_overflow: VecDeque<Delivery>,
}

pub(crate) struct Channel {
    ws: crate::local_lock::LocalLock<WsMailbox>,
    kernel_http: crate::local_lock::LocalLock<KernelMailbox>,
    supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>,
    owner: crate::local_lock::LocalLock<Option<&'static BrowserOwner>>,
    epoch: AtomicU64,
    token: WaitToken,
    finished: AtomicBool,
    irq: Option<crate::arch::smp::ServiceIrq>,
    pending: crate::local_lock::LocalLock<Option<Pending>>,
    remote_notified:AtomicBool,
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
            ws: crate::local_lock::LocalLock::new(WsMailbox { next: 1, live: Vec::new(), commands: VecDeque::new(), events: VecDeque::new(), leases: 0, closed: false }),
            kernel_http: crate::local_lock::LocalLock::new(KernelMailbox { requests: BTreeMap::new(), browser_overflow: VecDeque::new() }),
            supervisor: Arc::new(crate::local_lock::LocalLock::new(Supervisor::new(REQUESTS, DATA, 8*1024*1024).map_err(|_| ())?)),
            owner: crate::local_lock::LocalLock::new(None), epoch: AtomicU64::new(0), token: WaitToken::new().map_err(|_| ())?, finished: AtomicBool::new(false), irq: net.as_ref().and_then(NativeNet::irq), pending:crate::local_lock::LocalLock::new(None), remote_notified:AtomicBool::new(false)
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
            if crate::browser_diagnostics::BrowserProfile::WorkerPanic.selected() && let Some(cpu)=crate::arch::runtime::current_cpu_index().filter(|cpu|*cpu!=0){
                if !self.remote_notified.swap(true,Ordering::AcqRel){
                    crate::browser_guest::probe_response_console_hold();
                    crate::browser_guest::smp_log(format_args!("AluminOS: SMP-EXECUTOR NOTIFY source={cpu} owner=0 after-publication=true wake=ipi"));
                }
            }
        }
    }
    fn notify_finished(&self) {
        if crate::browser_diagnostics::BrowserProfile::owner_probe() { crate::browser_http_probe::terminal_publication(self.finished()); }
        self.notify_owner();
    }
    pub(crate) fn submit(&self, work: Work) -> Result<Key, Error> {
        let result = self.supervisor.with(|state| state.submit(work)).map_err(|_| Error::Capacity);
        if result.is_ok() { self.wake_worker(); }
        result
    }
    pub(crate) fn submit_streamed(&self, work: Work, policy: bool) -> Result<Key, Error> {
        let result = self.supervisor.with(|state| if policy { state.submit_with_policy(work) } else { state.submit_streamed(work) }).map_err(|_| Error::Capacity);
        if result.is_ok() { self.wake_worker(); }
        result
    }
    pub(crate) fn allow_destination(&self, key: Key) -> bool {
        let changed = self.supervisor.with(|state| state.allow_destination(key));
        if changed { self.wake_worker(); }
        changed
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
    pub(crate) fn start_ws(&self, work: WsWork) -> Option<u64> {
        let id = self.ws.with(|ws| {
            if ws.closed || ws.live.len() >= WS_SLOTS { return None; }
            let id = ws.next;
            ws.next = id.checked_add(1)?;
            ws.live.push(id);
            ws.commands.push_back((id, WsAction::Start(work)));
            Some(id)
        });
        if id.is_some() { self.wake_worker(); }
        id
    }
    pub(crate) fn ws_action(&self, id: u64, action: WsAction) -> bool {
        let ok = self.ws.with(|ws| {
            if ws.closed || !ws.live.contains(&id) { return false; }
            if matches!(action, WsAction::Cancel) {
                ws.events.retain(|(key, _)| *key != id);
                ws.commands.retain(|(key, _)| *key != id);
                // Keep the slot occupied until the worker has processed cancellation.
            } else {
                let pending_bytes: usize = ws.commands.iter().map(|(_, op)| op.payload_len()).sum();
                let budget = 2 * aluminos_http::websocket::DEFAULT_MAX_MESSAGE_BYTES;
                if ws.commands.len() >= WS_SLOTS * 2 || action.payload_len() > budget.saturating_sub(pending_bytes) { return false; }
            }
            ws.commands.push_back((id, action));
            true
        });
        if ok { self.wake_worker(); }
        ok
    }
    fn stop_ws(&self) {
        self.ws.with(|ws| {
            ws.closed = true;
            ws.commands.clear();
            ws.events.clear();
            for id in core::mem::take(&mut ws.live) {
                if !self.finished() { ws.commands.push_back((id, WsAction::Cancel)); }
            }
        });
    }
    fn worker_failed(&self) {
        self.ws.with(|ws| {
            ws.closed = true;
            ws.commands.clear();
            for id in core::mem::take(&mut ws.live) {
                if !ws.events.iter().any(|(key, e)| *key == id && matches!(e, WsOutput::Event(WsEvent::Closed { .. }))) {
                    ws.fail(id, WsError::Transport);
                }
            }
        });
    }
    pub(crate) fn take_ws(&self) -> Option<(u64, WsOutput)> {
        self.ws.with(|ws| {
            if ws.leases >= WS_SLOTS { return None; }
            let (id, output) = ws.events.pop_front()?;
            if matches!(output, WsOutput::Event(WsEvent::Closed { .. })) { ws.live.retain(|key| *key != id); }
            ws.leases += 1;
            Some((id, output))
        })
    }
    pub(crate) fn ack_ws(&self) {
        self.ws.with(|ws| ws.leases -= 1);
        self.wake_worker();
        self.notify_owner();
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
        let mut woke_worker = false;
        let mut notify_browser = false;
        let done = self.kernel_http.with(|mailbox| {
            while let Some(delivery) = self.supervisor.with(|state| state.take_completion()) {
                let dkey = delivery.completion().key.get();
                if let Some(entry) = mailbox.requests.get_mut(&dkey) {
                    Self::record_kernel_completion(entry, &delivery.completion().output);
                    let remove_abandoned = entry.done && entry.abandoned;
                    if self.supervisor.with(|state| state.complete_delivery(delivery)).is_err() {
                        crate::browser_guest::smp_fatal();
                    }
                    woke_worker = true;
                    if remove_abandoned {
                        mailbox.requests.remove(&dkey);
                    }
                } else {
                    mailbox.browser_overflow.push_back(delivery);
                    notify_browser = true;
                }
            }
            if mailbox.requests.get(&key.get()).is_some_and(|e| e.done) {
                mailbox.requests.remove(&key.get())
            } else {
                None
            }
        });
        if woke_worker {
            self.wake_worker();
        }
        if notify_browser {
            self.notify_owner();
        }
        done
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
        self.stop_ws();
        self.supervisor.with(|state| state.shutdown());
        self.wake_worker(); self.notify_owner();
    }
    pub(crate) fn take(&self) -> Option<Delivery> {
        loop {
            let mut woke_worker = false;
            let result = self.kernel_http.with(|mailbox| {
                if let Some(delivery) = mailbox.browser_overflow.pop_front() {
                    return Some(delivery);
                }
                let delivery = self.supervisor.with(|state| state.take_completion())?;
                let dkey = delivery.completion().key.get();
                if let Some(entry) = mailbox.requests.get_mut(&dkey) {
                    Self::record_kernel_completion(entry, &delivery.completion().output);
                    let remove_abandoned = entry.done && entry.abandoned;
                    if self.supervisor.with(|state| state.complete_delivery(delivery)).is_err() {
                        crate::browser_guest::smp_fatal();
                    }
                    woke_worker = true;
                    if remove_abandoned {
                        mailbox.requests.remove(&dkey);
                    }
                    None
                } else {
                    Some(delivery)
                }
            });
            if woke_worker {
                self.wake_worker();
                continue;
            }
            return result;
        }
    }
    pub(crate) fn acknowledge(&self, delivery: Delivery) {
        if self.supervisor.with(|state| state.complete_delivery(delivery)).is_err() { crate::browser_guest::smp_fatal(); }
        self.wake_worker();
    }
    pub(crate) fn retired(&self) -> bool {
        self.supervisor.with(|state| state.retired())
            && self.kernel_http.with(|m| m.browser_overflow.is_empty())
            && self.ws.with(|ws| ws.live.is_empty() && ws.events.is_empty() && ws.leases == 0 && ws.commands.is_empty())
    }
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
        let ws_published = channel.ws.with(|ws| {
            let mut failed = false;
            while let Some((id, action)) = ws.commands.pop_front() {
                match action {
                    WsAction::Start(_) => { ws.fail(id, WsError::Transport); failed = true; }
                    WsAction::Cancel => ws.live.retain(|k| *k != id),
                    _ => (),
                }
            }
            failed
        });
        if published || ws_published { channel.notify_owner(); }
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
        Err(_) => { channel.worker_failed(); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(42); }
    };
    crate::wifi_network::subscribe(&channel);
    let mut ready_polls = 0u8;
    loop {
        let observed = channel.epoch.load(Ordering::Acquire);
        let irq_observed = channel.irq_observation();
        if crate::browser_diagnostics::BrowserProfile::owner_probe() && crate::browser_http_probe::panic_requested() { worker.probe_fail_next(); }
        let action = channel.ws.with(|ws| ws.commands.pop_front());
        let has_action = action.is_some();
        let cancelled = action.as_ref().and_then(|(id, op)| matches!(op, WsAction::Cancel).then_some(*id));
        let capacity = channel.ws.with(|ws| WS_SLOTS.saturating_sub(ws.events.len() + ws.leases));
        let result = match worker.drive_ws(scheduler, action, capacity) {
            Ok(events) => events,
            Err(err) => {
                crate::application_runtime::log_line(format_args!("AluminOS: network-owner-exit stage=drive_ws err={err:?}"));
                drop(worker); channel.worker_failed(); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(42);
            }
        };
        let ws_published = !result.is_empty();
        channel.ws.with(|ws| {
            if let Some(id) = cancelled { ws.live.retain(|key| *key != id); }
            for (id, event) in result {
                if ws.live.contains(&id) { ws.events.push_back((id, event)); }
            }
        });
        let result = match worker.drive(scheduler) {
            Ok(result) => result,
            Err(err) => {
                crate::application_runtime::log_line(format_args!("AluminOS: network-owner-exit stage=drive err={err:?}"));
                drop(worker); channel.worker_failed(); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(42);
            }
        };
        // Persist terminal faults AFTER driving ControlServer so `journal`/`reboot`
        // RPCs are served immediately even if ext4/NVMe is slow or contended.
        crate::fault_log::observe_terminal(thread);
        if ws_published || result.published != 0 { channel.notify_owner(); }
        let (closed, pending, cancelling) = channel.supervisor.with(|supervisor|
            (supervisor.closed(), supervisor.pending() != 0, supervisor.cancellation().is_some()));
        if closed && worker.quiescent() && channel.ws.with(|ws| ws.commands.is_empty()) {
            drop(worker); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(0);
        }
        if ws_published || has_action || result.published != 0 || cancelling || (pending && !result.blocked) {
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
                drop(worker); channel.worker_failed(); channel.finished.store(true, Ordering::Release); channel.notify_finished(); return Exit(42);
            }
        }
        thread.wait(&channel.token, deadline, &mut || channel.epoch.load(Ordering::Acquire) == observed
            && irq_observed.is_none_or(|irq| irq.is_current()));
    }
}
struct Capture {
    owner: &'static BrowserOwner,
    channel: Arc<Channel>,
    output: Captured,
    cpp: u64,
    total: u64,
    headers: Vec<aluminos_browser_services::Header>,
}
enum Captured { Http(Delivery), WebSocket(WsOutput) }
pub(crate) fn capture_ws(owner: &'static BrowserOwner, channel: Arc<Channel>, id: u64, event: WsOutput) -> aluminos_executor::Task {
    owner.assert_owner();
    task(Capture { owner, channel, output: Captured::WebSocket(event), cpp: id, total: 0, headers: Vec::new() })
}
fn task(capture: Capture) -> aluminos_executor::Task {
    aluminos_executor::Task { capture: Box::into_raw(Box::new(capture)).cast(), run: Some(deliver), destroy: Some(destroy) }
}
pub(crate) fn capture(owner: &'static BrowserOwner, channel: Arc<Channel>, cpp: u64, total: u64, delivery: Delivery) -> aluminos_executor::Task {
    owner.assert_owner();
    let headers = match &delivery.completion().output {
        Output::Data(Data::Headers { fields, .. }) => fields.iter().map(|h| aluminos_browser_services::Header {
            name: aluminos_browser_services::Bytes::from_slice(&h.name), value: aluminos_browser_services::Bytes::from_slice(&h.value),
        }).collect(),
        _ => Vec::new(),
    };
    task(Capture { owner, channel, output: Captured::Http(delivery), cpp, total, headers })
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

    // SAFETY: admitted synchronous nonthrowing callbacks borrow the retained
    // native buffers/descriptors only for this call; no lock or IRQ mask spans it.
    unsafe {
        let delivery = match &capture.output {
            Captured::Http(delivery) => delivery,
            Captured::WebSocket(event) => {
                use aluminos_browser_services::Bytes;
                let id = capture.cpp;
                match event {
                    WsOutput::Destination(answer) => {
                        let aliases: Vec<_> = answer.aliases.iter().map(|name| Bytes::from_slice(name.as_bytes())).collect();
                        aluminos_browser_v2_ws_destination(id, aliases.as_ptr(), aliases.len(), answer.addresses.as_ptr().cast(), answer.addresses.len());
                    }
                    WsOutput::Event(WsEvent::Connected { protocol, .. }) =>
                        aluminos_browser_v2_ws_event(id, 0, 0, 0, Bytes::from_slice(protocol.as_deref().unwrap_or("").as_bytes())),
                    WsOutput::Event(WsEvent::Message { is_text, data }) =>
                        aluminos_browser_v2_ws_event(id, 1, 0, u8::from(*is_text), Bytes::from_slice(data)),
                    WsOutput::Event(WsEvent::Error(error)) => {
                        let code = match error {
                            WsError::InvalidHandshake | WsError::UnsupportedExtension => 1,
                            WsError::Closed | WsError::InvalidFrame | WsError::InvalidUtf8 => 2,
                            _ => 0,
                        };
                        aluminos_browser_v2_ws_event(id, 2, code, 0, Bytes::from_slice(&[]));
                    }
                    WsOutput::Event(WsEvent::Closed { code, reason, clean }) =>
                        aluminos_browser_v2_ws_event(id, 3, *code, u8::from(*clean), Bytes::from_slice(reason.as_bytes())),
                }
                return;
            }
        };
        crate::browser_guest::native_response_diagnostic(capture.cpp, capture.total, &delivery.completion().output);
        match &delivery.completion().output {
            Output::Data(Data::Destination(answer)) => {
                let aliases: Vec<_> = answer.aliases.iter().map(|name| aluminos_browser_services::Bytes::from_slice(name.as_bytes())).collect();
                aluminos_browser_v2_destination(capture.cpp, aliases.as_ptr(), aliases.len(), answer.addresses.as_ptr().cast(), answer.addresses.len());
            }
            Output::Data(Data::Headers { status, .. }) => (callbacks.headers)(capture.cpp, u32::from(*status), capture.headers.as_ptr(), capture.headers.len()),
            Output::Data(Data::Body(bytes)) => (callbacks.chunk)(capture.cpp, aluminos_browser_services::Bytes::from_slice(bytes)),
            Output::Terminal(terminal) => (callbacks.finish)(capture.cpp, terminal_error(terminal)),
        }
    }
}
unsafe extern "C" fn destroy(pointer: *mut core::ffi::c_void) {
    // SAFETY: matching exactly-once owner destructor after callback return.
    let capture = unsafe { Box::from_raw(pointer.cast::<Capture>()) };
    capture.owner.assert_owner();
    let Capture { channel, output, headers, .. } = *capture;
    drop(headers);
    match output {
        Captured::Http(delivery) => channel.acknowledge(delivery),
        Captured::WebSocket(event) => { drop(event); channel.ack_ws(); }
    }
}

impl crate::usb_storage::RequestWake for Channel{fn request(&self){self.irq_wake();}}

unsafe extern "C" {
    fn aluminos_browser_v2_ws_event(id: u64, kind: u32, code: u16, flag: u8, data: aluminos_browser_services::Bytes);
    fn aluminos_browser_v2_ws_destination(id: u64, aliases: *const aluminos_browser_services::Bytes, count: usize, addresses: *const u8, address_count: usize);
    fn aluminos_browser_v2_destination(id: u64, aliases: *const aluminos_browser_services::Bytes, count: usize, addresses: *const u8, address_count: usize);
}
