//! Native, read-only PCI inventory. Owned descriptors are never device authority.
#![forbid(unsafe_code)]

use aluminos_acpi::{
    host,
    pci::{ResourceKind, Window},
};
use aluminos_pci::{Address, BusWindow, Root, Width};

pub const MAX_FUNCTIONS: usize = 128;
const MAX_ROOTS: usize = 16;
const MAX_WINDOWS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreflightError {
    EmptyRoots,
    Capacity,
    InvalidWindow,
    InvalidRoot,
    OverlappingRoots,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    Native(host::HostError),
    Firmware(aluminos_acpi::Error),
    NoRoot,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Preflight(PreflightError),
    NoMemory,
    Enumeration(aluminos_pci::Failure<ReadError>),
}

/// Fixed storage for a projection of genuine ACPI roots; not an access capability.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RootDescription {
    segment: u16,
    base_bus: u8,
    windows: [BusWindow; MAX_WINDOWS],
    count: usize,
}
impl RootDescription {
    fn empty() -> Self {
        Self {
            segment: 0,
            base_bus: 0,
            windows: [BusWindow::new(0, 0).unwrap(); MAX_WINDOWS],
            count: 0,
        }
    }
    pub(crate) fn as_root(&self) -> Result<Root<'_>, PreflightError> {
        Root::new(self.segment, self.base_bus, &self.windows[..self.count])
            .map_err(|_| PreflightError::InvalidRoot)
    }
}
/// Pure checked projection. Native callers pass PciRoot::windows directly.
pub(crate) fn project_root(
    segment: u16,
    base_bus: u8,
    windows: impl Iterator<Item = Window>,
) -> Result<RootDescription, PreflightError> {
    let mut result = RootDescription {
        segment,
        base_bus,
        ..RootDescription::empty()
    };
    for window in windows {
        if window.kind != ResourceKind::Bus {
            continue;
        }
        if result.count == MAX_WINDOWS {
            return Err(PreflightError::Capacity);
        }
        if window.translation != 0 || window.length == 0 {
            return Err(PreflightError::InvalidWindow);
        }
        let start = u8::try_from(window.bus_start).map_err(|_| PreflightError::InvalidWindow)?;
        let end = window
            .bus_start
            .checked_add(window.length - 1)
            .and_then(|end| u8::try_from(end).ok())
            .ok_or(PreflightError::InvalidWindow)?;
        result.windows[result.count] =
            BusWindow::new(start, end).map_err(|_| PreflightError::InvalidWindow)?;
        result.count += 1;
    }
    result.as_root()?;
    Ok(result)
}
/// Reject overlaps across every root window in the same segment before native I/O.
pub(crate) fn validate_roots(roots: &[RootDescription]) -> Result<(), PreflightError> {
    if roots.is_empty() {
        return Err(PreflightError::EmptyRoots);
    }
    if roots.len() > MAX_ROOTS {
        return Err(PreflightError::Capacity);
    }
    for (index, description) in roots.iter().enumerate() {
        let root = description.as_root()?;
        for previous in &roots[..index] {
            let previous = previous.as_root()?;
            if root.segment == previous.segment
                && root.windows().iter().any(|window| {
                    previous
                        .windows()
                        .iter()
                        .any(|other| window.start() <= other.end() && other.start() <= window.end())
                })
            {
                return Err(PreflightError::OverlappingRoots);
            }
        }
    }
    Ok(())
}
/// Width/address conversion remains pure; root/MCFG authorization follows it.
pub(crate) fn native_request(
    address: Address,
    offset: usize,
    width: Width,
) -> Result<(host::PciAddress, host::Width), ReadError> {
    let native_width = match width {
        Width::U8 => host::Width::U8,
        Width::U16 => host::Width::U16,
        Width::U32 => host::Width::U32,
    };
    if offset % native_width.bytes() != 0
        || offset
            .checked_add(native_width.bytes())
            .is_none_or(|end| end > 4096)
    {
        return Err(ReadError::Native(host::HostError::Invalid));
    }
    let native_address = host::PciAddress::new(
        address.segment,
        address.bus,
        address.device(),
        address.function(),
    )
    .map_err(ReadError::Native)?;
    Ok((native_address, native_width))
}

// Mirrors acpi_host's production-only boundary: tests exercise pure projections;
// the isolated freestanding fixture compiles this entire real native path.
#[cfg(not(test))]
pub use native::{Inventory, run};
#[cfg(not(test))]
mod native {
    use super::*;
    use crate::acpi_host::BootstrapHost;
    use alloc::vec::Vec;
    use aluminos_acpi::{Acpi, host::Host, pci::PciRoots};
    use aluminos_pci::{ConfigRead, Function, Limits, Summary};
    use core::marker::PhantomData;

    /// Private non-Copy guard consumes the real Host token once, in LIFO order.
    /// Holding this token does not hold Host admission or a Runtime borrow.
    struct IrqMask<'h> {
        host: &'h BootstrapHost,
        state: Option<host::InterruptState>,
        _same_cpu: PhantomData<*mut ()>,
    }
    impl<'h> IrqMask<'h> {
        fn new(host: &'h BootstrapHost) -> Self {
            Self {
                host,
                state: Some(host.disable_interrupts()),
                _same_cpu: PhantomData,
            }
        }
    }
    impl Drop for IrqMask<'_> {
        fn drop(&mut self) {
            if let Some(state) = self.state.take() {
                self.host.restore_interrupts(state);
            }
        }
    }

    /// Sole bootstrap-thread inventory. The private host borrow also protects
    /// eventual Vec deallocation with the actual IRQ token. No Clone/into-Vec API.
    /// No PCI handles, mappings, BAR extents, DMA or interrupt authority escape.
    /// !Send/!Sync: the BootstrapHost contract forbids migration to another CPU.
    pub struct Inventory<'h> {
        host: &'h BootstrapHost,
        functions: Vec<Function>,
        summary: Summary,
        _same_cpu: PhantomData<*mut ()>,
    }
    impl Inventory<'_> {
        pub(crate) fn belongs_to(&self, host: &BootstrapHost) -> bool {
            core::ptr::eq(self.host, host)
        }
        pub fn functions(&self) -> &[Function] {
            &self.functions
        }
        pub fn summary(&self) -> Summary {
            self.summary
        }
    }
    impl Drop for Inventory<'_> {
        fn drop(&mut self) {
            let _mask = IrqMask::new(self.host);
            // Free storage before restoring IRQs; automatic field destruction
            // subsequently sees an empty Vec and performs no deallocation.
            drop(core::mem::take(&mut self.functions));
        }
    }

    struct Device<'h> {
        host: &'h BootstrapHost,
        address: Address,
        handle: Option<host::PciDevice>,
    }
    impl Drop for Device<'_> {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                self.host.pci_close(handle);
            }
        }
    }
    struct NativeReader<'h, 'a> {
        host: &'h BootstrapHost,
        acpi: &'a Acpi,
        roots: &'a PciRoots,
        device: Option<Device<'h>>,
    }
    impl ConfigRead for NativeReader<'_, '_> {
        type Error = ReadError;
        fn read(
            &mut self,
            address: Address,
            offset: usize,
            width: Width,
        ) -> Result<u32, ReadError> {
            let (native_address, native_width) = native_request(address, offset, width)?;
            let root = self
                .roots
                .iter()
                .find(|root| {
                    root.segment() == address.segment
                        && root.windows().any(|window| {
                            window.kind == ResourceKind::Bus
                                && window.bus_start <= u64::from(address.bus)
                                && u64::from(address.bus) - window.bus_start < window.length
                        })
                })
                .ok_or(ReadError::NoRoot)?;
            // Authentic ACPI root + MCFG validation on EVERY access, even with
            // a reused handle. The physical descriptor grants no mapping authority.
            root.configuration_address(self.acpi.mcfg(), native_address, offset, native_width)
                .map_err(ReadError::Firmware)?;
            if self
                .device
                .as_ref()
                .is_none_or(|device| device.address != address)
            {
                // Release old native ownership before opening the next function.
                drop(self.device.take());
                let handle = self
                    .host
                    .pci_open(native_address)
                    .map_err(ReadError::Native)?;
                self.device = Some(Device {
                    host: self.host,
                    address,
                    handle: Some(handle),
                });
            }
            let device = self.device.as_ref().expect("opened native PCI function");
            self.host
                .pci_read(
                    device.handle.as_ref().expect("live native PCI handle"),
                    offset,
                    native_width,
                )
                .map_err(ReadError::Native)
        }
    }

    /// Use only the installed sole-bootstrap-thread Host and authentic retained
    /// Acpi/PciRoots from its interpreter session. No firmware callbacks run here.
    /// All roots are globally preflighted before allocation or native PCI I/O.
    /// On error, prior records are discarded under the IRQ mask; Enumeration
    /// preserves cause/address/counters, never presents a partial scan as success.
    /// The returned inventory is capped at 128 records; a 129th present function
    /// produces Limit, not truncation. Native capacity/read errors remain errors.
    pub fn run<'h>(
        host: &'h BootstrapHost,
        acpi: &Acpi,
        roots: &PciRoots,
    ) -> Result<Inventory<'h>, Error> {
        let mut descriptions = [RootDescription::empty(); MAX_ROOTS];
        let mut count = 0;
        for root in roots.iter() {
            let slot = descriptions
                .get_mut(count)
                .ok_or(Error::Preflight(PreflightError::Capacity))?;
            *slot = project_root(root.segment(), root.base_bus(), root.windows())
                .map_err(Error::Preflight)?;
            count += 1;
        }
        validate_roots(&descriptions[..count]).map_err(Error::Preflight)?;
        let placeholder = [BusWindow::new(0, 0).unwrap()];
        let mut scan_roots = [Root::new(0, 0, &placeholder).unwrap(); MAX_ROOTS];
        for (slot, description) in scan_roots.iter_mut().zip(&descriptions[..count]) {
            *slot = description.as_root().map_err(Error::Preflight)?;
        }

        // Declared before every heap-owning local: early return/unwind frees those
        // locals and closes native PCI leases before this guard restores IRQs.
        let _mask = IrqMask::new(host);
        let mut functions = Vec::new();
        functions
            .try_reserve_exact(MAX_FUNCTIONS)
            .map_err(|_| Error::NoMemory)?;
        let mut reader = NativeReader {
            host,
            acpi,
            roots,
            device: None,
        };
        let summary = aluminos_pci::enumerate(
            &mut reader,
            &scan_roots[..count],
            Limits {
                functions: MAX_FUNCTIONS,
                ..Limits::default()
            },
            |function| {
                // enumerate's limit precedes callback; reserve prevents allocation.
                functions.push(*function);
            },
        )
        .map_err(Error::Enumeration)?;
        drop(reader); // No native handle survives into returned inventory.
        Ok(Inventory {
            host,
            functions,
            summary,
            _same_cpu: PhantomData,
        })
    }
}
