//! Architecture service-route adapter; original retained ITS ownership path.
use super::super::{runtime::Error, smp::ServiceDestination};
use crate::{acpi_host::BootstrapHost, frame_owner::Frames};
use core::sync::atomic::{AtomicUsize,Ordering};
static HOME:AtomicUsize=AtomicUsize::new(usize::MAX);
pub(crate) type ServiceSource = crate::dma::native::ItsSource;
pub(crate) fn service_source(
    domain: &'static crate::dma::Domain<'static, 'static>,
) -> Result<ServiceSource, crate::dma::Error> {
    domain.its_source()
}
pub(crate) fn prepare_service_irq(
    host: &'static BootstrapHost,
    source: ServiceSource,
    target: ServiceDestination,
    frames: &'static Frames,
) -> Result<super::ServiceRoute, Error> {
    let home=target.home();
    let existing=HOME.load(Ordering::Acquire);
    if existing!=usize::MAX {
        let (actual,_,_)=target.into_parts().map_err(|_|Error::OwnedMemory("service destination admission"))?;
        if actual!=existing{return Err(Error::OwnedMemory("service destination changed"))}
        return add_service_irq(host,source);
    }
    let mapping = host
        .map_its(source)
        .map_err(|_| Error::OwnedMemory("service ITS mapping admission"))?;
    let diagnostic = crate::smp_host_probe::enabled().then(|| target.clone());
    let target = host
        .take_service_redistributor(target)
        .map_err(|_| Error::OwnedMemory("service destination admission"))?;
    if let Some(receipt) = diagnostic {
        let (_, affinity, address) = receipt.clone().into_parts().map_err(|_| Error::ChangedState)?;
        if home != 2 || target.home != home || target.affinity != affinity
            || target.frame.virtual_base() != address || target.frame.len() != 65536
            || target.frame.physical() == 0 || target.frame.physical() % 65536 != 0
            || host.take_service_redistributor(receipt).is_ok() { return Err(Error::ChangedState); }
        crate::application_runtime::log_line(format_args!("AluminOS: SMP-HOST RD-LEASE PASS home=2 bytes=65536 duplicate=rejected"));
    }
    let route=host.initialize_service_its(mapping,target,frames)?;
    HOME.store(home,Ordering::Release);
    Ok(route)
}
pub(crate) fn add_service_irq(
    host: &BootstrapHost,
    source: ServiceSource,
) -> Result<super::ServiceRoute, Error> {
    host.add_service_requester(source)
        .map_err(|_| Error::OwnedMemory("additional service requester admission"))
}

pub(crate) fn prepare_extra_service_irqs(
    _host: &'static BootstrapHost,
    _primary_home: usize,
    _extra_count: usize,
) -> Option<alloc::vec::Vec<super::ServiceRoute>> {
    None
}
