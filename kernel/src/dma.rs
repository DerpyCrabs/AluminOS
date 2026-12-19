//! Native coherent DMA ownership. Only board proof + genuine PCI/Pages admit.
use aluminos_acpi::pci::{ResourceKind, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Firmware,
    Platform,
    Device,
    Namespace,
    Aperture,
    Mask,
    Bounds,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    ToDevice,
    Bidirectional,
}

fn mapping_owner(segment: u16, requester_id: u16) -> u64 {
    // Reserve zero without losing the root requester's identity.
    1 + ((u64::from(segment) << 16) | u64::from(requester_id))
}

fn gpu_managed(class: u32, vendor: u32) -> bool {
    class == 3 && matches!(vendor, 0x8086 | 0x10de)
}

#[cfg(test)]
#[test]
fn dma_leases_distinguish_controllers_from_native_graphics() {
    assert!(gpu_managed(3, 0x8086));
    assert!(gpu_managed(3, 0x10de));
    assert!(!gpu_managed(3, 0x1af4)); // Virtio GPU rings.
    assert!(!gpu_managed(4, 0x10de)); // Discrete card's audio function.
    assert!(!gpu_managed(0x0c, 0x8086)); // xHCI.
    assert_ne!(mapping_owner(0, 0), 0);
    assert_ne!(mapping_owner(0, u16::MAX), mapping_owner(1, 0));
    assert_ne!(mapping_owner(0, 0), mapping_owner(0, 1));
    assert_eq!(mapping_owner(u16::MAX, u16::MAX), 1 << 32);
}

/// Numeric bounds for cleaning complete, exclusively owned normal-RAM pages.
/// The range never rounds outward into an allocation owned by another client.
pub(crate) fn clean_range(base:usize,bytes:usize,line:usize)->Result<core::ops::Range<usize>,Error>{
    if base==0 || base%4096!=0 || bytes==0 || bytes%4096!=0
        || !line.is_power_of_two() || !(4..=4096).contains(&line) {
        return Err(Error::Bounds);
    }
    Ok(base..base.checked_add(bytes).ok_or(Error::Bounds)?)
}

/// Numeric validation only. Never constructs a device address or RAM authority.
/// Namespace windows translate bus -> CPU; mapping applies the inverse once.
pub(crate) fn mapped_extent(
    pa: u64,
    bytes: u64,
    mask: u64,
    bits: u8,
    first: u64,
    end: u64,
    windows: &[Window],
) -> Result<u64, Error> {
    if bytes == 0 || pa.checked_add(bytes).is_none() || first >= end || bits == 0 || bits > 64 {
        return Err(Error::Bounds);
    }
    if mask == 0 || mask & mask.wrapping_add(1) != 0 {
        return Err(Error::Mask);
    }
    let mut selected = None;
    for w in windows {
        if w.kind != ResourceKind::Memory {
            return Err(Error::Namespace);
        }
        if let Some(bus) = pa.checked_sub(w.translation) {
            if w.translate(bus, bytes).ok() == Some(pa) {
                if selected.replace(bus).is_some() {
                    return Err(Error::Aperture);
                }
            }
        }
    }
    let bus = if windows.is_empty() {
        pa
    } else {
        selected.ok_or(Error::Aperture)?
    };
    let limit = bus.checked_add(bytes).ok_or(Error::Bounds)?;
    if bus < first || limit > end {
        return Err(Error::Aperture);
    }
    if limit - 1 > mask || (bits < 64 && limit - 1 >= (1u64 << bits)) {
        return Err(Error::Mask);
    }
    Ok(bus)
}

#[cfg(not(test))]
pub use native::{CpuBuffer, DeviceBuffer, Domain, ImageBacking};
#[cfg(not(test))]
pub(crate) mod native {
    include!(concat!(env!("ALUMINOS_ARCH_DIR"), "/dma_service.rs"));
    use super::*;
    use crate::{board::dma::Platform, frame_owner::Pages, pci_device::Device};
    use aluminos_acpi::{
        dma::{self, PendingDomain, RootInput},
        pci::{DmaTables, NamespaceDma},
    };
    use aluminos_memory::DmaAddr;
    use core::mem::ManuallyDrop;
    use crate::derpl_bridge;

    // Serialize admission with the retirement/reacquisition pair on republish.
    // Otherwise an unrelated mapping can take the last slot between those
    // calls, even though CpuBuffer::publish is infallible.
    static ADMISSION: spin::Mutex<()> = spin::Mutex::new(());

    struct Mapping {
        owner: u64,
        tag: u64,
        completed: bool,
    }

    impl Mapping {
        fn acquire(owner: u64, pages: &Pages<'_>, direction: Direction) -> Result<Self, Error> {
            crate::arch::runtime::with_local_interrupts_masked(|| {
                let _guard = ADMISSION.lock();
                let tag = Self::reserve(owner, pages, direction);
                if tag == 0 { return Err(Error::Bounds); }
                Ok(Self { owner, tag, completed: false })
            })
        }

        fn reserve(owner: u64, pages: &Pages<'_>, direction: Direction) -> u64 {
            let range = pages.range();
            let base = range.start().get();
            let dir = match direction {
                Direction::ToDevice => 1,
                Direction::Bidirectional => 3,
            };
            // The entire page is exclusive, including every possible admitted
            // cache line. Native maintenance still validates the actual stride.
            derpl_bridge::dma_lease_acquire(owner, base, range.end().get() - base,
                aluminos_memory::PAGE_SIZE, dir)
        }

        fn handoff(&mut self, pages: &Pages<'_>, direction: Direction) {
            if self.completed {
                crate::arch::runtime::with_local_interrupts_masked(|| {
                    let _guard = ADMISSION.lock();
                    assert!(derpl_bridge::dma_lease_retire(self.owner, self.tag));
                    self.tag = Self::reserve(self.owner, pages, direction);
                    assert_ne!(self.tag, 0);
                });
                self.completed = false;
            }
            // Coherent publication or explicit cleaning has already completed.
            assert!(derpl_bridge::dma_lease_clean(self.owner, self.tag));
            assert!(derpl_bridge::dma_lease_handoff(self.owner, self.tag));
        }
    }

    // Only CPU-owned mappings drop normally. DeviceBuffer quarantines the
    // lease along with its pages unless the driver proves full quiescence.
    impl Drop for Mapping {
        fn drop(&mut self) {
            assert!(derpl_bridge::dma_lease_retire(self.owner, self.tag));
        }
    }

    /// Non-Clone immutable capability. Device claim, firmware and board proof
    /// stay borrowed; no numeric PendingDomain supplied by a caller is trusted.
    pub struct Domain<'d, 'h> {
        pub(crate) direct_msi: bool,
        device: &'d Device<'h>,
        platform: Option<Platform<'d>>,
        namespace: NamespaceDma<'d>,
        pending: PendingDomain,
        gpu_managed: bool,
    }
    impl<'d, 'h> Domain<'d, 'h> {
        pub fn admit(device: &'d Device<'h>, platform: Platform<'d>) -> Result<Self, Error> {
            device.dma_preflight().map_err(|_| Error::Device)?;
            let root = device.root();
            let address = device.address();
            platform.validate_device(device)?;
            let namespace = root.namespace_dma();
            if namespace.examined_nodes() == 0 || namespace.coherent() == Some(false) {
                return Err(Error::Namespace);
            }
            let mut first = 255u8;
            let mut last = 0u8;
            let mut count = 0;
            for w in root.windows().filter(|w| w.kind == ResourceKind::Bus) {
                first = w.bus_start as u8;
                last = (w.bus_start + w.length - 1) as u8;
                count += 1;
            }
            if count != 1 {
                return Err(Error::Namespace);
            }
            let mut storage = [Window {
                kind: ResourceKind::Memory,
                bus_start: 0,
                length: 0,
                translation: 0,
            }; 16];
            let mut n = 0;
            for w in namespace.windows() {
                if n == storage.len() {
                    return Err(Error::Namespace);
                }
                storage[n] = w;
                n += 1;
            }
            if (namespace.dma_definitions() == 0) != (n == 0) {
                return Err(Error::Namespace);
            }
            let tables = platform.tables();
            let pending = dma::evaluate(
                RootInput {
                    segment: root.segment(),
                    first_bus: first,
                    last_bus: last,
                    requester_id: ((address.bus as u16) << 8)
                        | ((address.device() as u16) << 3)
                        | address.function() as u16,
                    cca: namespace.coherent().or(platform.default_coherence()),
                    address_bits: Some(platform.address_bits()),
                    local_dma: if n == 0 { None } else { Some(&storage[..n]) },
                },
                DmaTables {
                    iort: tables.iort,
                    dmar: tables.dmar,
                    viot: tables.viot,
                },
            )
            .map_err(|_| Error::Firmware)?;
            platform.validate(&pending)?;
            // Native graphics VM owners retain arbitrary numbers of BOs and
            // sparse page tables under their GPU ledgers. Virtio GPU queues
            // and the discrete card's audio function are ordinary controllers.
            use aluminos_acpi::host::Width;
            let class = device.config_read(8, Width::U32).map_err(|_| Error::Device)? >> 24;
            let vendor = device.config_read(0, Width::U16).map_err(|_| Error::Device)?;
            let gpu_managed = gpu_managed(class, vendor);
            Ok(Self {
                device,
                direct_msi: matches!(pending.topology, dma::Topology::NoRemappingTableReported),
                platform: Some(platform),
                gpu_managed,
                namespace,
                pending,
            })
        }
        fn requester_unit(host: &crate::acpi_host::BootstrapHost, device: &Device<'_>,
            interpreter: &aluminos_acpi::pci::Interpreter<'_>) -> Result<dma::RemappingUnit, Error> {
            let a = device.address();
            if !device.belongs_to(host) {
                return Err(Error::Device);
            }
            device.dma_preflight().map_err(|_|Error::Device)?;
            let namespace = device.root().namespace_dma();
            if namespace.coherent() == Some(false) || namespace.windows().next().is_some() {
                return Err(Error::Namespace);
            }
            let tables = interpreter.dma_tables().map_err(|_|Error::Firmware)?;
            let table = tables.dmar.ok_or(Error::Firmware)?;
            let endpoint = [a.device(), a.function()];
            let unit = match device.parent_address {
                Some(parent) => dma::dmar_endpoint(table, a.segment, parent.bus, &[[parent.device(), parent.function()], endpoint]),
                None => dma::dmar_root_endpoint(table, a.segment, a.bus, a.device(), a.function()),
            }
                .map_err(|_|Error::Firmware)?;
            Ok(unit)
        }
        pub(crate) fn admit_intel_graphics(host: &crate::acpi_host::BootstrapHost, device: &'d Device<'h>,
            interpreter: &aluminos_acpi::pci::Interpreter<'_>, _: &crate::boot_launch::VerifiedIntelGpu) -> Result<Self,Error> {
            let unit = Self::requester_unit(host, device, interpreter)?;
            let a = device.address();
            let id = device.config_read(0, aluminos_acpi::host::Width::U32).map_err(|_|Error::Device)?;
            if !crate::board::dma::intel_endpoint(a.bus,a.device(),a.function(),id) { return Err(Error::Device); }
            let (_, _, _, status) = host.remapper_capabilities(unit).map_err(|_|Error::Device)?;
            if status & (1 << 31) != 0 { return Err(Error::Platform); }
            Ok(Self { device, gpu_managed: true, direct_msi: crate::vtd::compatible_msi(status), platform: None, namespace: device.root().namespace_dma(),
                pending: PendingDomain { segment: a.segment, requester_id: (u16::from(a.bus)<<8) | u16::from(a.device()<<3 | a.function()),
                    topology: dma::Topology::IntelTranslationDisabled, translation: dma::Translation::LocalDmaAbsent,
                    coherence: dma::Coherence::FirmwareCoherent, address_bits: Some(unit.host_address_bits),
                    obligations: dma::PendingObligations::REQUIRED } })
        }
        pub(crate) fn admit_dmar(
            host: &'static crate::acpi_host::BootstrapHost,
            device: &'static Device<'static>,
            frames: &'static crate::frame_owner::Frames,
            interpreter: &aluminos_acpi::pci::Interpreter<'_>,
        ) -> Result<(&'static Domain<'static,'static>, DeviceBuffer<'static,'static,'static,'static>), Error> {
            use aluminos_acpi::host::Width;
            let a = device.address();
            let namespace = device.root().namespace_dma();
            let unit = Self::requester_unit(host, device, interpreter)?;
            let (version, cap, ecap, status) = host.remapper_capabilities(unit).map_err(|_|Error::Device)?;
            let class = device.config_read(8, Width::U32).map_err(|_|Error::Device)? >> 8;
            let id = device.config_read(0, Width::U32).map_err(|_|Error::Device)?;
            let bytes = if class == 0x0c0330 {
                aluminos_usb::controller::MEMORY_BYTES
            } else if class == 0x040300 {
                crate::hda_device::DMA_BYTES
            } else if class == 0x010802 {
                aluminos_nvme::controller::DMA_BYTES
            } else if id == 0x1042_1af4 {
                aluminos_virtio::block::maximum_queue_bytes().map_err(|_|Error::Bounds)?
            } else {
                let sub = device.config_read(0x2c, Width::U32).map_err(|_|Error::Device)?;
                if !aluminos_iwlwifi::supports((class >> 16) as u8, (class >> 8) as u8,
                    id as u16, (id >> 16) as u16, Some((sub as u16, (sub >> 16) as u16))) {
                    return Err(Error::Device);
                }
                aluminos_iwlwifi::context::DMA_BYTES
            };
            let count = bytes.div_ceil(4096);
            let pages = frames.allocate(count as u64, 1).map_err(|_|Error::Bounds)?;
            if pages.range().end().get() > 1u64.checked_shl(unit.host_address_bits.into()).ok_or(Error::Aperture)? {
                return Err(Error::Aperture);
            }
            let requester_id = (u16::from(a.bus) << 8) | u16::from(a.device() << 3 | a.function());
            let mut lease = Mapping::acquire(mapping_owner(a.segment, requester_id), &pages,
                Direction::Bidirectional)?;
            // With translation disabled, this root-attached PCI requester uses
            // the host physical address. No other owner may enable the unit
            // later while this permanent identity buffer remains published.
            let (mut pages, topology) = if status & (1 << 31) == 0 {
                (core::mem::ManuallyDrop::new(pages), dma::Topology::IntelTranslationDisabled)
            } else {
                crate::vtd::legacy_iotlb(version, ecap).ok_or(Error::Platform)?;
                let translation = crate::vtd::Translation::for_buffer(frames, pages, a, cap, unit.host_address_bits)?;
                let pages = host.activate_remapper(unit, translation).map_err(|_|Error::Platform)?;
                (pages, dma::Topology::IntelSecondLevel)
            };
            let domain = alloc::boxed::Box::leak(alloc::boxed::Box::new(Domain {
                device, gpu_managed: false, direct_msi: crate::vtd::compatible_msi(status), platform: None, namespace,
                pending: PendingDomain {
                    segment: a.segment, requester_id,
                    topology, translation: dma::Translation::LocalDmaAbsent,
                    coherence: dma::Coherence::FirmwareCoherent, address_bits: Some(unit.host_address_bits),
                    obligations: dma::PendingObligations::REQUIRED,
                },
            }));
            // Both admitted paths use an identity bus address for these retained pages.
            let address = unsafe { DmaAddr::from_admitted_mapping(pages.range().start().get()) };
            let length = pages.as_bytes().len();
            let base = pages.as_bytes_mut().as_mut_ptr();
            crate::arch::dma::publish();
            lease.handoff(&pages, Direction::Bidirectional);
            let buffer = DeviceBuffer {
                pages, domain, address, length, base, direction: Direction::Bidirectional,
                lease: ManuallyDrop::new(Some(lease)), nonsnooping: false,
            };
            Ok((domain, buffer))
        }
        /// Exact affine Device identity, never equality of numeric PCI addresses.
        pub(crate) fn belongs_to(&self, device: &Device<'_>) -> bool {
            core::ptr::eq(self.device, device)
        }
        /// Admit bus mastering through this authenticated immutable DMA domain.
        /// Native Device/Host revalidate the claim and verify command readback.
        pub fn enable_bus_master(&self) -> Result<(), Error> {
            self.device.enable_bus_master(self).map_err(|_| Error::Device)
        }
        /// Authenticate an actual still-affine PCI source before route setup.
        /// No numeric requester ID grants config or MSI programming authority.
        pub(crate) fn check_service_source(&self,host:&crate::acpi_host::BootstrapHost)->Result<(),Error>{
            if !self.device.belongs_to(host) { return Err(Error::Device); }
            // Configuration authority must still be live. An already initialized
            // NIC may bus-master; DMA-off admission is not repeated or relaxed.
            self.device.config_read(4, aluminos_acpi::host::Width::U16)
                .map_err(|_| Error::Device)?;
            crate::virtio_device::interrupts_disabled(|offset, width| {
                let width=match width {
                    aluminos_virtio::Width::U8=>aluminos_acpi::host::Width::U8,
                    aluminos_virtio::Width::U16=>aluminos_acpi::host::Width::U16,
                    aluminos_virtio::Width::U32=>aluminos_acpi::host::Width::U32,
                };
                self.device.config_read(offset,width).map(u64::from)
                    .map_err(|_|aluminos_virtio::Error::Backend)
            }).map_err(|_|Error::Device)?;
            Ok(())
        }
        /// ITS DeviceID is interrupt evidence ONLY, never used for buffer addresses.
        pub fn evidence(&self) -> &PendingDomain {
            &self.pending
        }
        /// Map the retained Image's own bytes, never a staging allocation.
        /// Global Frame storage is allocated by the permanent native heap; its
        /// Image owner excludes deallocation and mutable pixel access.
        pub(crate) fn map_image<'b>(&'b self, host: &crate::acpi_host::BootstrapHost,
            image: aluminos_scene::Image,
        ) -> Result<ImageBacking<'b, 'd, 'h>, Error> {
            if !self.device.belongs_to(host) { return Err(Error::Device); }
            let mut entries = alloc::vec::Vec::new();
            let start = image.bytes().as_ptr() as u64;
            let bytes = image.bytes().len();
            if bytes == 0 || start.checked_add(bytes as u64).is_none() { return Err(Error::Bounds); }
            entries.try_reserve_exact(bytes / 4096 + 2).map_err(|_| Error::Bounds)?;
            // One immutable retained intention can certify all original Image
            // bytes at once. A fragmented span falls back to page validation;
            // bus aperture/mask/window checks still apply to every fragment.
            let contiguous=host.normal_physical_extent(aluminos_memory::VirtAddr::new(start),bytes as u64)
                .map_err(|_|Error::Bounds)?;
            let mut offset = 0usize;
            while offset < bytes {
                let virtual_address = start + offset as u64;
                let length = (4096 - virtual_address as usize % 4096).min(bytes - offset);
                let physical=if let Some(base)=contiguous {
                    aluminos_memory::PhysAddr::new(base.get().checked_add(offset as u64).ok_or(Error::Bounds)?)
                } else {
                    let first=host.normal_physical(aluminos_memory::VirtAddr::new(virtual_address))
                        .map_err(|_|Error::Bounds)?;
                    let last=host.normal_physical(aluminos_memory::VirtAddr::new(virtual_address+length as u64-1))
                        .map_err(|_|Error::Bounds)?;
                    if first.get().checked_add(length as u64-1)!=Some(last.get()) {return Err(Error::Bounds);}
                    first
                };
                let bus = self.map_extent(physical.get(), length as u64, u64::MAX)?;
                // SAFETY: authenticated live Normal RW mapping, retained Image
                // allocation, this admitted requester's translation/mask/aperture.
                let address = unsafe { DmaAddr::from_admitted_mapping(bus) };
                entries.push(aluminos_virtio::gpu::MemoryEntry { address, length: length as u32 });
                offset += length;
            }
            Ok(ImageBacking { image, entries, _domain: self })
        }
        fn supports_direct_dma(&self) -> bool {
            self.platform.is_some()
                || self.pending.topology == dma::Topology::IntelTranslationDisabled
        }
        fn map_extent(&self, pa: u64, bytes: u64, mask: u64) -> Result<u64, Error> {
            let mut storage = [Window { kind: ResourceKind::Memory, bus_start: 0,
                length: 0, translation: 0 }; 16];
            let mut count = 0;
            for window in self.namespace.windows() {
                *storage.get_mut(count).ok_or(Error::Bounds)? = window;
                count += 1;
            }
            let (first, end) = match &self.platform {
                Some(platform) => platform.aperture(),
                None if self.pending.topology == dma::Topology::IntelTranslationDisabled => (0, u64::MAX),
                None => return Err(Error::Platform),
            };
            mapped_extent(pa, bytes, mask, self.pending.address_bits.ok_or(Error::Mask)?,
                first, end, &storage[..count])
        }
        pub fn map_owned<'b, 'p>(
            &'b self,
            pages: Pages<'p>,
            direction: Direction,
            mask: u64,
        ) -> Result<CpuBuffer<'b, 'd, 'h, 'p>, Error> {
            let range = pages.range();
            let bus = self.map_extent(range.start().get(),
                range.end().get() - range.start().get(), mask)?;
            // SAFETY: domain authenticates root/RID and board memory path;
            // Pages retains initialized system RAM with its boot-verified cache type under
            // FrameOwner's verified Active (PAT/MTRR on x86, shareable on ARM).
            // Full translation, mask and aperture have just been checked.
            let address = unsafe { DmaAddr::from_admitted_mapping(bus) };
            let lease = if self.gpu_managed {
                None
            } else {
                let owner = mapping_owner(self.pending.segment, self.pending.requester_id);
                Some(Mapping::acquire(owner, &pages, direction)?)
            };
            Ok(CpuBuffer {
                lease,
                pages,
                domain: self,
                address,
                direction,
            })
        }
    }
    /// Retains both the immutable allocation and the admitted requester. Heap
    /// mappings are permanent; dropping this lease releases only its Image ref.
    pub struct ImageBacking<'b, 'd, 'h> {
        image: aluminos_scene::Image,
        entries: alloc::vec::Vec<aluminos_virtio::gpu::MemoryEntry>,
        _domain: &'b Domain<'d, 'h>,
    }
    impl aluminos_virtio::gpu::Backing for ImageBacking<'_, '_, '_> {
        fn image(&self) -> &aluminos_scene::Image { &self.image }
        fn entries(&self) -> &[aluminos_virtio::gpu::MemoryEntry] { &self.entries }
        fn publish(&mut self) { crate::arch::dma::publish(); }
    }
    /// CPU references can exist only while this state is borrowed. Publication
    /// consumes it, so Rust cannot keep a slice alive across device ownership.
    pub struct CpuBuffer<'b, 'd, 'h, 'p> {
        // Retire before Pages::drop can return the frames to the allocator.
        lease: Option<Mapping>,
        pages: Pages<'p>,
        domain: &'b Domain<'d, 'h>,
        address: DmaAddr,
        direction: Direction,
    }
    impl<'b, 'd, 'h, 'p> CpuBuffer<'b, 'd, 'h, 'p> {
        /// Admitted bus address for constructing firmware-owned pointer tables.
        /// The numeric address does not publish the buffer or confer device access.
        pub fn address(&self) -> DmaAddr { self.address }
        pub fn as_bytes(&self) -> &[u8] {
            self.pages.as_bytes()
        }
        pub fn as_bytes_mut(&mut self) -> &mut [u8] {
            self.pages.as_bytes_mut()
        }
        /// Publish initial backing for an explicitly nonsnooping device mapping.
        /// Only CPU-owned pages can be cleaned here; no device accesses or live
        /// shared references are allowed before this ownership transition.
        /// Completion/reuse still needs the separate device retirement contract.
        pub fn publish_nonsnooping(mut self) -> Result<DeviceBuffer<'b,'d,'h,'p>,Error> {
            crate::arch::dma::clean_owned_pages(self.pages.as_bytes_mut())?;
            Ok(self.publish_inner(true))
        }
        pub fn publish(self) -> DeviceBuffer<'b, 'd, 'h, 'p> {
            self.publish_inner(false)
        }
        fn publish_inner(mut self, nonsnooping: bool) -> DeviceBuffer<'b, 'd, 'h, 'p> {
            let base = self.pages.as_bytes_mut().as_mut_ptr();
            let length = self.pages.as_bytes().len();
            crate::arch::dma::publish();
            if let Some(lease) = &mut self.lease {
                lease.handoff(&self.pages, self.direction);
            }
            DeviceBuffer {
                lease: ManuallyDrop::new(self.lease),
                nonsnooping,
                pages: ManuallyDrop::new(self.pages),
                domain: self.domain,
                address: self.address,
                direction: self.direction,
                base,
                length,
            }
        }
    }
    /// No Rust byte references are exposed. Dropping this state permanently
    /// quarantines its allocation (even on unwind); the FrameOwner one-shot
    /// prevents acquiring it anew. Host claims and ACPI table storage are already
    /// permanent. A domain drop cannot reconfigure this immutable board path.
    pub struct DeviceBuffer<'b, 'd, 'h, 'p> {
        // One publication covers all ring fields and subranges. Observing
        // a descriptor or completing a payload does not return the ring.
        lease: ManuallyDrop<Option<Mapping>>,
        nonsnooping: bool,
        pages: ManuallyDrop<Pages<'p>>,
        domain: &'b Domain<'d, 'h>,
        address: DmaAddr,
        direction: Direction,
        base: *mut u8,
        length: usize,
    }
    impl<'b, 'd, 'h, 'p> DeviceBuffer<'b, 'd, 'h, 'p> {
        /// # Safety
        /// All engines that could access this allocation must be quiescent
        /// for the entire borrow. Publish CPU writes before enabling DMA.
        pub(crate) unsafe fn quiescent_bytes_mut(&mut self) -> &mut [u8] {
            unsafe { core::slice::from_raw_parts_mut(self.base, self.length) }
        }
        pub fn address(&self) -> DmaAddr {
            self.address
        }
        pub fn virtual_base(&self) -> usize {
            self.base as usize
        }
        pub fn len(&self) -> usize {
            self.length
        }
        /// Whether this buffer's DMA domain permits direct physical page DMA
        /// (no active second-level IOMMU translation restricting DMA to this
        /// single pre-mapped buffer).
        pub fn supports_direct_dma(&self) -> bool {
            self.domain.supports_direct_dma()
        }
        /// Validate and translate a host physical page extent `[pa, pa + bytes)`
        /// into a controller bus address for direct-PRP DMA.
        pub fn translate_direct_dma(&self, pa: u64, bytes: u64) -> Result<u64, Error> {
            self.domain.map_extent(pa, bytes, u64::MAX)
        }
        /// Replace output-only cyclic samples without exposing a Rust reference
        /// into DMA storage. Device reads are permitted; device writes are not.
        /// The audio owner must check its recycle deadline before and after this
        /// bounded copy and stop on a missed deadline (the data is then invalid).
        /// # Safety
        /// No other CPU may access this range, and the device must never write it.
        /// Source samples must not alias the allocation. This does not itself
        /// establish that hardware consumed the old data or accepted the new data.
        pub unsafe fn write_output_samples(&mut self,offset:usize,samples:&[i16])->Result<(),Error>{
            if offset%2!=0 || samples.len().checked_mul(2).and_then(|n|offset.checked_add(n)).is_none_or(|end|end>self.length) {
                return Err(Error::Bounds);
            }
            for (i,&sample) in samples.iter().enumerate() {
                // SAFETY: checked in-bounds aligned range, retained allocation;
                // output-only ownership and nonaliasing source required above.
                unsafe {self.base.add(offset+i*2).cast::<i16>().write_volatile(sample.to_le());}
            }
            crate::arch::dma::publish();Ok(())
        }
        /// Copy completed payload without exposing a reference into DMA memory.
        /// # Safety
        /// The protocol has returned exclusive ownership of the entire range;
        /// hardware and other CPUs cannot access it until republished. Output
        /// must not alias this allocation. This is not a ring observation API.
        pub unsafe fn read_owned_payload(&self,offset:usize,output:&mut [u8])->Result<(),Error>{
            self.payload_bounds(offset,output.len())?;
            crate::arch::dma::acquire();
            // SAFETY: acquired exclusive CPU-visible RAM, checked complete range,
            // and nonaliasing live output. The acquire barrier also clobbers
            // compiler memory; ring/status observations remain volatile.
            unsafe{core::ptr::copy_nonoverlapping(self.base.add(offset),output.as_mut_ptr(),output.len());}
            Ok(())
        }
        /// Copy completed output from an explicitly nonsnooping mapping.
        /// # Safety
        /// The device protocol has returned the ENTIRE allocation exclusively
        /// to this CPU. No CPU has dirtied it since publication; hardware cannot
        /// access it until republished. Output must not alias this allocation.
        pub unsafe fn read_owned_nonsnooping(&mut self,offset:usize,output:&mut[u8])->Result<(),Error>{
            self.payload_bounds(offset,output.len())?;
            // SAFETY: exclusive ownership of the retained full allocation is
            // required above. The temporary reference cannot escape this call.
            let pages=unsafe{core::slice::from_raw_parts_mut(self.base,self.length)};
            crate::arch::dma::invalidate_owned_pages(pages)?;
            // SAFETY: same exclusive completion/nonaliasing contract above;
            // cache invalidation and completion barriers precede the copy.
            unsafe{self.read_owned_payload(offset,output)}
        }
        /// # Safety
        /// Exclusive protocol ownership as for read_owned_payload; input must
        /// not alias this allocation. Publish the descriptor only after return.
        pub unsafe fn write_owned_payload(&mut self,offset:usize,input:&[u8])->Result<(),Error>{
            self.payload_bounds(offset,input.len())?;
            // SAFETY: exclusive unpublished CPU-visible RAM and nonaliasing
            // source, both covering the checked range. Publish orders the copy.
            unsafe{core::ptr::copy_nonoverlapping(input.as_ptr(),self.base.add(offset),input.len());}
            crate::arch::dma::publish();Ok(())
        }
        /// Republish changed contents to an explicitly nonsnooping consumer.
        /// # Safety
        /// The protocol has returned the ENTIRE retained allocation exclusively
        /// to this CPU. No hardware or other CPU may access it until this call
        /// completes; input must not alias it. This cache operation does not
        /// establish device quiescence or invalidate device address translations.
        pub unsafe fn write_owned_nonsnooping(&mut self,offset:usize,input:&[u8])->Result<(),Error>{
            // SAFETY: the caller supplies exclusive ownership and nonaliasing
            // input; write_owned_payload checks alignment and bounds.
            unsafe{self.write_owned_payload(offset,input)}?;
            // SAFETY: exclusive full-allocation ownership is required above.
            // The reference is temporary and never escapes cache maintenance.
            let pages=unsafe{core::slice::from_raw_parts_mut(self.base,self.length)};
            crate::arch::dma::clean_owned_pages(pages)
        }
        /// Replace an entire inactive scanout surface after its previous flip
        /// retired. Source and destination must be disjoint. The caller retains
        /// exclusive ownership until the transfer has completed.
        pub unsafe fn write_scanout(&mut self, input: &[u8]) -> Result<(),Error> {
            if input.len() != self.length { return Err(Error::Bounds); }
            self.payload_bounds(0, input.len())?;
            // SAFETY: the caller owns the disjoint, retired surface in full.
            let surface = unsafe { core::slice::from_raw_parts_mut(self.base, self.length) };
            crate::arch::dma::write_scanout(surface, input)
        }
        /// Replace page-aligned table pages after context retirement.
        /// # Safety
        /// The caller has exclusive ownership of the allocation. The input
        /// covers page-aligned table bytes at `offset`, is disjoint from the
        /// allocation, and no other dirty bytes require publication.
        pub unsafe fn write_owned_table_pages(&mut self, offset: usize, input: &[u8]) -> Result<(), Error> {
            if offset % 4096 != 0 || input.is_empty() || input.len() % 4096 != 0 {
                return Err(Error::Bounds);
            }
            unsafe { self.write_owned_payload(offset, input) }?;
            // The bounds-checked slice starts on a page boundary within this allocation.
            let pages = unsafe { core::slice::from_raw_parts_mut(self.base.add(offset), input.len()) };
            crate::arch::dma::clean_owned_pages(pages)
        }
        /// # Safety
        /// Exclusive protocol ownership as for write_owned_payload.
        pub unsafe fn fill_owned_payload(&mut self,offset:usize,length:usize,value:u32)->Result<(),Error>{
            self.payload_bounds(offset,length)?;
            for at in (offset..offset+length).step_by(4){
                // SAFETY: checked aligned whole range, exclusive ownership.
                unsafe{self.base.add(at).cast::<u32>().write_volatile(value.to_le());}
            }crate::arch::dma::publish();Ok(())
        }
        fn payload_bounds(&self,offset:usize,length:usize)->Result<(),Error>{
            if offset%4!=0||length%4!=0||offset.checked_add(length).is_none_or(|end|end>self.length){Err(Error::Bounds)}else{Ok(())}
        }
        /// Orders queue availability before MMIO notification. Call after the
        /// driver's volatile availability store and before its doorbell write.
        pub fn before_doorbell(&self) {
            crate::arch::dma::before_doorbell();
        }
        fn check(&self, offset: usize, bytes: usize) -> Result<(), Error> {
            if offset % bytes != 0 || offset.checked_add(bytes).is_none_or(|n| n > self.length) {
                Err(Error::Bounds)
            } else {
                Ok(())
            }
        }
        /// # Safety
        /// Driver owns this aligned queue field or protocol permits concurrent
        /// observation. Validate completion ID/length before accepting ownership.
        pub unsafe fn read_u16(&self, offset: usize) -> Result<u16, Error> {
            self.check(offset, 2)?;
            let value = unsafe { self.base.add(offset).cast::<u16>().read_volatile() };
            crate::arch::dma::acquire();
            Ok(u16::from_le(value))
        }
        /// # Safety
        /// Driver owns this aligned field or the protocol permits concurrent
        /// observation (e.g. an NVMe completion phase). Ownership still needs
        /// the protocol's acquired completion and validated request identity.
        pub unsafe fn read_u32(&self, offset: usize) -> Result<u32, Error> {
            self.check(offset, 4)?;
            let value = unsafe { self.base.add(offset).cast::<u32>().read_volatile() };
            crate::arch::dma::acquire();
            Ok(u32::from_le(value))
        }
        /// # Safety
        /// The driver owns this aligned field. Concurrent device observation
        /// is permitted only when the protocol defines this atomic publication
        /// field; device writes and other CPU writers must be excluded.
        pub unsafe fn write_u32(&mut self,offset:usize,value:u32)->Result<(),Error>{
            self.check(offset,4)?;
            crate::arch::dma::publish();
            unsafe{self.base.add(offset).cast::<u32>().write_volatile(value.to_le());}
            Ok(())
        }
        /// # Safety
        /// Driver exclusively owns this queue field under the device protocol;
        /// hardware must not mutate/read it until the protocol publishes it.
        pub unsafe fn write_u16(&mut self, offset: usize, value: u16) -> Result<(), Error> {
            self.check(offset, 2)?;
            crate::arch::dma::publish();
            unsafe {
                self.base
                    .add(offset)
                    .cast::<u16>()
                    .write_volatile(value.to_le())
            };
            Ok(())
        }
        /// # Safety
        /// Driver owns this aligned 64-bit field or its protocol permits a
        /// volatile 64-bit observation. Validate the value before using it.
        pub unsafe fn read_u64(&self, offset: usize) -> Result<u64, Error> {
            self.check(offset, 8)?;
            let value = unsafe { self.base.add(offset).cast::<u64>().read_volatile() };
            crate::arch::dma::acquire();
            Ok(u64::from_le(value))
        }
        /// # Safety
        /// Driver exclusively owns this aligned 64-bit field. Hardware must
        /// not access it until the protocol publishes the completed update.
        pub unsafe fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), Error> {
            self.check(offset, 8)?;
            crate::arch::dma::publish();
            unsafe { self.base.add(offset).cast::<u64>().write_volatile(value.to_le()) };
            Ok(())
        }
        /// # Safety
        /// Prove this exact requester's hardware can no longer access ANY byte
        /// in the allocation: validated protocol completion for all descriptors,
        /// or completed device reset/quiescence. A used-ring index alone is not
        /// sufficient for the ring allocation itself. No DMA may be resubmitted
        /// using copied addresses while the returned CPU state exists.
        pub unsafe fn reclaim_quiesced(mut self) -> CpuBuffer<'b, 'd, 'h, 'p> {
            // This proof covers one allocation. Other queues on the same
            // requester may still be live, so never drain the entire owner.
            if let Some(lease) = self.lease.as_ref() {
                assert!(derpl_bridge::dma_lease_complete(lease.owner, lease.tag));
            }
            crate::arch::dma::acquire();
            if let Some(lease) = self.lease.as_mut() {
                if self.direction == Direction::Bidirectional {
                    if self.nonsnooping {
                        crate::arch::dma::invalidate_owned_pages(self.pages.as_bytes_mut())
                            .expect("invalidate quiesced DMA pages");
                    }
                    assert!(derpl_bridge::dma_lease_invalidate(lease.owner, lease.tag));
                }
                lease.completed = true;
            }
            let pages = unsafe { ManuallyDrop::take(&mut self.pages) };
            CpuBuffer {
                lease: ManuallyDrop::into_inner(self.lease),
                pages,
                domain: self.domain,
                address: self.address,
                direction: self.direction,
            }
        }
    }
}
