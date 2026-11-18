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
struct Clock { home: usize, host: &'static BootstrapHost, clock: board::network::Clock }
impl core::fmt::Debug for Clock {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result { f.write_str("NativeHttpClock") }
}
impl TimeSource for Clock {
    fn unix_time(&self) -> Option<u64> {
        if !admitted(self.home) { return None; }
        self.clock.read(self.host.now_ns()).map(|(seconds, _)| seconds)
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
    #[cfg(all(feature="test-input",feature="native-smp"))]
    Usb{device:crate::usb_network::Device,home:usize},
}
impl From<FixedNet> for Net{fn from(net:FixedNet)->Self{Self::Virtio(net)}}
impl Net{
    fn home(&self)->usize{match self{Self::Virtio(n)=>n.home(),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{home,..}=>*home}}
    fn check_home(&self)->bool{match self{Self::Virtio(n)=>n.check_home(),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{home,..}=>crate::arch::runtime::current_cpu_index()==Some(*home)}}
    fn prepare_wait(&mut self,arm:bool)->Result<bool,aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.prepare_wait(arm),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{device,..}=>if arm{device.prepare_wait()}else{Ok(false)}}
    }
}
impl aluminos_net::NetworkDevice for Net{
    fn mac_address(&self)->aluminos_net::MacAddress{match self{Self::Virtio(n)=>n.mac_address(),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{device,..}=>device.mac_address()}}
    fn transmit(&mut self,frame:aluminos_net::FrameRef<'_>)->Result<(),aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.transmit(frame),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{device,..}=>device.transmit(frame)}
    }
    fn poll(&mut self,budget:usize,sink:&mut dyn aluminos_net::FrameSink)->Result<usize,aluminos_net::Error>{
        if !self.check_home(){return Err(aluminos_net::Error::Device);}
        match self{Self::Virtio(n)=>n.poll(budget,sink),#[cfg(all(feature="test-input",feature="native-smp"))]Self::Usb{device,..}=>device.poll(budget,sink)}
    }
}
struct Owned {
    engine: Engine, net: Net,
    poll_at: Option<u64>,
    #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
    _witness: Witness,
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
enum Operation { Admit(Submission), Cancel(Key), Pause(Key, bool), Poll,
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
        net: impl Into<Net>, config: aluminos_network::Config, stamp: u64,
        supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>) -> Result<Self, Failed> {
        let result = Self::construct(scheduler, host, net.into(), config, stamp, supervisor.clone());
        if result.is_err() { supervisor.with(|state| state.fail()); }
        result
    }
    fn construct(scheduler: &Scheduler<'_, ClockIrq<'_>>, host: &'static BootstrapHost,
        net: Net, config: aluminos_network::Config, stamp: u64,
        supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>) -> Result<Self, Failed> {
        if !net.check_home() { return Err(Failed); }
        let home = net.home();
        let clock = board::network::Clock::new(stamp, host.now_ns()).ok_or(Failed)?;
        // One immutable retained TLS capability per component lifetime. No old
        // Manager/session can use it after failure; neither callback mutates it.
        let clock = Box::leak(Box::new(Clock { home, host, clock }));
        let random = Box::leak(Box::new(Random { home }));
        let tls = Box::leak(Box::new(Runtime::new(random)));
        let now = host.now_ns() / 1_000_000;
        let owned = crate::native_operation::run_owned(scheduler, move || {
            let network = match &net {
                Net::Virtio(_) => aluminos_network::Network::new(config, &net, now),
                #[cfg(all(feature="test-input",feature="native-smp"))]
                Net::Usb { .. } => aluminos_network::Network::new_dhcp(config, &net, now),
            }.map_err(|_| Failed)?;
            Ok(Owned { engine: Engine::new(network), net, poll_at: Some(now),
                #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))] _witness: Witness(host),
            })
        });
        #[cfg(all(feature="test-input",feature="native-smp"))]
        crate::usb_network::flush_notifications();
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
        let clock = self.clock;
        let tls = self.tls;
        let now = self.host.now_ns() / 1_000_000;
        let result = crate::native_operation::run_owned(scheduler, move || {
            match operation {
                Operation::Admit(submission) => owned.engine.accept(submission, clock, tls, now),
                Operation::Cancel(key) => owned.engine.cancel(key),
                Operation::Pause(key, paused) => owned.engine.pause_response(key, paused),
                Operation::Poll => owned.engine.poll(&mut owned.net, now),
                #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
                Operation::Panic => {
                    panic!("injected real HTTP owner failure");
                }
            }.map_err(|_| Failed)?;
            owned.poll_at = owned.engine.poll_at(now).map_err(|_| Failed)?;
            Ok(owned)
        });
        #[cfg(all(feature="test-input",feature="native-smp"))]
        crate::usb_network::flush_notifications();
        let result=result.map_err(|_| Failed)?;
        self.owned = Some(result?);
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
            let submission = supervisor.with(|state| state.take_work());
            let operation = submission.map_or(Operation::Poll, Operation::Admit);
            self.operate(scheduler, operation)?;
        }
        supervisor.with(|state| self.owned.as_mut().ok_or(Failed)?.engine.flush(state, 64).map_err(|_| Failed))
    }
    #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
    pub(crate) fn probe_fail_next(&mut self) { self.fail_next = true; }
    #[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
    pub(crate) fn probe_state(&self) -> Option<(usize, usize, usize)> {
        self.owned.as_ref().map(|o| (o.engine.active(), o.engine.pending(), o.engine.live()))
    }
    pub(crate) fn quiescent(&self) -> bool { self.owned.as_ref().is_some_and(|o| o.engine.active() == 0 && o.engine.pending() == 0) }
    pub(crate) fn poll_at(&self) -> Option<u64> { self.owned.as_ref().and_then(|o| o.poll_at) }
    pub(crate) fn prepare_wait(&mut self, arm: bool) -> Result<bool, Failed> {
        let result = self.owned.as_mut().ok_or(Failed)?.net.prepare_wait(arm).map_err(|_| Failed);
        if result.is_err() { drop(self.owned.take()); self.supervisor.with(|state| state.fail()); }
        result
    }
    pub(crate) fn finish(mut self) -> Result<Net, Failed> {
        if crate::arch::runtime::current_cpu_index() != Some(self.clock.home) { return Err(Failed); }
        let owned = self.owned.take().ok_or(Failed)?;
        if owned.engine.active() != 0 || owned.engine.pending() != 0 { return Err(Failed); }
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
