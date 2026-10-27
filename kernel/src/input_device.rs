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
        Driver::initialize(backend, 100_000).map(|driver| NativeInput { driver })
    }

    /// No backend/queue escape or shutdown/reclaim operation is exposed.
    pub struct NativeInput {
        driver: Driver<Backend, 64>,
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
