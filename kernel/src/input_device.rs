//! Native modern virtio input API, backed by the shared retained transport.
// Preserve the focused scalar-test entry points as aliases of the shared code.
#[cfg(test)]
#[path = "virtio_device.rs"]
mod shared;
#[cfg(test)]
pub(crate) use shared::{interrupts_disabled, queue_read, queue_write};

#[cfg(not(test))]
pub use native::{NativeInput, initialize};
#[cfg(not(test))]
mod native {
    use crate::{
        acpi_host::BootstrapHost,
        boot_launch::Verified,
        frame_owner::Frames,
        pci_device::Device,
        virtio_device::{Backend, Mask, prepare},
    };
    use aluminos_acpi::pci::Interpreter;
    use aluminos_input::{Capabilities, InputSink, InputSource, Led};
    use aluminos_virtio::{Error, input::Driver};

    /// Sole boot-thread entry, retaining genuine owners on error and success.
    pub fn initialize(
        host: &'static BootstrapHost,
        device: Device<'static>,
        frames: &'static Frames,
        interpreter: &'static Interpreter<'static>,
        launch: &Verified,
    ) -> Result<NativeInput, Error> {
        if !device.belongs_to(host) {
            return Err(Error::Backend);
        }
        let _mask = Mask::new(host);
        let backend = prepare(host, device, frames, interpreter, launch)?;
        #[cfg(feature="test-smp-host")]
        let irq_source=Some(backend.service_source()?);
        Driver::initialize(backend, 100_000).map(|driver| NativeInput { driver,
            #[cfg(feature="test-smp-host")] host,
            #[cfg(feature="test-smp-host")] irq_source,
            #[cfg(feature="test-smp-host")] irq_route:None })
    }

    /// No backend/queue escape or shutdown/reclaim operation is exposed.
    pub struct NativeInput {
        driver: Driver<Backend, 64>,
        #[cfg(feature="test-smp-host")]
        host: &'static BootstrapHost,
        #[cfg(feature="test-smp-host")]
        irq_source: Option<crate::arch::irq_boot::ServiceSource>,
        #[cfg(feature="test-smp-host")]
        irq_route: Option<crate::arch::irq_boot::ServiceRoute>,
    }
    #[cfg(feature="test-smp-host")]
    #[derive(Debug)]
    pub(crate) enum IrqPrepareError {
        State,
        Route(crate::arch::runtime::Error),
        Device(Error),
    }
    #[cfg(feature="test-smp-host")]
    impl NativeInput {
        /// Bootstrap only; the Host authenticates this device's own ITS source
        /// against the retained controller. Failure retains all driver owners.
        pub(crate) fn prepare_irq(&mut self) -> Result<(usize,u32),IrqPrepareError> {
            let _mask=Mask::new(self.host);
            if self.irq_route.is_some() {return Err(IrqPrepareError::State);}
            let source=self.irq_source.take().ok_or(IrqPrepareError::State)?;
            let route=crate::arch::irq_boot::add_service_irq(self.host,source).map_err(IrqPrepareError::Route)?;
            let identity=(route.notification.home(),route.notification.id());
            self.driver.enable_interrupts(&route).map_err(IrqPrepareError::Device)?;
            self.irq_route=Some(route);
            Ok(identity)
        }
        pub(crate) fn irq(&self) -> Option<crate::arch::smp::ServiceIrq> {
            self.irq_route.as_ref().map(|route|route.notification)
        }
        pub(crate) fn prepare_wait(&mut self,arm:bool) -> Result<bool,Error> {
            let _mask=Mask::new(self.host);
            self.driver.prepare_wait(arm)
        }
    }
    impl InputSource for NativeInput {
        fn capabilities(&self) -> Capabilities {
            self.driver.capabilities()
        }
        fn poll(
            &mut self,
            budget: usize,
            sink: &mut dyn InputSink,
        ) -> Result<usize, aluminos_input::Error> {
            self.driver.poll(budget.min(256), sink)
        }
        fn set_led(&mut self, led: Led, enabled: bool) -> Result<(), aluminos_input::Error> {
            self.driver.set_led(led, enabled)
        }
    }
}
