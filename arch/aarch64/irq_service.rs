//! Architecture service-route adapter; original retained ITS ownership path.
use super::super::{runtime::Error, smp::ServiceDestination};
use crate::{acpi_host::BootstrapHost, frame_owner::Frames};
pub(crate) type ServiceSource = crate::dma::ItsSource;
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
    let mapping = host
        .map_its(source)
        .map_err(|_| Error::OwnedMemory("service ITS mapping admission"))?;
    let target = host
        .take_service_redistributor(target)
        .map_err(|_| Error::OwnedMemory("service destination admission"))?;
    host.initialize_service_its(mapping, target, frames)
}
pub(crate) fn add_service_irq(
    host: &BootstrapHost,
    source: ServiceSource,
) -> Result<super::ServiceRoute, Error> {
    host.add_service_requester(source)
        .map_err(|_| Error::OwnedMemory("additional service requester admission"))
}
