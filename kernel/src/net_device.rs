//! Native bounded polling Ethernet using the accepted shared PCI/DMA transport.
//! No raw buffer escape, reclaim, socket ABI or network admission shortcut.
#[cfg(not(test))]
pub use native::{NativeNet, initialize};
#[cfg(not(test))]
pub(crate) use native::FixedNet;
#[cfg(not(test))]
mod native {
    use crate::{
        acpi_host::{BootstrapHost, RuntimeDevice},
        boot_launch::Verified,
        frame_owner::Frames,
        pci_device::Device,
        virtio_device::{Backend, Mask, prepare},
    };
    use alloc::sync::Arc;
    use aluminos_acpi::pci::Interpreter;
    use aluminos_net::{FrameRef, FrameSink, MacAddress, NetworkDevice};
    use aluminos_virtio::{Error, net::Driver};

    /// Device must come from genuine native admission. Firmware-active devices
    /// require claim_network's distinct proof first; this cannot mint that proof.
    /// Sole boot-thread entry; every borrowed authority is retained permanently.
    pub fn initialize(
        host: &'static BootstrapHost,
        device: Device<'static>,
        frames: &'static Frames,
        interpreter: &'static Interpreter<'static>,
        launch: &Verified,
    ) -> Result<NativeNet, Error> {
        if !device.belongs_to(host) {
            return Err(Error::Backend);
        }
        let _mask = Mask::new(host);
        let mut backend = prepare(host, device, frames, interpreter, launch)?;
        let runtime = backend.runtime_candidate()?;
        let irq_source=Some(backend.service_source()?);
        Driver::initialize(backend, 100_000).map(|driver| NativeNet { host, driver, runtime,
            irq_source,
            irq_route:None })
    }

    /// Bounded queue owner; no shutdown/reclamation or transport escape API.
    pub struct NativeNet {
        host: &'static BootstrapHost,
        driver: Driver<Backend, 256>,
        runtime: Arc<RuntimeDevice>,
        irq_source: Option<crate::arch::irq_boot::ServiceSource>,
        irq_route: Option<crate::arch::irq_boot::ServiceRoute>,
    }
    #[allow(dead_code, reason = "The derived Debug implementation reports the full native failure payload")]
    #[derive(Debug)]
    pub(crate) enum IrqPrepareError {
        State,
        Mapping(aluminos_acpi::host::HostError),
        Destination(aluminos_acpi::host::HostError),
        Route(crate::arch::runtime::Error),
        Device(aluminos_net::Error),
    }
    impl NativeNet {
        pub(crate) fn prepare_irq(&mut self, destination: crate::arch::smp::ServiceDestination,
            frames: &'static Frames) -> Result<(usize,u32), IrqPrepareError> {
            let _mask=Mask::new(self.host);
            let result=(|| {
            if !self.runtime.boot() || self.irq_route.is_some() { return Err(IrqPrepareError::State); }
            let source=self.irq_source.take().ok_or(IrqPrepareError::State)?;
            let route=crate::arch::irq_boot::prepare_service_irq(self.host,source,destination,frames).map_err(IrqPrepareError::Route)?;
            let identity=(route.notification.home(),route.notification.id());
            self.driver.enable_interrupts(&route).map_err(IrqPrepareError::Device)?;
            self.irq_route=Some(route);
            Ok(identity)
            })();
            if result.is_err() { self.runtime.quarantine(); }
            result
        }
        /// One-way transfer of the initialized polling device. No reset/reclaim
        /// or affine transport access survives on the returned private wrapper.
        pub(crate) fn into_fixed(self, home: usize) -> Result<FixedNet, Error> {
            let _mask = Mask::new(self.host);
            if self.irq_route.as_ref().is_some_and(|r|r.notification.home()!=home) {
                self.runtime.quarantine();
                return Err(Error::Backend);
            }
            if self.runtime.transfer(home).is_err() {
                self.runtime.quarantine();
                return Err(Error::Backend);
            }
            Ok(FixedNet { net: self, home })
        }
        pub fn diagnostic(&self) -> [u64; 3] { self.driver.diagnostic() }
        pub(crate) fn irq(&self) -> Option<crate::arch::smp::ServiceIrq> {
            self.irq_route.as_ref().map(|r| r.notification)
        }
    }
    /// Exclusively owned runtime network authority. Private affine fields keep
    /// this !Sync. Sending is allowed; use on any CPU except its selected home is denied.
    pub(crate) struct FixedNet { net: NativeNet, home: usize }
    // SAFETY (ADR0118): construction consumes the sole initialized NativeNet,
    // revokes CPU0 config/BAR/DMA authority, and release-publishes the selected home. Only
    // these NetworkDevice methods can enter Driver; they check home before all
    // queue accesses. Backend thereafter uses immutable retained BAR leases and
    // never dereferences Device/Domain/Host State. DeviceBuffer scalar methods
    // do not dereference Domain; published Pages and Backend/Bars are permanently
    // retained by ManuallyDrop. Drop below only poisons the atomic lease; Driver
    // field drop cannot reclaim DMA or invoke affine owners. No reset, transport,
    // queue memory, mutable alias or driver reference escapes this wrapper.
    unsafe impl Send for FixedNet {}
    impl FixedNet {
        pub(crate) fn home(&self) -> usize { self.home }
        pub(crate) fn check_home(&self) -> bool { self.net.runtime.check().is_ok() }
        pub(crate) fn probe_drop_denied() -> bool { DROP_DENIED.load(core::sync::atomic::Ordering::Acquire) }
        pub(crate) fn probe_revoked(&self) -> bool { self.net.runtime.probe_revoked() }
        pub(crate) fn diagnostic(&self) -> [u64; 3] { self.net.driver.diagnostic() }
        pub(crate) fn prepare_wait(&mut self, arm: bool) -> Result<bool, aluminos_net::Error> {
            self.net.runtime.check().map_err(|_| aluminos_net::Error::Device)?;
            let _mask = Mask::new(self.net.host);
            let result = self.net.driver.prepare_wait(arm);
            if result.is_err() { self.net.runtime.quarantine(); }
            result
        }
    }
    static DROP_DENIED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    impl Drop for FixedNet {
        fn drop(&mut self) {
            self.net.runtime.quarantine();
            if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpForeign {
                struct Sink(bool);
                impl FrameSink for Sink { fn receive(&mut self, _: FrameRef<'_>) { self.0 = true; } }
                let before = self.diagnostic();
                let mut sink = Sink(false);
                let denied = self.poll(1, &mut sink) == Err(aluminos_net::Error::Device)
                    && self.transmit(FrameRef::new(&[0; 14]).expect("frame size")) == Err(aluminos_net::Error::Device)
                    && self.diagnostic() == before && !sink.0;
                DROP_DENIED.store(denied, core::sync::atomic::Ordering::Release);
            }
        }
    }
    impl NetworkDevice for FixedNet {
        fn mac_address(&self) -> MacAddress { self.net.driver.mac_address() }
        fn checksum_offload(&self) -> aluminos_net::ChecksumOffload { self.net.driver.checksum_offload() }
        fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), aluminos_net::Error> {
            self.net.runtime.check().map_err(|_| aluminos_net::Error::Device)?;
            let result = self.net.transmit(frame);
            if result.is_err() && result != Err(aluminos_net::Error::Busy) {
                self.net.runtime.quarantine();
            }
            result
        }
        fn transmit_more(&mut self, frame: FrameRef<'_>, more: bool) -> Result<(), aluminos_net::Error> {
            self.net.runtime.check().map_err(|_| aluminos_net::Error::Device)?;
            let result = self.net.transmit_more(frame, more);
            if result.is_err() && result != Err(aluminos_net::Error::Busy) {
                self.net.runtime.quarantine();
            }
            result
        }
        fn flush_tx(&mut self) -> Result<(), aluminos_net::Error> {
            self.net.runtime.check().map_err(|_| aluminos_net::Error::Device)?;
            let result = self.net.flush_tx();
            if result.is_err() && result != Err(aluminos_net::Error::Busy) {
                self.net.runtime.quarantine();
            }
            result
        }
        fn poll(&mut self, budget: usize, sink: &mut dyn FrameSink)
            -> Result<usize, aluminos_net::Error> {
            self.net.runtime.check().map_err(|_| aluminos_net::Error::Device)?;
            let result = self.net.poll(budget, sink);
            if result.is_err() && result != Err(aluminos_net::Error::Busy) {
                self.net.runtime.quarantine();
            }
            result
        }
    }
    impl NetworkDevice for NativeNet {
        fn mac_address(&self) -> MacAddress {
            self.driver.mac_address()
        }
        fn checksum_offload(&self) -> aluminos_net::ChecksumOffload {
            self.driver.checksum_offload()
        }
        fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), aluminos_net::Error> {
            let _mask = Mask::new(self.host);
            self.driver.transmit(frame)
        }
        fn transmit_more(&mut self, frame: FrameRef<'_>, more: bool) -> Result<(), aluminos_net::Error> {
            let _mask = Mask::new(self.host);
            self.driver.transmit_more(frame, more)
        }
        fn flush_tx(&mut self) -> Result<(), aluminos_net::Error> {
            let _mask = Mask::new(self.host);
            self.driver.flush_tx()
        }
        fn poll(
            &mut self,
            budget: usize,
            sink: &mut dyn FrameSink,
        ) -> Result<usize, aluminos_net::Error> {
            // The callback may retain a CPU frame by allocating; keep the existing
            // bootstrap allocator's IRQ exclusion for the complete callback scope.
            let _mask = Mask::new(self.host);
            self.driver.poll(budget.min(512), sink)
        }
    }
}
