//! Native bounded polling Ethernet using the accepted shared PCI/DMA transport.
//! No raw buffer escape, reclaim, socket ABI or network admission shortcut.
#[cfg(not(test))]
pub use native::{NativeNet, initialize};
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
        let backend = prepare(host, device, frames, interpreter, launch)?;
        Driver::initialize(backend, 100_000).map(|driver| NativeNet { host, driver })
    }

    /// Bounded queue owner; no shutdown/reclamation or transport escape API.
    pub struct NativeNet {
        host: &'static BootstrapHost,
        driver: Driver<Backend, 64>,
    }
    impl NativeNet {
        pub fn diagnostic(&self) -> [u64; 3] { self.driver.diagnostic() }
    }
    impl NetworkDevice for NativeNet {
        fn mac_address(&self) -> MacAddress {
            self.driver.mac_address()
        }
        fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), aluminos_net::Error> {
            let _mask = Mask::new(self.host);
            self.driver.transmit(frame)
        }
        fn poll(
            &mut self,
            budget: usize,
            sink: &mut dyn FrameSink,
        ) -> Result<usize, aluminos_net::Error> {
            // The callback may retain a CPU frame by allocating; keep the existing
            // bootstrap allocator's IRQ exclusion for the complete callback scope.
            let _mask = Mask::new(self.host);
            self.driver.poll(budget.min(256), sink)
        }
    }
}
