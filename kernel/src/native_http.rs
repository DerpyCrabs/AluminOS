//! Fixed-home native Manager owner, independent of foreign browser callbacks.
#![forbid(unsafe_code)]
use alloc::{boxed::Box, sync::Arc, rc::Rc};
use alloc::vec::Vec;
use aluminos_http::{engine::WsId, worker::{WsOutput, WsEvent, WsError}};
use crate::browser_http::WsAction;
use aluminos_acpi::host::Host;
use aluminos_http::{engine::{Engine, Flushed}, worker::{Submission, Supervisor, Terminal, Key}};
use aluminos_scheduler::Scheduler;
use aluminos_tls::{Entropy, EntropyError, Runtime, TimeSource};
use crate::{acpi_host::BootstrapHost, net_device::FixedNet, thread_runtime::ClockIrq};

fn admitted(home: usize) -> bool {
    crate::arch::runtime::current_cpu_index() == Some(home)
        && crate::native_operation::active() && crate::arch::runtime::host_mask_depth() == 0
}
static TIME_SERVER: spin::Once<[u8; 4]> = spin::Once::new();
static NETWORK_TIME: crate::local_lock::LocalLock<Option<(u64, u64)>> = crate::local_lock::LocalLock::new(None);

pub(crate) fn configure_time_server(server: [u8; 4]) { TIME_SERVER.call_once(|| server); }

fn ntp_cookie() -> Option<u64> {
    let mut bytes = [0; 8];
    crate::arch::entropy::fill(&mut bytes).ok()?;
    Some(u64::from_ne_bytes(bytes))
}

fn publish_time(unix_ms: u64, now_ms: u64) {
    NETWORK_TIME.with(|anchor| *anchor = Some((unix_ms, now_ms)));
}

pub(crate) fn fallback_time(now_ns: u64, anchor: Option<(u64, u64)>) -> Option<(u64, u32)> {
    let now_ms = now_ns / 1_000_000;
    if TIME_SERVER.get().is_some() {
        let sample = NETWORK_TIME.with(|anchor| *anchor);
        if let Some((unix_ms, received)) = sample
            && let Some(elapsed) = now_ms.checked_sub(received).filter(|n| *n <= 7_200_000)
            && let Some(ms) = unix_ms.checked_add(elapsed) {
            return Some((ms / 1000, ((ms % 1000) * 1_000_000 + now_ns % 1_000_000) as u32));
        }
    }
    let (seconds, origin) = anchor?;
    let elapsed = now_ns.checked_sub(origin)?;
    Some((seconds.checked_add(elapsed / 1_000_000_000)?, (elapsed % 1_000_000_000) as u32))
}


struct Clock { home: usize, host: &'static BootstrapHost, read_time: Box<dyn Fn(u64) -> Option<u64> + Send + Sync> }
impl core::fmt::Debug for Clock {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result { f.write_str("NativeHttpClock") }
}
impl TimeSource for Clock {
    fn unix_time(&self) -> Option<u64> {
        if !admitted(self.home) { return None; }
        let now = self.host.now_ns();
        (self.read_time)(now).or_else(|| fallback_time(now, None).map(|time| time.0))
    }
}
#[derive(Debug)]
struct Random { home: usize }
impl Entropy for Random {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        if !admitted(self.home) { return Err(EntropyError); }
        crate::arch::entropy::fill(bytes).map_err(|_| EntropyError)
    }
}
struct TcpCore;

fn tcp_report(r: crate::derpl_bridge::TcpReport) -> aluminos_network::TcpReport {
    aluminos_network::TcpReport {
        due: r.due, status: r.status, state: r.state, una: r.una, nxt: r.nxt,
        rcv_nxt: r.rcv_nxt, snd_wnd: r.snd_wnd, cwnd: r.cwnd,
    }
}

impl aluminos_network::TcpStateMachine for TcpCore {
    fn open(&self, iss: u32, capacity: u32, backlog: u32, keep_ms: u32, now: u64) -> u64 {
        crate::derpl_bridge::tcp_open(iss, capacity, backlog, keep_ms, now)
    }
    fn syn(&self, listener: u64, iss: u32, seq: u32, wnd: u32, now: u64) -> u64 {
        crate::derpl_bridge::tcp_syn(listener, iss, seq, wnd, now)
    }
    fn accept(&self, listener: u64, child: u64) -> bool {
        crate::derpl_bridge::tcp_accept(listener, child)
    }
    fn inspect(&self, tag: u64) -> aluminos_network::TcpReport {
        tcp_report(crate::derpl_bridge::tcp_inspect(tag))
    }
    fn step(&self, tag: u64, e: aluminos_network::TcpInput) -> aluminos_network::TcpReport {
        tcp_report(crate::derpl_bridge::tcp_step(tag, crate::derpl_bridge::TcpInput {
            now: e.now, kind: e.kind, seq: e.seq, ack: e.ack, wnd: e.wnd, bytes: e.bytes,
        }))
    }
    fn tick(&self, tag: u64, now: u64) -> aluminos_network::TcpReport {
        tcp_report(crate::derpl_bridge::tcp_tick(tag, now))
    }
}

pub(crate) fn install_tcp_state_machine(network: &mut aluminos_network::Network) {
    network.install_tcp_state_machine(&TcpCore);
}

pub(crate) enum Net {
    Virtio(FixedNet),
    Wifi { device: aluminos_usb::ethernet::channel::Client, home: usize, network:Option<Box<aluminos_network::Network>> },
    Usb{device:crate::usb_network::Device,home:usize},
}
impl From<FixedNet> for Net{fn from(net:FixedNet)->Self{Self::Virtio(net)}}
impl Net{
    fn start_network(&mut self,config:aluminos_network::Config,now:u64)->Result<aluminos_network::Network,Failed> {
        let mut network = match self {
            Self::Wifi { network, .. } if network.is_some() => *network.take().ok_or(Failed)?,
            Self::Virtio(_) => aluminos_network::Network::new(config, self, now).map_err(|_| Failed)?,
            Self::Wifi { .. } | Self::Usb { .. } => aluminos_network::Network::new_dhcp(config, self, now).map_err(|_| Failed)?,
        };
        install_tcp_state_machine(&mut network);
        network.set_tcp_buffer_allocator(crate::heap_growth::byte_buffer);
        if let Some(&peer) = TIME_SERVER.get() { network.enable_sntp(peer, ntp_cookie, publish_time).map_err(|_| Failed)?; }
        if !network.has_service() { crate::remote_control::attach(&mut network); }
        Ok(network)
    }
    fn home(&self)->usize{match self{Self::Virtio(n)=>n.home(),Self::Wifi{home,..}=>*home,Self::Usb{home,..}=>*home}}
    fn check_home(&self)->bool{match self{Self::Virtio(n)=>n.check_home(),Self::Wifi{home,..}=>crate::arch::runtime::current_cpu_index()==Some(*home),Self::Usb{home,..}=>crate::arch::runtime::current_cpu_index()==Some(*home)}}
    fn prepare_wait(&mut self,arm:bool)->Result<bool,aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.prepare_wait(arm),Self::Wifi{device,..}=>if arm{device.prepare_wait()}else{Ok(false)},Self::Usb{device,..}=>if arm{device.prepare_wait()}else{Ok(false)}}
    }
}
impl aluminos_net::NetworkDevice for Net{
    fn mac_address(&self)->aluminos_net::MacAddress{match self{Self::Virtio(n)=>n.mac_address(),Self::Wifi{device,..}=>device.mac_address(),Self::Usb{device,..}=>device.mac_address()}}
    fn checksum_offload(&self)->aluminos_net::ChecksumOffload{match self{Self::Virtio(n)=>n.checksum_offload(),Self::Wifi{device,..}=>device.checksum_offload(),Self::Usb{device,..}=>device.checksum_offload()}}
    fn transmit(&mut self,frame:aluminos_net::FrameRef<'_>)->Result<(),aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.transmit(frame),Self::Wifi{device,..}=>device.transmit(frame),Self::Usb{device,..}=>device.transmit(frame)}
    }
    fn transmit_more(&mut self,frame:aluminos_net::FrameRef<'_>,more:bool)->Result<(),aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.transmit_more(frame,more),Self::Wifi{device,..}=>device.transmit_more(frame,more),Self::Usb{device,..}=>device.transmit_more(frame,more)}
    }
    fn flush_tx(&mut self)->Result<(),aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.flush_tx(),Self::Wifi{device,..}=>device.flush_tx(),Self::Usb{device,..}=>device.flush_tx()}
    }
    fn poll(&mut self,budget:usize,sink:&mut dyn aluminos_net::FrameSink)->Result<usize,aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.poll(budget,sink),Self::Wifi{device,..}=>device.poll(budget,sink),Self::Usb{device,..}=>device.poll(budget,sink)}
    }
}
struct Owned {
    engine: Engine, net: Net,
    secondary: Option<(Engine, Net)>,
    ws_primary: Vec<(u64, WsId)>,
    ws_secondary: Vec<(u64, WsId)>,
    paths: [aluminos_network::reachability::Reachability; 2],
    target: Option<(alloc::string::String, u16, [u8;4])>,
    comparing: bool,
    config: aluminos_network::Config,

    poll_at: Option<u64>,
    _witness: Witness,
}
impl Owned {
    fn idle(&self) -> bool {
        if !self.ws_primary.is_empty() || !self.ws_secondary.is_empty() { return false; }
        if self.secondary.as_ref().is_some_and(|(e, _)| e.active() != 0 || e.pending() != 0) { return false; }
        self.engine.active() == 0 && self.engine.pending() == 0
    }
}
struct Witness(&'static BootstrapHost);
impl Drop for Witness {
    fn drop(&mut self) {
        if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpForeign { crate::smp_http_probe::owner_destroyed(self.0); }
        if crate::browser_diagnostics::BrowserProfile::owner_probe() { crate::browser_http_probe::owner_destroyed(self.0); }
    }
}
enum Operation {
    Control, Cancel(Key), Allow(Key), Pause(Key, bool), Poll,
    Panic,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Failed;
/// An explicit home loop supplies scheduling and wakeups. No lock or Supervisor
/// enters the recoverable scope; it only receives post-destruction failure.
pub(crate) struct Worker {
    owned: Option<Owned>,
    clock: &'static Clock,
    random: &'static Random,
    ws_failures: Vec<(u64, WsOutput)>,
    tls: &'static Runtime,
    host: &'static BootstrapHost,
    supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>,
    _affine: core::marker::PhantomData<Rc<()>>,
    fail_next: bool,
}
impl Worker {
    pub(crate) fn new(scheduler: &Scheduler<'_, ClockIrq<'_>>, host: &'static BootstrapHost,
        net: impl Into<Net>, config: aluminos_network::Config, read_time: impl Fn(u64) -> Option<u64> + Send + Sync + 'static,
        supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>) -> Result<Self, Failed> {
        let result = Self::construct(scheduler, host, net.into(), config, read_time, supervisor.clone());
        if result.is_err() { supervisor.with(|state| state.fail()); }
        result
    }
    fn construct(scheduler: &Scheduler<'_, ClockIrq<'_>>, host: &'static BootstrapHost,
        mut net: Net, config: aluminos_network::Config, read_time: impl Fn(u64) -> Option<u64> + Send + Sync + 'static,
        supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>) -> Result<Self, Failed> {
        if !net.check_home() { return Err(Failed); }
        let home = net.home();
        // One immutable retained TLS capability per component lifetime. No old
        // Manager/session can use it after failure; neither callback mutates it.
        let clock = Box::leak(Box::new(Clock { home, host, read_time: Box::new(read_time) }));
        let random = Box::leak(Box::new(Random { home }));
        let tls = Box::leak(Box::new(Runtime::new(random)));
        let now = host.now_ns() / 1_000_000;
        let owned = crate::native_operation::run_owned(scheduler, move || {
            let network=net.start_network(config,now)?;
            Ok(Owned {
                engine: Engine::new(network), net, poll_at: Some(now),
                secondary: None, ws_primary: Vec::new(), ws_secondary: Vec::new(),
                paths: Default::default(),
                target: None,
                comparing: false,
                config,
                _witness: Witness(host),
            })
        });
        crate::usb_network::flush_notifications();
        crate::win64_winsock::flush_notifications();
        crate::linux_runtime::flush_network_wakes();
        crate::usb_device::flush_owner_wakes();
        crate::wifi_network::flush();
        crate::browser_guest::flush_foreground_wake();
        let mut owned=owned.map_err(|_| Failed)??;
        let init_config = owned.engine.network_mut().ipv4_configuration();
        let init_dns = owned.engine.network_mut().dns_server().or_else(|| {
            init_config.and_then(|c| c.gateway).map(|gw| {
                if gw == [10, 0, 2, 2] { [10, 0, 2, 3] } else { gw }
            })
        });
        crate::browser_http::publish_dns_server(init_dns);
        Ok(Self { owned: Some(owned), clock, random, ws_failures: Vec::new(), tls, host, supervisor, _affine: core::marker::PhantomData,
            fail_next: false,
        })
    }
    fn operate(&mut self, scheduler: &Scheduler<'_, ClockIrq<'_>>, operation: Operation) -> Result<(), Failed> {
        let mut owned = self.owned.take().ok_or(Failed)?;
        if matches!(&operation, Operation::Panic) {
            // Prerequisite rejection must not be caught as the injected panic.
            // No boundary is active here; a false premise terminates the test.
            if owned.engine.live() != 1 { crate::component_runtime::fatal("HTTP panic needs live Manager"); }
            if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpForeign && owned.engine.pending() == 0 { crate::component_runtime::fatal("HTTP panic needs pending output"); }
        }
        let previous_address = owned.engine.network_mut().ipv4_configuration().map(|c|c.address);
        let previous_secondary = owned.secondary.as_mut().and_then(|(s, _)| s.network_mut().ipv4_configuration().map(|c| c.address));
        let clock = self.clock;
        let now = self.host.now_ns() / 1_000_000;
        let result = crate::native_operation::run_owned(scheduler, move || {
            let secondary_deadline = (|| -> Result<Option<u64>, Failed> {
                if let Some((device,network)) = crate::wifi_network::claim() {
                    let mut wifi = Net::Wifi { device, home: clock.home,network };
                    let network=wifi.start_network(owned.config,now)?;
                    if owned.secondary.is_none() {
                        owned.secondary = Some((Engine::new(network), wifi));
                    }
                }
                let Some((standby, device)) = &mut owned.secondary else { return Ok(None); };
                if standby.ready() {
                    standby.poll(device, now).map_err(|_| Failed)?;
                } else {
                    standby.network_mut().poll(device, now).map_err(|_| Failed)?;
                }
                let primary = owned.engine.network_mut();
                let alternate = standby.network_mut();
                let mut next = alternate.poll_at(now).map_err(|_| Failed)?;
                let wired = !matches!(device, Net::Wifi { .. });
                let mut prefer_alternate = wired;
                owned.comparing = false;
                if let Some((host, port, dns)) = &owned.target {
                    let a = owned.paths[0].poll(primary, host, *port, *dns, now);
                    let b = owned.paths[1].poll(alternate, host, *port, *dns, now);
                    next = next.into_iter().chain(a).chain(b).min();
                    let p = owned.paths[0].reachable();
                    let q = owned.paths[1].reachable();
                    let rank = |health| match health { Some(true) => 2, None => 1, Some(false) => 0 };
                    prefer_alternate = rank(q) > rank(p) || (q == p && wired);
                    owned.comparing = a.is_some() && b.is_some() && p != Some(true) && q != Some(true)
                        && (p.is_none() || q.is_none());
                }
                let has_primary = primary.ipv4_configuration().and_then(|c| c.gateway).is_some();
                let has_alternate = alternate.ipv4_configuration().and_then(|c| c.gateway).is_some();
                if has_alternate && (!has_primary || prefer_alternate) && standby.ready()
                    && !crate::win64_winsock::has_pending_network_work()
                {
                    core::mem::swap(&mut owned.engine, standby);
                    core::mem::swap(&mut owned.net, device);
                    owned.paths.swap(0, 1);
                    core::mem::swap(&mut owned.ws_primary, &mut owned.ws_secondary);
                    crate::application_runtime::record(format_args!("default route changed wifi={} reachable={:?}",
                        matches!(owned.net, Net::Wifi { .. }), owned.paths[0].reachable()));
                }
                Ok(next.into_iter().chain(standby.poll_at(now).map_err(|_| Failed)?).min())
            })()?;
            if matches!(operation, Operation::Control | Operation::Poll) {
                let _ = crate::win64_winsock::drive_network(owned.engine.network_mut(), now);
                let _ = crate::linux_runtime::drive_network(owned.engine.network_mut(), now);
            }
            let mut engine = &mut owned.engine;
            if let Operation::Cancel(key) | Operation::Allow(key) | Operation::Pause(key, _) = &operation {
                if let Some((standby, _)) = &mut owned.secondary {
                    if standby.owns(*key) { engine = standby; }
                }
            }
            let op_err = match operation {
                Operation::Cancel(key) => engine.cancel(key),
                Operation::Allow(key) => engine.allow_destination(key),
                Operation::Pause(key, paused) => engine.pause_response(key, paused),
                Operation::Control => owned.engine.network_mut().poll(&mut owned.net, now).map_err(|e| {
                    crate::application_runtime::log_line(format_args!("AluminOS: network-owner-err stage=control-poll err={e:?}"));
                    aluminos_http::engine::Error::Failed
                }),
                Operation::Poll => owned.engine.poll(&mut owned.net, now),
                Operation::Panic => {
                    panic!("injected real HTTP owner failure");
                }
            };
            if let Err(e) = op_err {
                crate::application_runtime::log_line(format_args!("AluminOS: network-owner-err stage=op err={e:?}"));
                return Err(Failed);
            }
            let winsock_due = crate::win64_winsock::drive_network(owned.engine.network_mut(), now);
            let linux_net_due = crate::linux_runtime::drive_network(owned.engine.network_mut(), now);
            if matches!(operation, Operation::Control | Operation::Poll)
                && (winsock_due == Some(now) || linux_net_due == Some(now))
            {
                if let Err(e) = owned.engine.network_mut().poll(&mut owned.net, now) {
                    crate::application_runtime::log_line(format_args!("AluminOS: network-owner-err stage=poll2 err={e:?}"));
                    return Err(Failed);
                }
            }
            owned.poll_at = owned.engine.poll_at(now).map_err(|e| {
                crate::application_runtime::log_line(format_args!("AluminOS: network-owner-err stage=engine-poll-at err={e:?}"));
                Failed
            })?;
            owned.poll_at = owned.poll_at.into_iter().chain(winsock_due).chain(linux_net_due).min();
            if owned.engine.network_mut().needs_background_poll() {
                let next = owned.engine.network_mut().poll_at(now).map_err(|e| {
                    crate::application_runtime::log_line(format_args!("AluminOS: network-owner-err stage=bg-poll-at err={e:?}"));
                    Failed
                })?;
                owned.poll_at = owned.poll_at.into_iter().chain(next).min();
            }
            { owned.poll_at = owned.poll_at.into_iter().chain(secondary_deadline).min(); }
            Ok(owned)
        });
        crate::usb_network::flush_notifications();
        crate::win64_winsock::flush_notifications();
        crate::linux_runtime::flush_network_wakes();
        crate::usb_device::flush_owner_wakes();
        crate::wifi_network::flush();
        crate::browser_guest::flush_foreground_wake();
        let result = result.map_err(|_| {
            crate::application_runtime::log_line(format_args!("AluminOS: network-owner-err stage=run-owned-panic"));
            Failed
        })?;
        let mut owned = result?;
        let config = owned.engine.network_mut().ipv4_configuration();
        let dns = owned.engine.network_mut().dns_server().or_else(|| {
            config.and_then(|c| c.gateway).map(|gw| {
                if gw == [10, 0, 2, 2] { [10, 0, 2, 3] } else { gw }
            })
        });
        crate::browser_http::publish_dns_server(dns);
        crate::shell_native::publish_network_lease(config.map(|c| c.address), matches!(owned.net, Net::Wifi { .. }));
        if previous_address != config.map(|c| c.address) {
            crate::application_runtime::record(format_args!("network IPv4 lease {:?}", config.map(|c| (c.address, c.prefix_len, c.gateway))));
        }
        let secondary_config = owned.secondary.as_mut().and_then(|(s, _)| s.network_mut().ipv4_configuration());
        if previous_secondary != secondary_config.map(|c| c.address) {
            crate::application_runtime::record(format_args!("secondary network IPv4 lease {:?}", secondary_config.map(|c| (c.address, c.prefix_len, c.gateway))));
        }
        self.owned = Some(owned);
        Ok(())
    }
    /// Admission only mutates the primary Manager. Retain the transport outside
    /// the unwind boundary so recovery cannot resume a partially updated driver.
    fn admit(&mut self, scheduler: &Scheduler<'_, ClockIrq<'_>>, submission: Submission) -> Result<usize, Failed> {
        let mut owned = self.owned.take().ok_or(Failed)?;
        let now = self.host.now_ns() / 1_000_000;
        let clock = self.clock;
        let tls = self.tls;
        let mut engine = owned.engine;
        let accepted = crate::native_operation::run_owned(scheduler, move || {
            engine.accept(submission, clock, tls, now).map_err(|_| Failed)?;
            if crate::browser_http_probe::take_admission_panic() {
                panic!("injected HTTP admission failure");
            }
            Ok::<_, Failed>(engine)
        });
        let mut published = 0;
        owned.engine = match accepted {
            Ok(Ok(engine)) => engine,
            _ => {
                for (id, _) in owned.ws_primary.drain(..) { ws_failure(&mut self.ws_failures, id, WsError::Transport); }
                let standby = owned.secondary.as_ref().map(|(engine, _)| engine);
                published = self.supervisor.with(|supervisor|
                    supervisor.manager_retired(|key| standby.is_some_and(|engine| engine.owns(key))));
                let mut net = owned.net;
                // A peer may still retain TCP state for the discarded manager.
                // Replaying both the ephemeral port cursor and initial sequence
                // generator can make the replacement SYN look like a retransmit.
                let mut seed = [0; 8];
                crate::arch::entropy::fill(&mut seed).map_err(|_| Failed)?;
                let mut next = u64::from_ne_bytes(seed);
                if (next ^ owned.config.random_seed) & 0x3fff == 0 { next ^= 0x2000; }
                owned.config.random_seed = next;
                let config = owned.config;
                let (engine, net) = crate::native_operation::run_owned(scheduler, move || {
                    let network = net.start_network(config, now)?;
                    Ok::<_, Failed>((Engine::new(network), net))
                }).map_err(|_| Failed)??;
                owned.net = net;
                owned.paths[0] = Default::default();
                owned.comparing = false;
                engine
            }
        };
        owned.poll_at = Some(now);
        self.owned = Some(owned);
        Ok(published)
    }

    /// Cancel has priority even while output is blocked. Each iteration does at
    /// most one cancel, one admission/poll and64 output transfers. No scheduling
    /// here; the caller notifies peers only after this function releases locks.
    pub(crate) fn drive(&mut self, scheduler: &Scheduler<'_, ClockIrq<'_>>) -> Result<Flushed, Failed> {
        if crate::arch::runtime::current_cpu_index() != Some(self.clock.home) { return Err(Failed); }
        let supervisor = self.supervisor.clone();
        let result = self.drive_inner(scheduler, &supervisor);
        if result.is_err() {
            // Engine error is just as terminal as a caught Rust panic. Its
            // resources are gone BEFORE releasing accepted worker references.
            drop(self.owned.take());
            supervisor.with(|state| state.fail());
        }
        result
    }
    fn drive_inner(&mut self, scheduler: &Scheduler<'_, ClockIrq<'_>>,
        supervisor: &crate::local_lock::LocalLock<Supervisor>) -> Result<Flushed, Failed> {
        if self.fail_next { return self.operate(scheduler, Operation::Panic).map(|_| Flushed::default()); }
        let cancel = supervisor.with(|state| state.cancellation());
        if let Some(key) = cancel {
            self.operate(scheduler, Operation::Cancel(key))?;
            supervisor.with(|state| state.worker_finished(key, Terminal::Cancelled));
        }
        while let Some(key) = supervisor.with(|s| s.take_destination_control()) {
            self.operate(scheduler, Operation::Allow(key))?;
        }
        while let Some((key, paused)) = supervisor.with(|state| state.take_response_control()) {
            self.operate(scheduler, Operation::Pause(key, paused))?;
        }
        let mut recovered = 0;
        let ready = self.owned.as_ref().ok_or(Failed)?.engine.ready();
        if ready {
            let allow = {
                let owned = self.owned.as_mut().ok_or(Failed)?;
                let target = if owned.target.is_none() {
                    supervisor.with(|s| s.next_dns_target())
                } else { None };
                let discovered = target.is_some();
                if discovered { owned.target = target; }
                !owned.comparing && !(discovered && owned.secondary.is_some())
            };
            let submission = if allow { supervisor.with(|state| state.take_work()) } else { None };
            if let Some(submission) = submission {
                recovered = self.admit(scheduler, submission)?;
            } else {
                self.operate(scheduler, Operation::Poll)?;
            }
        }
        if !ready && self.background_network_active() { self.operate(scheduler, Operation::Control)?; }
        supervisor.with(|state| {
            let owned = self.owned.as_mut().ok_or(Failed)?;
            let mut flushed = owned.engine.flush(state, 32).map_err(|_| Failed)?;
            if let Some((standby, _)) = &mut owned.secondary {
                let other = standby.flush(state, 64 - flushed.published).map_err(|_| Failed)?;
                flushed.published += other.published;
                flushed.blocked |= other.blocked;
            }
            flushed.published += recovered;
            Ok(flushed)
        })
    }
    pub(crate) fn drive_ws(&mut self, scheduler: &Scheduler<'_, ClockIrq<'_>>,
        action: Option<(u64, WsAction)>, capacity: usize) -> Result<Vec<(u64, WsOutput)>, Failed> {
        let mut events = core::mem::take(&mut self.ws_failures);
        let state = self.owned.as_mut().ok_or(Failed)?;
        if action.is_none() && (capacity == 0 || state.ws_primary.is_empty() && state.ws_secondary.is_empty()) {
            return Ok(events);
        }
        let mut owned = self.owned.take().ok_or(Failed)?;
        let now = self.host.now_ns() / 1_000_000;
        let (clock, tls, entropy) = (self.clock, self.tls, self.random);
        let (owned, events) = crate::native_operation::run_owned(scheduler, move || {
            if let Some((id, action)) = action {
                if let WsAction::Start(work) = action {
                    match owned.engine.submit_ws(work, Some((clock, tls)), entropy, now) {
                        Ok(key) => owned.ws_primary.push((id, key)),
                        Err(error) => ws_failure(&mut events, id, error),
                    }
                } else {
                    let route = if owned.ws_primary.iter().any(|(i, _)| *i == id) {
                        Some((&mut owned.engine, &mut owned.ws_primary))
                    } else { owned.secondary.as_mut().map(|(e, _)| (e, &mut owned.ws_secondary)) };
                    if let Some((engine, routes)) = route
                        && let Some(index) = routes.iter().position(|(i, _)| *i == id) {
                        let key = routes[index].1;
                        let result = match action {
                            WsAction::Decide(allowed) => engine.decide_ws_destination(key, allowed),
                            WsAction::Command(command) => engine.ws_command(key, command, now),
                            WsAction::Cancel => { engine.cancel_ws(key); routes[index].0 = 0; Ok(()) }
                            WsAction::Start(_) => unreachable!(),
                        };
                        if let Err(error) = result {
                            engine.cancel_ws(key);
                            routes[index].0 = 0;
                            ws_failure(&mut events, id, error);
                        }
                    }
                }
            }
            let mut drain = |engine: &mut Engine, routes: &mut Vec<(u64, WsId)>| {
                while events.len() < capacity {
                    let Some((key, output)) = engine.take_ws_output() else { break; };
                    if let Some(index) = routes.iter().position(|(_, k)| *k == key) {
                        let id = routes[index].0;
                        if matches!(output, WsOutput::Event(WsEvent::Closed { .. })) { routes.swap_remove(index); }
                        if id != 0 { events.push((id, output)); }
                    }
                }
            };
            drain(&mut owned.engine, &mut owned.ws_primary);
            if let Some((engine, _)) = &mut owned.secondary { drain(engine, &mut owned.ws_secondary); }
            (owned, events)
        }).map_err(|_| Failed)?;
        self.owned = Some(owned);
        Ok(events)
    }

    pub(crate) fn probe_fail_next(&mut self) { self.fail_next = true; }
    pub(crate) fn probe_state(&self) -> Option<(usize, usize, usize)> {
        self.owned.as_ref().map(|o| (o.engine.active(), o.engine.pending(), o.engine.live()))
    }
    pub(crate) fn background_network_active(&mut self) -> bool { self.owned.as_mut().is_some_and(|o| {
        if o.secondary.is_some()
            || crate::win64_winsock::has_pending_network_work()
            || crate::linux_runtime::has_pending_network_work()
        { return true; }
        o.engine.network_mut().needs_background_poll()
    }) }
    pub(crate) fn quiescent(&self) -> bool { self.owned.as_ref().is_some_and(|o| o.idle()) }
    pub(crate) fn poll_at(&self) -> Option<u64> { self.owned.as_ref().and_then(|o| o.poll_at) }
    pub(crate) fn prepare_wait(&mut self, arm: bool) -> Result<bool, Failed> {
        let result = self.owned.as_mut().ok_or(Failed)?.net.prepare_wait(arm).map_err(|_| Failed);
        if result.is_err() { drop(self.owned.take()); self.supervisor.with(|state| state.fail()); }
        result
    }

}

impl Drop for Worker {
    fn drop(&mut self) {
        // Includes timeout, failed initialization after construction and caller
        // teardown. Accepted requests never depend on the caller remembering
        // a second cleanup call. No Supervisor lock spans owner destruction.
        drop(self.owned.take());
        self.supervisor.with(|state| state.fail());
    }
}

fn ws_failure(events: &mut Vec<(u64, WsOutput)>, id: u64, error: WsError) {
    events.push((id, WsOutput::Event(WsEvent::Error(error))));
    events.push((id, WsOutput::Event(WsEvent::Closed { code: 1006, reason: Default::default(), clean: false })));
}
