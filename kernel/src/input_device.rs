//! Native virtio and USB input, backed by retained PCI/DMA ownership.
// Preserve the focused scalar-test entry points as aliases of the shared code.
#[cfg(test)]
#[path = "virtio_device.rs"]
mod shared;
#[cfg(test)]
pub(crate) use shared::{interrupts_disabled, queue_read, queue_write};

#[cfg(not(test))]
pub use native::initialize;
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
    ) -> Result<super::NativeInput, Error> {
        if !device.belongs_to(host) {
            return Err(Error::Backend);
        }
        let _mask = Mask::new(host);
        let backend = prepare(host, device, frames, interpreter, launch)?;
        #[cfg(feature="test-smp-host")]
        let irq_source=Some(backend.service_source()?);
        Driver::initialize(backend, 100_000).map(|driver| VirtioInput { driver,
            #[cfg(feature="test-smp-host")] host,
            #[cfg(feature="test-smp-host")] irq_source,
            #[cfg(feature="test-smp-host")] irq_route:None }).map(super::NativeInput::Virtio)
    }

    /// No backend/queue escape or shutdown/reclaim operation is exposed.
    pub struct VirtioInput {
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
        Usb(aluminos_usb::Error),
    }
    #[cfg(feature="test-smp-host")]
    impl VirtioInput {
        /// Bootstrap only; the Host authenticates this device's own ITS source
        /// against the retained controller. Failure retains all driver owners.
        pub(crate) fn prepare_irq(&mut self, first: Option<(crate::arch::smp::ServiceDestination, &'static crate::frame_owner::Frames)>) -> Result<(usize,u32),IrqPrepareError> {
            let _mask=Mask::new(self.host);
            if self.irq_route.is_some() {return Err(IrqPrepareError::State);}
            let source=self.irq_source.take().ok_or(IrqPrepareError::State)?;
            let route=match first { Some((dest,frames)) => crate::arch::irq_boot::prepare_service_irq(self.host,source,dest,frames), None => crate::arch::irq_boot::add_service_irq(self.host,source) }.map_err(IrqPrepareError::Route)?;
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
    impl InputSource for VirtioInput {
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

#[cfg(not(test))]
pub enum NativeInput {
    Virtio(native::VirtioInput),
    Usb(alloc::boxed::Box<crate::usb_device::NativeUsb>),
    #[cfg(feature="native-smp")]
    UsbService(crate::usb_service::Proxy),
}
#[cfg(not(test))]
impl NativeInput {
    #[cfg(feature="native-smp")]
    pub(crate) fn storage_consumer_finished(&mut self,clients:&mut crate::usb_storage_probe::Clients) {match self {Self::Usb(d)=>d.storage_consumer_finished(clients),Self::UsbService(d)=>d.clients(clients),_=>{}}}
    #[cfg(feature="native-smp")]
    pub(crate) fn publish_storage(&mut self,wake:alloc::sync::Arc<dyn crate::usb_storage::RequestWake>)->Result<(),aluminos_input::Error> {if let Self::Usb(d)=self {d.publish_storage(wake).map_err(|_|aluminos_input::Error::Device)?;}Ok(())}
    pub(crate) fn storage_timeout_probe(&mut self) {match self {Self::Usb(d)=>d.storage_timeout_probe(),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.command(crate::usb_service::Command::Timeout).expect("USB command admission"),_=>{}}}
    pub(crate) fn storage_reconnect(&mut self) {match self {Self::Usb(d)=>d.storage_reconnect(),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.command(crate::usb_service::Command::Reconnect).expect("USB command admission"),_=>{}}}
    pub(crate) fn storage_write_watch(&mut self) {match self {Self::Usb(d)=>d.storage_write_watch(),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.command(crate::usb_service::Command::WriteWatch).expect("USB command admission"),_=>{}}}
    pub(crate) fn storage_watch(&mut self) {match self {Self::Usb(d)=>d.storage_watch(),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.command(crate::usb_service::Command::Watch).expect("USB command admission"),_=>{}}}
    pub(crate) fn storage_diagnostic(&mut self) {match self {Self::Usb(d)=>d.storage_diagnostic(),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.command(crate::usb_service::Command::Diagnostic).expect("USB command admission"),_=>{}}}
    #[cfg(feature="test-smp-host")]
    pub(crate) fn prepare_irq(&mut self, first: Option<(crate::arch::smp::ServiceDestination, &'static crate::frame_owner::Frames)>)->Result<(usize,u32),native::IrqPrepareError> {
        match self {Self::Virtio(d)=>d.prepare_irq(first),Self::Usb(d)=>d.prepare_irq(first).map_err(native::IrqPrepareError::Usb),#[cfg(feature="native-smp")]Self::UsbService(d)=>Ok((d.irq().home(),d.irq().id()))}
    }
    #[cfg(feature="test-smp-host")]
    pub(crate) fn irq(&self)->Option<crate::arch::smp::ServiceIrq> {match self {Self::Virtio(d)=>d.irq(),Self::Usb(d)=>d.irq(),#[cfg(feature="native-smp")]Self::UsbService(d)=>Some(d.irq())}}
    #[cfg(feature="test-smp-host")]
    pub(crate) fn prepare_wait(&mut self,arm:bool)->Result<bool,aluminos_virtio::Error> {
        match self {Self::Virtio(d)=>d.prepare_wait(arm),Self::Usb(d)=>d.prepare_wait().map_err(|_|aluminos_virtio::Error::Backend),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.ready()}
    }
    pub(crate) fn shutdown(&mut self)->Result<(),aluminos_usb::Error> {match self {Self::Virtio(_)=>Ok(()),Self::Usb(d)=>d.shutdown(),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.stopped()}}
}
#[cfg(not(test))]
impl aluminos_input::InputSource for NativeInput {
    fn capabilities(&self)->aluminos_input::Capabilities {match self {Self::Virtio(d)=>d.capabilities(),Self::Usb(d)=>d.capabilities(),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.capabilities()}}
    fn poll(&mut self,budget:usize,sink:&mut dyn aluminos_input::InputSink)->Result<usize,aluminos_input::Error> {match self {Self::Virtio(d)=>d.poll(budget,sink),Self::Usb(d)=>d.poll(budget,sink),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.poll(budget,sink)}}
    fn set_led(&mut self,led:aluminos_input::Led,enabled:bool)->Result<(),aluminos_input::Error> {match self {Self::Virtio(d)=>d.set_led(led,enabled),Self::Usb(d)=>d.set_led(led,enabled),#[cfg(feature="native-smp")]Self::UsbService(d)=>d.set_led(led,enabled)}}
}
