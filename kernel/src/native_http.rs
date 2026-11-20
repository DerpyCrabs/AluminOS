//! Fixed-home native Manager owner, independent of foreign browser callbacks.
#![forbid(unsafe_code)]
use alloc::{boxed::Box, sync::Arc, rc::Rc};
use aluminos_acpi::host::Host;
use aluminos_http::{engine::{Engine, Flushed}, worker::{Submission, Supervisor, Terminal, Key}};
use aluminos_scheduler::Scheduler;
use aluminos_tls::{Entropy, EntropyError, Runtime, TimeSource};
use crate::{acpi_host::BootstrapHost, board, net_device::FixedNet, thread_runtime::ClockIrq};

fn admitted(home: usize) -> bool {
    crate::arch::runtime::current_cpu_index() == Some(home)
        && crate::native_operation::active() && crate::arch::runtime::host_mask_depth() == 0
}
struct Clock { home: usize, host: &'static BootstrapHost, read_time: Box<dyn Fn(u64) -> Option<u64> + Send + Sync> }
impl core::fmt::Debug for Clock {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result { f.write_str("NativeHttpClock") }
}
impl TimeSource for Clock {
    fn unix_time(&self) -> Option<u64> {
        if !admitted(self.home) { return None; }
        (self.read_time)(self.host.now_ns())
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
pub(crate) enum Net {
    Virtio(FixedNet),
    #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
    Wifi { device: aluminos_usb::ethernet::channel::Client, home: usize, network:Option<Box<aluminos_network::Network>> },
    #[cfg(all(feature="test-input",feature="native-smp"))]
    Usb{device:crate::usb_network::Device,home:usize},
}
impl From<FixedNet> for Net{fn from(net:FixedNet)->Self{Self::Virtio(net)}}
impl Net{
    fn start_network(&mut self,config:aluminos_network::Config,now:u64)->Result<aluminos_network::Network,Failed> {
        #[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]
        if let Self::Wifi {network,..}=self && let Some(network)=network.take() {
            return Ok(*network);
        }
        let mut network = match self {
            #[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]
            Net::Wifi { .. } => aluminos_network::Network::new_dhcp(config, self, now),
            Net::Virtio(_) => aluminos_network::Network::new(config, self, now),
            #[cfg(all(feature="test-input",feature="native-smp"))]
            Net::Usb { .. } => aluminos_network::Network::new_dhcp(config, self, now),
        }.map_err(|_| Failed)?;
        #[cfg(feature="test-network")]
        crate::remote_control::attach(&mut network);
        Ok(network)
    }
    fn home(&self)->usize{match self{Self::Virtio(n)=>n.home(),#[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]Self::Wifi{home,..}=>*home,#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{home,..}=>*home}}
    fn check_home(&self)->bool{match self{Self::Virtio(n)=>n.check_home(),#[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]Self::Wifi{home,..}=>crate::arch::runtime::current_cpu_index()==Some(*home),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{home,..}=>crate::arch::runtime::current_cpu_index()==Some(*home)}}
    fn prepare_wait(&mut self,arm:bool)->Result<bool,aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.prepare_wait(arm),#[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]Self::Wifi{device,..}=>if arm{device.prepare_wait()}else{Ok(false)},#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{device,..}=>if arm{device.prepare_wait()}else{Ok(false)}}
    }
}
impl aluminos_net::NetworkDevice for Net{
    fn mac_address(&self)->aluminos_net::MacAddress{match self{Self::Virtio(n)=>n.mac_address(),#[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]Self::Wifi{device,..}=>device.mac_address(),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{device,..}=>device.mac_address()}}
    fn transmit(&mut self,frame:aluminos_net::FrameRef<'_>)->Result<(),aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.transmit(frame),#[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]Self::Wifi{device,..}=>device.transmit(frame),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{device,..}=>device.transmit(frame)}
    }
    fn poll(&mut self,budget:usize,sink:&mut dyn aluminos_net::FrameSink)->Result<usize,aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.poll(budget,sink),#[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]Self::Wifi{device,..}=>device.poll(budget,sink),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{device,..}=>device.poll(budget,sink)}
    }
}
struct Owned {
    engine: Engine, net: Net,
    #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
    secondary: Option<(Engine, Net)>,
    #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
    paths: [aluminos_network::reachability::Reachability; 2],
    #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
    target: Option<(alloc::string::String, u16, [u8;4])>,
    #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
    comparing: bool,
    #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
    config: aluminos_network::Config,

    poll_at: Option<u64>,
    #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
    _witness: Witness,
}
impl Owned {
    fn idle(&self) -> bool {
        #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
        if self.secondary.as_ref().is_some_and(|(e, _)| e.active() != 0 || e.pending() != 0) { return false; }
        self.engine.active() == 0 && self.engine.pending() == 0
    }
}
#[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
struct Witness(&'static BootstrapHost);
#[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
impl Drop for Witness {
    fn drop(&mut self) {
        #[cfg(feature="test-smp-foreign")] crate::smp_http_probe::owner_destroyed(self.0);
        #[cfg(feature="test-smp-browser-owner")] crate::browser_http_probe::owner_destroyed(self.0);
    }
}
enum Operation {
    #[cfg(feature="test-browser-smp")] Control, Admit(Submission), Cancel(Key), Pause(Key, bool), Poll,
    #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))] Panic,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Failed;
/// An explicit home loop supplies scheduling and wakeups. No lock or Supervisor
/// enters the recoverable scope; it only receives post-destruction failure.
pub(crate) struct Worker {
    owned: Option<Owned>,
    clock: &'static Clock,
    tls: &'static Runtime,
    host: &'static BootstrapHost,
    supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>,
    _affine: core::marker::PhantomData<Rc<()>>,
    #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))] fail_next: bool,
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
                #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
                secondary: None,
    #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
                paths: Default::default(),
    #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
                target: None,
    #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
                comparing: false,
                #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
                config,
                #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))] _witness: Witness(host),
            })
        });
        #[cfg(all(feature="test-input",feature="native-smp"))]
        crate::usb_network::flush_notifications();
        #[cfg(feature="test-input")]
        crate::usb_device::flush_owner_wakes();
        #[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]
        crate::wifi_network::flush();
        let owned=owned.map_err(|_| Failed)??;
        Ok(Self { owned: Some(owned), clock, tls, host, supervisor, _affine: core::marker::PhantomData,
            #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))] fail_next: false,
        })
    }
    fn operate(&mut self, scheduler: &Scheduler<'_, ClockIrq<'_>>, operation: Operation) -> Result<(), Failed> {
        let mut owned = self.owned.take().ok_or(Failed)?;
        #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
        if matches!(&operation, Operation::Panic) {
            // Prerequisite rejection must not be caught as the injected panic.
            // No boundary is active here; a false premise terminates the test.
            if owned.engine.live() != 1 { crate::component_runtime::fatal("HTTP panic needs live Manager"); }
            #[cfg(feature="test-smp-foreign")]
            if owned.engine.pending() == 0 { crate::component_runtime::fatal("HTTP panic needs pending output"); }
        }
        let previous_address = owned.engine.network_mut().ipv4_configuration().map(|c|c.address);
        let clock = self.clock;
        let tls = self.tls;
        let now = self.host.now_ns() / 1_000_000;
        let result = crate::native_operation::run_owned(scheduler, move || {
            #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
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
                if has_alternate && (!has_primary || prefer_alternate) && standby.ready() {
                    core::mem::swap(&mut owned.engine, standby);
                    core::mem::swap(&mut owned.net, device);
                    owned.paths.swap(0, 1);
                    crate::application_runtime::record(format_args!("default route changed wifi={} reachable={:?}",
                        matches!(owned.net, Net::Wifi { .. }), owned.paths[0].reachable()));
                }
                Ok(next.into_iter().chain(standby.poll_at(now).map_err(|_| Failed)?).min())
            })()?;
            let mut engine = &mut owned.engine;
            #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
            if let Operation::Cancel(key) | Operation::Pause(key, _) = &operation {
                if let Some((standby, _)) = &mut owned.secondary {
                    if standby.owns(*key) { engine = standby; }
                }
            }
            match operation {
                Operation::Admit(submission) => engine.accept(submission, clock, tls, now),
                Operation::Cancel(key) => engine.cancel(key),
                Operation::Pause(key, paused) => engine.pause_response(key, paused),
                #[cfg(feature="test-browser-smp")]
                Operation::Control => owned.engine.network_mut().poll(&mut owned.net, now).map_err(|_| aluminos_http::engine::Error::Failed),
                Operation::Poll => owned.engine.poll(&mut owned.net, now),
                #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
                Operation::Panic => {
                    panic!("injected real HTTP owner failure");
                }
            }.map_err(|_| Failed)?;
            owned.poll_at = owned.engine.poll_at(now).map_err(|_| Failed)?;
            if owned.engine.network_mut().needs_background_poll() {
                let next = owned.engine.network_mut().poll_at(now).map_err(|_| Failed)?;
                owned.poll_at = owned.poll_at.into_iter().chain(next).min();
            }
            #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
            { owned.poll_at = owned.poll_at.into_iter().chain(secondary_deadline).min(); }
            Ok(owned)
        });
        #[cfg(all(feature="test-input",feature="native-smp"))]
        crate::usb_network::flush_notifications();
        #[cfg(feature="test-input")]
        crate::usb_device::flush_owner_wakes();
        #[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]
        crate::wifi_network::flush();
        let result=result.map_err(|_| Failed)?;
        let mut owned = result?;
        let config = owned.engine.network_mut().ipv4_configuration();
        if previous_address != config.map(|c| c.address) {
            crate::application_runtime::record(format_args!("network IPv4 lease {:?}", config.map(|c| (c.address, c.prefix_len, c.gateway))));
        }
        self.owned = Some(owned);
        Ok(())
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
        #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
        if self.fail_next { return self.operate(scheduler, Operation::Panic).map(|_| Flushed::default()); }
        let cancel = supervisor.with(|state| state.cancellation());
        if let Some(key) = cancel {
            self.operate(scheduler, Operation::Cancel(key))?;
            supervisor.with(|state| state.worker_finished(key, Terminal::Cancelled));
        }
        while let Some((key, paused)) = supervisor.with(|state| state.take_response_control()) {
            self.operate(scheduler, Operation::Pause(key, paused))?;
        }
        let ready = self.owned.as_ref().ok_or(Failed)?.engine.ready();
        if ready {
            #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
            let allow = {
                let owned = self.owned.as_mut().ok_or(Failed)?;
                let target = if owned.target.is_none() {
                    supervisor.with(|s| s.next_dns_target())
                } else { None };
                let discovered = target.is_some();
                if discovered { owned.target = target; }
                !owned.comparing && !(discovered && owned.secondary.is_some())
            };
            #[cfg(not(all(feature="test-browser-shell", feature="test-browser-smp")))]
            let allow = true;
            let submission = if allow { supervisor.with(|state| state.take_work()) } else { None };
            let operation = submission.map_or(Operation::Poll, Operation::Admit);
            self.operate(scheduler, operation)?;
        }
        #[cfg(feature="test-browser-smp")]
        if !ready && self.background_network_active() { self.operate(scheduler, Operation::Control)?; }
        supervisor.with(|state| {
            let owned = self.owned.as_mut().ok_or(Failed)?;
            let mut flushed = owned.engine.flush(state, 32).map_err(|_| Failed)?;
            #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
            if let Some((standby, _)) = &mut owned.secondary {
                let other = standby.flush(state, 64 - flushed.published).map_err(|_| Failed)?;
                flushed.published += other.published;
                flushed.blocked |= other.blocked;
            }
            Ok(flushed)
        })
    }
    #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
    pub(crate) fn probe_fail_next(&mut self) { self.fail_next = true; }
    #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
    pub(crate) fn probe_state(&self) -> Option<(usize, usize, usize)> {
        self.owned.as_ref().map(|o| (o.engine.active(), o.engine.pending(), o.engine.live()))
    }
    #[cfg(feature="test-browser-smp")]
    pub(crate) fn background_network_active(&mut self) -> bool { self.owned.as_mut().is_some_and(|o| {
        #[cfg(all(feature="test-browser-shell", feature="test-browser-smp"))]
        if o.secondary.is_some() { return true; }
        o.engine.network_mut().needs_background_poll()
    }) }
    pub(crate) fn quiescent(&self) -> bool { self.owned.as_ref().is_some_and(|o| o.idle()) }
    pub(crate) fn poll_at(&self) -> Option<u64> { self.owned.as_ref().and_then(|o| o.poll_at) }
    pub(crate) fn prepare_wait(&mut self, arm: bool) -> Result<bool, Failed> {
        let result = self.owned.as_mut().ok_or(Failed)?.net.prepare_wait(arm).map_err(|_| Failed);
        if result.is_err() { drop(self.owned.take()); self.supervisor.with(|state| state.fail()); }
        result
    }
    pub(crate) fn finish(mut self) -> Result<Net, Failed> {
        if crate::arch::runtime::current_cpu_index() != Some(self.clock.home) { return Err(Failed); }
        let owned = self.owned.take().ok_or(Failed)?;
        if !owned.idle() { return Err(Failed); }
        let Owned { engine, net, .. } = owned;
        drop(engine);
        Ok(net)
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
