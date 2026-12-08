//! Direct MSI-X routes over authentic q35 PCI/DMA sources, never fake ITS state.
use super::super::{
    runtime::Error,
    smp::{self, ServiceDestination},
};
use crate::{acpi_host::BootstrapHost, frame_owner::Frames};
use alloc::boxed::Box;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
pub(crate) struct ServiceSource {
    domain: &'static crate::dma::Domain<'static, 'static>,
}
const REQUESTER_WORDS: usize = (1 << 16) / u64::BITS as usize;
static REQUESTERS: [AtomicU64; REQUESTER_WORDS] = [const { AtomicU64::new(0) }; REQUESTER_WORDS];
static HOME: AtomicUsize = AtomicUsize::new(usize::MAX);
pub(crate) fn service_source(
    domain: &'static crate::dma::Domain<'static, 'static>,
) -> Result<ServiceSource, crate::dma::Error> {
    if !matches!(
        domain.evidence().topology,
        aluminos_acpi::dma::Topology::NoRemappingTableReported | aluminos_acpi::dma::Topology::IntelTranslationDisabled | aluminos_acpi::dma::Topology::IntelSecondLevel
    ) {
        return Err(crate::dma::Error::Platform);
    }
    let address = domain.requester();
    if address.segment != 0 {
        return Err(crate::dma::Error::Platform);
    }
    Ok(ServiceSource { domain })
}
fn route(
    host: &BootstrapHost,
    source: ServiceSource,
    target: ServiceDestination,
) -> Result<super::ServiceRoute, Error> {
    source
        .domain
        .check_service_source(host)
        .map_err(|_| Error::ChangedState)?;
    let (home, apic, _) = target.into_parts().map_err(|_| Error::ChangedState)?;
    let apic = u32::try_from(apic).map_err(|_| Error::Unsupported)?;
    let address = source.domain.requester();
    let key = (usize::from(address.bus) << 8) | (usize::from(address.device()) << 3) | usize::from(address.function());
    let bit = 1u64 << (key % 64);
    if REQUESTERS[key / 64].fetch_or(bit, Ordering::AcqRel) & bit != 0 {
        return Err(Error::ChangedState);
    }
    host.with_service_runtime(|runtime| {
        let (binding, message) = runtime.allocate_service_msi(apic)?;
        let binding = Box::leak(Box::new(binding));
        let notification =
            smp::install_service_msi(home, binding).map_err(|_| Error::ChangedState)?;
        Ok(super::ServiceRoute {
            notification,
            message,
        })
    })
}
pub(crate) fn prepare_service_irq(
    host: &'static BootstrapHost,
    source: ServiceSource,
    target: ServiceDestination,
    _: &'static Frames,
) -> Result<super::ServiceRoute, Error> {
    let home = target.home();
    // Record the latest explicitly prepared service home so subsequent
    // `add_service_irq` callers (e.g. additional USB controllers in the same
    // setup sequence) share that home; x86_64 direct LAPIC MSI-X routes
    // independently to any admitted AP home.
    if home != 0 {
        HOME.store(home, Ordering::Release);
    }
    route(host, source, target)
}
pub(crate) fn add_service_irq(
    host: &BootstrapHost,
    source: ServiceSource,
) -> Result<super::ServiceRoute, Error> {
    let target =
        smp::native_destination(HOME.load(Ordering::Acquire)).map_err(|_| Error::ChangedState)?;
    route(host, source, target)
}

/// Allocate `extra_count` additional per-CPU MSI-X routes for a multi-queue
/// device whose primary vector was already admitted via `prepare_service_irq`.
/// Vectors are distributed round-robin across admitted AP homes (`1..cpus`).
/// Returns `None` if any vector cannot be allocated so callers cleanly fall
/// back to vector zero alone.
pub(crate) fn prepare_extra_service_irqs(
    host: &'static BootstrapHost,
    primary_home: usize,
    extra_count: usize,
) -> Option<alloc::vec::Vec<super::ServiceRoute>> {
    let cpus = crate::arch::runtime::cpu_count();
    if extra_count == 0 || cpus <= 1 {
        return None;
    }
    let mut routes = alloc::vec::Vec::new();
    routes.try_reserve_exact(extra_count).ok()?;
    let ap_count = cpus - 1;
    let start_offset = if primary_home >= 1 && primary_home < cpus {
        primary_home - 1
    } else {
        0
    };
    for idx in 0..extra_count {
        let home = 1 + (start_offset + 1 + idx) % ap_count;
        let target = smp::native_destination(home).ok()?;
        let (target_home, apic, _) = target.into_parts().ok()?;
        let apic = u32::try_from(apic).ok()?;
        let route = host
            .with_service_runtime(|runtime| {
                let (binding, message) = runtime.allocate_service_msi(apic)?;
                let binding = Box::leak(Box::new(binding));
                let notification = smp::install_service_msi(target_home, binding)
                    .map_err(|_| Error::ChangedState)?;
                Ok(super::ServiceRoute {
                    notification,
                    message,
                })
            })
            .ok()?;
        routes.push(route);
    }
    Some(routes)
}
