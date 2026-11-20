//! Bounded, one-shot bootstrap timer acceptance. Numeric helpers confer no authority.
//! No ITS, MSI, SCI callbacks, SMP, or general uACPI runtime authorization.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidRange,
    Overlap,
    Unsupported,
    Capacity,
    AlreadyClaimed,
    Mapping(&'static str),
    Controller(aluminos_platform::Error),
    Its { phase: &'static str, cause: aluminos_platform::Error, values: [u64;4] },
    Timer(aluminos_platform::Error),
    Binding(aluminos_platform::Error),
    Mmio(aluminos_platform::Error),
    Madt(aluminos_acpi::Error),
    Gtdt(aluminos_acpi::Error),
    Hardware,
    Timeout,
    UnexpectedDelivery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub start: u64,
    pub len: u64,
}
impl Range {
    pub fn new(start: u64, len: u64) -> Result<Self, Error> {
        if len == 0 || start.checked_add(len).is_none() {
            return Err(Error::InvalidRange);
        }
        Ok(Self { start, len })
    }
    fn end(self) -> Result<u64, Error> {
        Self::new(self.start, self.len)?;
        Ok(self.start + self.len)
    }
    fn overlaps(self, other: Self) -> Result<bool, Error> {
        Ok(self.start < other.end()? && other.start < self.end()?)
    }
}
/// `reserved` means exactly Limine RESERVED, never mapped-reserved or bad RAM.
/// Validate ALL map entries (including excluded ones); holes may contain discovered
/// MMIO, but a reserved entry alone never establishes device ownership.
pub fn validate_ranges(
    devices: &[Range],
    map: &[(Range, bool)],
    excluded: &[Range],
) -> Result<(), Error> {
    if map.is_empty()
        || map.len() > 256
        || devices.is_empty()
        || devices.len() > 2
        || excluded.len() > 132
    {
        return Err(Error::Capacity);
    }
    for (i, (range, _)) in map.iter().enumerate() {
        range.end()?;
        for (prior, _) in &map[..i] {
            if range.overlaps(*prior)? {
                return Err(Error::Overlap);
            }
        }
    }
    for range in excluded {
        range.end()?;
    }
    for (i, device) in devices.iter().enumerate() {
        device.end()?;
        if device.start == 0 || device.start % 4096 != 0 || device.len % 4096 != 0 {
            return Err(Error::InvalidRange);
        }
        for prior in &devices[..i] {
            if device.overlaps(*prior)? {
                return Err(Error::Overlap);
            }
        }
        for (range, reserved) in map {
            if !reserved && device.overlaps(*range)? {
                return Err(Error::Overlap);
            }
        }
        for range in excluded {
            if device.overlaps(*range)? {
                return Err(Error::Overlap);
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub struct Evidence {
    pub frequency_hz: u64,
    pub first_count: u64,
    pub cancelled_count: u64,
    pub second_count: u64,
    pub cancel_elapsed_ticks: u64,
    pub roots: [u64; 2],
}

#[cfg(not(test))]
pub use hardware::smoke;
#[cfg(not(test))]
pub(crate) use hardware::{Prepared, prepare};
#[cfg(all(not(test), feature="test-smp-host"))]
pub(crate) use hardware::{ServiceRedistributor, ServiceRoute};

/// Numeric partition check only. The mapping owner additionally requires a
/// completed MADT/MP-authenticated startup receipt before issuing a lease.
pub(crate) fn service_rd_offset(base: usize, len: usize, primary: usize, address: usize)
    -> Result<usize, Error> {
    let offset = address.checked_sub(base).ok_or(Error::InvalidRange)?;
    let end = offset.checked_add(65536).ok_or(Error::InvalidRange)?;
    let primary_end = primary.checked_add(131072).ok_or(Error::InvalidRange)?;
    if base.checked_add(len).is_none() || offset % 65536 != 0
        || end > len || primary_end > len
        || (offset < primary_end && primary < end) {
        return Err(Error::InvalidRange);
    }
    Ok(offset)
}

#[derive(Debug)]
pub struct Selection {
    pub distributor: Range,
    pub redistributors: Range,
}

impl Selection {
    /// Numeric exclusions, not mapping authority. Preserve the entire mapped GICR
    /// region, including frames beyond the bootstrap CPU's selected frame pair.
    pub fn reserved_mmio(&self) -> [Range; 2] {
        [self.distributor, self.redistributors]
    }
    pub fn reserved_ports(&self) -> &'static [Range] {
        &[]
    }
}

pub fn select<'a>(
    bootstrap: u64,
    entries: impl IntoIterator<Item = aluminos_acpi::interrupts::Entry<'a>>,
) -> Result<Selection, Error> {
    use aluminos_acpi::interrupts::Entry;
    let (mut dist, mut region, mut cpu) = (None, None, None);
    for entry in entries {
        match entry {
            Entry::GicDistributor {
                address,
                version,
                gsi_base,
                ..
            } => {
                if version != 3 || gsi_base != 0 || dist.replace(address).is_some() {
                    return Err(Error::Unsupported);
                }
            }
            Entry::GicRedistributor { address, length } => {
                if length == 0
                    || length > 16 * 1024 * 1024
                    || length % 65536 != 0
                    || region
                        .replace(Range::new(address, length as u64)?)
                        .is_some()
                {
                    return Err(Error::Unsupported);
                }
            }
            Entry::GicCpu {
                mpidr,
                flags,
                redistributor,
                ..
            } if mpidr == bootstrap & 0xff00_ffffff => {
                if flags & 1 == 0 || flags & !15 != 0 || cpu.replace(redistributor).is_some() {
                    return Err(Error::Unsupported);
                }
            }
            _ => {}
        }
    }
    let direct = cpu.ok_or(Error::Unsupported)?;
    let redistributors = if direct != 0 {
        let r = Range::new(direct, 131072)?;
        if let Some(region) = region {
            if r.start < region.start || r.end()? > region.end()? {
                return Err(Error::InvalidRange);
            }
        }
        r
    } else {
        region.ok_or(Error::Unsupported)?
    };
    let distributor = Range::new(dist.ok_or(Error::Unsupported)?, 65536)?;
    if distributor.start % 65536 != 0 || redistributors.start % 65536 != 0 {
        return Err(Error::InvalidRange);
    }
    Ok(Selection {
        distributor,
        redistributors,
    })
}
/// Pure GICR_TYPER stride/affinity selection, bounded by the discovered range.
pub fn redistributor_step(
    offset: u64,
    length: u64,
    typer: u64,
    mpidr: u64,
) -> Result<(bool, u64, bool), Error> {
    let stride = if typer & 2 != 0 { 262144 } else { 131072 };
    let next = offset.checked_add(stride).ok_or(Error::InvalidRange)?;
    if offset % 65536 != 0 || next > length {
        return Err(Error::InvalidRange);
    }
    let affinity = (mpidr & 0xffffff) | ((mpidr >> 8) & 0xff000000);
    Ok((typer >> 32 == affinity, next, typer & 16 != 0))
}

#[cfg(not(test))]
mod hardware {

    use super::super::{interrupt, memory::Active};
    use super::*;
    use crate::boot_memory::Image;
    use aluminos_acpi::{Acpi, AddressSpace};
    use aluminos_memory::{
        Mapping, MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange,
    };
    use aluminos_platform::{Binding, InterruptController, Timer};
    use core::{
        arch::asm,
        mem::ManuallyDrop,
        ptr::NonNull,
        sync::atomic::{AtomicBool, Ordering},
    };
    static CLAIMED: AtomicBool = AtomicBool::new(false);
    const POLLS: usize = 20_000_000;
    const INTERVAL_NS: u64 = 10_000_000;
    const TIMEOUT_NS: u64 = 1_000_000_000;
    // Virtual addresses only, never device discovery. Distinct from boot serial,
    // transition, display, and mapping-smoke windows; Active rejects VA collisions.
    const FIRST_VA: u64 = 0x5000_0000;
    const SECOND_VA: u64 = 0x5100_0000;

    // Private permanent reservation: constructed only after complete classification
    // and the irreversible one-shot claim. Active retains page tables, and the
    // caller retains Active/image/firmware resources for the remaining boot lifetime.
    pub(crate) struct Claim {
        _range: Range,
    }
    fn validate(
        acpi: &Acpi,
        image: Image,
        entries: &[&limine::memmap::Entry],
        devices: &[Range],
    ) -> Result<(), Error> {
        if entries.is_empty() || entries.len() > 256 {
            return Err(Error::Capacity);
        }
        let mut map = [(Range { start: 0, len: 1 }, false); 256];
        for (slot, e) in map.iter_mut().zip(entries) {
            use limine::memmap::*;
            if !matches!(
                e.type_,
                MEMMAP_USABLE
                    | MEMMAP_RESERVED
                    | MEMMAP_ACPI_RECLAIMABLE
                    | MEMMAP_ACPI_NVS
                    | MEMMAP_BAD_MEMORY
                    | MEMMAP_BOOTLOADER_RECLAIMABLE
                    | MEMMAP_EXECUTABLE_AND_MODULES
                    | MEMMAP_FRAMEBUFFER
                    | MEMMAP_MAPPED_RESERVED
            ) {
                return Err(Error::Unsupported);
            }
            *slot = (Range::new(e.base, e.length)?, e.type_ == MEMMAP_RESERVED);
        }
        let mut excluded = [Range { start: 0, len: 1 }; 132];
        let length = image
            .virtual_end
            .checked_sub(image.virtual_start)
            .ok_or(Error::InvalidRange)?;
        excluded[0] = Range::new(image.physical, length)?;
        let regions = acpi.retained_regions().ok_or(Error::InvalidRange)?;
        if regions.is_empty() || regions.len() > 128 {
            return Err(Error::Capacity);
        }
        let mut n = 1;
        for r in regions {
            excluded[n] = Range::new(r.start, r.length)?;
            n += 1;
        }
        let serial = acpi.summary().spcr.ok_or(Error::Unsupported)?;
        if serial.address_space == AddressSpace::SystemMemory {
            excluded[n] = Range::new(serial.base & !4095, 4096)?;
            n += 1;
        }
        validate_ranges(devices, &map[..entries.len()], &excluded[..n])
    }
    // Safety is inherited from smoke: exclusive authentic MMIO, all RAM excluded,
    // sole CPU, original takeover controls, permanent tables/backing, no aliases.
    unsafe fn map(
        active: &mut Active,
        range: Range,
        va: u64,
    ) -> Result<interrupt::MmioRegion<Claim>, Error> {
        // 32 leaf pages plus up to three ancestors stay below the 64-write
        // publication journal. Entire region is authorized before any chunk.
        let mut offset = 0;
        while offset < range.len {
            let length = (range.len - offset).min(32 * 4096);
            let mapping = Mapping::new(
                VirtRange::new(VirtAddr::new(va + offset), length)
                    .map_err(|_| Error::InvalidRange)?,
                PhysRange::new(PhysAddr::new(range.start + offset), length)
                    .map_err(|_| Error::InvalidRange)?,
                Permissions::ReadWrite,
                MemoryKind::Device,
            )
            .map_err(|_| Error::InvalidRange)?;
            unsafe {
                active.extend_mapping(mapping).map_err(Error::Mapping)?;
            }
            offset += length;
        }
        unsafe {
            interrupt::MmioRegion::new(
                Claim { _range: range },
                NonNull::new(core::ptr::with_exposed_provenance_mut(va as usize))
                    .ok_or(Error::InvalidRange)?,
                range.start,
                range.len as usize,
            )
            .map_err(Error::Mmio)
        }
    }
    fn after(timer: &Clock, delta: u64) -> Result<u64, Error> {
        timer
            .now_ns()
            .map_err(Error::Timer)?
            .checked_add(delta)
            .ok_or(Error::InvalidRange)
    }
    // Both a real counter deadline and an iteration cap: no HLT/WFI whose return
    // would depend on the very interrupt being tested. Backwards/stopped counters fail.
    fn wait(timer: &Clock, binding: &Binding, expected: u64, quiet: bool) -> Result<u64, Error> {
        let start = timer.now_ticks();
        let duration = aluminos_platform::ns_to_ticks(
            if quiet { INTERVAL_NS * 2 } else { TIMEOUT_NS },
            timer.frequency(),
        )
        .map_err(Error::Timer)?;
        for _ in 0..POLLS {
            let count = binding.count();
            if count > expected || (quiet && count != expected) {
                return Err(Error::UnexpectedDelivery);
            }
            let elapsed = timer
                .now_ticks()
                .checked_sub(start)
                .ok_or(Error::Hardware)?;
            if binding.count() > expected {
                return Err(Error::UnexpectedDelivery);
            }
            if !quiet && count == expected {
                return Ok(elapsed);
            }
            if elapsed >= duration {
                return if quiet {
                    Ok(elapsed)
                } else {
                    Err(Error::Timeout)
                };
            }
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
    fn exercise(timer: &mut Clock, binding: &Binding, roots: [u64; 2]) -> Result<Evidence, Error> {
        if binding.count() != 0 {
            return Err(Error::UnexpectedDelivery);
        }
        timer
            .arm_deadline(after(timer, INTERVAL_NS)?)
            .map_err(Error::Timer)?;
        wait(timer, binding, 1, false)?;
        // Drain a complete quiet interval after first delivery, then prove a new,
        // future compare cancels BEFORE expiry. A slow host does not get a false pass.
        wait(timer, binding, 1, true)?;
        let deadline = after(timer, INTERVAL_NS)?;
        timer.arm_deadline(deadline).map_err(Error::Timer)?;
        timer.cancel();
        if timer.now_ns().map_err(Error::Timer)? >= deadline {
            return Err(Error::Timeout);
        }
        let elapsed = wait(timer, binding, 1, true)?;
        timer
            .arm_deadline(after(timer, INTERVAL_NS)?)
            .map_err(Error::Timer)?;
        wait(timer, binding, 2, false)?;
        timer.cancel();
        wait(timer, binding, 2, true)?;
        Ok(Evidence {
            frequency_hz: timer.frequency(),
            first_count: 1,
            cancelled_count: 1,
            second_count: 2,
            cancel_elapsed_ticks: elapsed,
            roots,
        })
    }

    type Clock = super::super::time::GenericTimer;
    /// Retains the exact controller/clock initialized and tested below. No second
    /// initialization path or safe constructor can mint this persistent ownership.
    pub(crate) struct Prepared {
        pub(crate) controller: interrupt::Controller<Claim, Claim>,
        // Only the bounded primary token can access CPU0's frames. The full
        // mapping is retained here without a register-access API, then consumed
        // once into the service RD token. AP startup uses its separately audited
        // raw handoff and relinquishes RD configuration before publishing ready.
        redistributors: Option<ManuallyDrop<interrupt::MmioRegion<Claim>>>,
        primary_offset: usize,
        #[cfg(feature="test-smp-host")]
        service_its: Option<interrupt::Its<crate::acpi_host::ItsMapping,
            crate::frame_owner::Pages<'static>, ManuallyDrop<interrupt::MmioRegion<Claim>>>>,
        #[cfg(feature="test-smp-host")]
        service_home: Option<usize>,
        pub(crate) clock: Clock,
        pub(crate) _timer_irq: Binding,
        pub(crate) reserved_mmio: [Range; 2],
        pub(crate) reserved_ports: &'static [Range],
    }
    #[cfg(feature="test-smp-host")]
    pub(crate) struct ServiceRedistributor {
        pub(crate) frame: interrupt::MmioRegion<ManuallyDrop<interrupt::MmioRegion<Claim>>>,
        pub(crate) affinity: u64,
        pub(crate) home: usize,
    }
    /// Completed fixed-target route. Only read-only notification state and the
    /// device's MSI programming values leave the CPU0-owned controller.
    #[cfg(feature="test-smp-host")]
    pub(crate) struct ServiceRoute {
        pub(crate) notification: super::super::smp::ServiceIrq,
        pub(crate) message: aluminos_platform::MsiMessage,
    }
    #[cfg(feature="test-smp-host")]
    fn service_table(frames: &'static crate::frame_owner::Frames, pages: u64,
        _proof: &crate::acpi_host::ItsMapping)
        -> Result<interrupt::TableMemory<crate::frame_owner::Pages<'static>>, Error> {
        let owner=frames.allocate(pages,16).map_err(|_|Error::Capacity)?;
        let physical=owner.range().start().get();
        let base=NonNull::new(core::ptr::with_exposed_provenance_mut(owner.address()))
            .ok_or(Error::InvalidRange)?;
        let len=usize::try_from(pages.checked_mul(4096).ok_or(Error::InvalidRange)?)
            .map_err(|_|Error::InvalidRange)?;
        if !interrupt::its_table_extent_is_valid(owner.address(),physical,len) {
            return Err(Error::InvalidRange);
        }
        // SAFETY: real exclusive Frames allocation with permanent Normal-WB
        // inner-shareable HHDM, aligned VA/PA and no outstanding slice borrow.
        // The dedicated mapping retains the admitted virt/KVM ITS coherence
        // proof. Initialization consumes all tables before publishing any pointer.
        unsafe { interrupt::TableMemory::new(owner,base,physical,len) }.map_err(Error::Mmio)
    }
    #[cfg(feature="test-smp-host")]
    impl Prepared {
        pub(crate) fn initialize_service_its(&mut self, mapping: crate::acpi_host::ItsMapping,
            target: ServiceRedistributor, frames: &'static crate::frame_owner::Frames)
            -> Result<ServiceRoute, Error> {
            if self.service_its.is_some() { return Err(Error::AlreadyClaimed); }
            let device=mapping.device_id();
            // BASER entries are at most 32 bytes in the supported direct format.
            // Bound allocation before any hardware publication; one event suffices
            // for the fixed worker's RX/TX notification, with a two-event ITT.
            let device_bytes=(u64::from(device)+1).checked_mul(32).ok_or(Error::InvalidRange)?;
            let device_pages=device_bytes.div_ceil(65536).checked_mul(16).ok_or(Error::InvalidRange)?;
            if device_pages>4096 { return Err(Error::Capacity); }
            let memory=interrupt::ItsMemory {
                commands:service_table(frames,16,&mapping)?,
                devices:service_table(frames,device_pages,&mapping)?,
                collections:service_table(frames,16,&mapping)?,
                itt:service_table(frames,16,&mapping)?,
                properties:service_table(frames,16,&mapping)?,
                pending:service_table(frames,16,&mapping)?,
            };
            let physical=mapping.physical();
            let base=NonNull::new(core::ptr::with_exposed_provenance_mut(mapping.address()))
                .ok_or(Error::InvalidRange)?;
            // SAFETY: dedicated Host claim proves exclusive authentic 128 KiB
            // Device mapping; its real permanent owner is consumed here.
            let regs=unsafe { interrupt::MmioRegion::new(mapping,base,physical,131072) }
                .map_err(Error::Mmio)?;
            // SAFETY: Runtime checked installed CPU0 foreground and masked IRQs.
            // Owned source proves MADT/IORT/requester and coherent direct virt/KVM
            // transport, with MSI/MSI-X still disabled. Target startup finished;
            // no AP writes RD after readiness. Bootstrap rejected enabled LPIs
            // on every RD, and this is the first service route. All resources enter
            // Its's permanent retention before hardware publication or failure.
            let mut its=unsafe { interrupt::Its::initialize(&mut self.controller,target.frame,
                target.affinity,regs,memory,device,1) }.map_err(|e|Error::Its {
                    phase:e.phase,cause:e.cause,values:e.values })?;
            let (binding,message)=its.allocate_msi().map_err(Error::Binding)?;
            let binding=alloc::boxed::Box::leak(alloc::boxed::Box::new(binding));
            let notification=super::super::smp::install_service_lpi(target.home,binding)
                .map_err(|_|Error::Unsupported)?;
            its.unmask(binding).map_err(Error::Binding)?;
            self.service_its=Some(its);
            self.service_home=Some(target.home);
            Ok(ServiceRoute { notification,message })
        }
        pub(crate) fn add_service_requester(&mut self,source:crate::acpi_host::ItsRequester)
            -> Result<ServiceRoute,Error> {
            let home=self.service_home.ok_or(Error::AlreadyClaimed)?;
            let its=self.service_its.as_mut().ok_or(Error::AlreadyClaimed)?;
            if its.address()!=source.address() {return Err(Error::Unsupported);}
            // SAFETY: sealed Host receipt proves the current requester's live
            // IORT/direct-coherent-MSI domain and disabled interrupts. Runtime
            // checked CPU0 foreground/mask. The original ITS/RD owners remain
            // retained; only fresh disjoint ITT/LPI slots are allocated.
            let (binding,message)=unsafe {its.allocate_device_msi(source.device_id())}.map_err(Error::Binding)?;
            let binding=alloc::boxed::Box::leak(alloc::boxed::Box::new(binding));
            let notification=super::super::smp::install_service_lpi(home,binding).map_err(|_|Error::Unsupported)?;
            its.unmask(binding).map_err(Error::Binding)?;
            Ok(ServiceRoute{notification,message})
        }
        pub(crate) fn take_service_redistributor(&mut self,
            started: super::super::smp::StartedRedistributor)
            -> Result<ServiceRedistributor, Error> {
            let (home, affinity, address) = started.into_parts().map_err(|_| Error::Unsupported)?;
            let region = self.redistributors.as_ref().ok_or(Error::AlreadyClaimed)?;
            let offset = service_rd_offset(region.virtual_base(), region.len(),
                self.primary_offset, address)?;
            let physical = region.physical().checked_add(offset as u64)
                .ok_or(Error::InvalidRange)?;
            let base = NonNull::new(core::ptr::with_exposed_provenance_mut(address))
                .ok_or(Error::InvalidRange)?;
            let owner = self.redistributors.take().ok_or(Error::AlreadyClaimed)?;
            // SAFETY: the actual retained mapping owner is consumed, not recreated
            // from numeric evidence. Startup receipt authenticates the destination
            // and completion of all AP RD writes. The checked RD extent excludes
            // CPU0's RD/SGI pair and every other PE's disjoint frame. Runtime calls
            // only on CPU0 under its foreground/mask guard; no second lease exists.
            // ManuallyDrop preserves backing on any constructor/setup failure.
            let frame = unsafe { interrupt::MmioRegion::new(owner, base, physical, 65536) }
                .map_err(Error::Mmio)?;
            Ok(ServiceRedistributor { frame, affinity, home })
        }
    }
    struct Mask;
    impl Drop for Mask {
        fn drop(&mut self) {
            unsafe {
                interrupt::disable_local();
            }
        }
    }

    /// Run once, after every additive mapping/probe and before display borrowing.
    /// Any failure is fatal for this boot; do not retry or reclaim any backing.
    /// # Safety
    /// Sole bootstrap CPU, no other controller/timer owners, firmware relinquished
    /// devices; authentic complete unchanged Limine map, retained Acpi and Image
    /// belonging to this Active. Active/image/ACPI and all fault-handler resources
    /// must remain permanently alive even on error/unwind. No DMA/remapping owners,
    /// no aliases of claimed MMIO, no later table/control/descriptor changes.
    /// Original takeover controls and local masks must still hold. All image data
    /// (including IRQ storage/stack) is retained RW/NX, text RX. Interrupt handlers
    /// cannot call Rust, allocate, or borrow foreground state. Architecture-specific
    /// privilege/access, counter-stability and entry requirements are below.

    /// Actual nontrapping EL1t, DAIF=1111; EL2/3 permit GIC system registers and
    /// CNTP/CNTPCT/CNTFRQ. Stable truthful CNTFRQ and physical counter epoch.
    /// Entire interrupt::stack_extent() must be owned image RW/NX, never reused.
    pub(crate) unsafe fn prepare(
        active: &mut Active,
        acpi: &Acpi,
        image: Image,
        entries: &[&limine::memmap::Entry],
        qualify_timer: bool,
    ) -> Result<(Prepared, Option<Evidence>), Error> {
        let (daif, el, sp, mpidr): (u64, u64, u64, u64);
        unsafe {
            asm!("mrs {0}, daif", "mrs {1}, CurrentEL", "mrs {2}, SPSel", "mrs {3}, mpidr_el1", out(reg) daif, out(reg) el, out(reg) sp, out(reg) mpidr, options(nostack,preserves_flags));
        }
        if daif != 0x3c0 || el != 4 || sp != 0 {
            return Err(Error::Unsupported);
        }
        let _mask = Mask;
        let (stack, end) = interrupt::stack_extent();
        image
            .physical_range(stack, end)
            .ok_or(Error::InvalidRange)?;
        let madt = aluminos_acpi::interrupts::Madt::parse(acpi.madt()).map_err(Error::Madt)?;
        let selected = select(mpidr, madt.entries())?;
        let gtdt = aluminos_acpi::interrupts::Gtdt::parse(
            acpi.gtdt()
                .ok_or(Error::Gtdt(aluminos_acpi::Error::MissingTable(*b"GTDT")))?,
        )
        .map_err(Error::Gtdt)?
        .physical_el1;
        if !(16..32).contains(&gtdt.interrupt) || gtdt.flags & !7 != 0 || gtdt.flags & 2 != 0 {
            return Err(Error::Timer(aluminos_platform::Error::Unsupported));
        }
        validate(
            acpi,
            image,
            entries,
            &[selected.distributor, selected.redistributors],
        )?;
        if CLAIMED.swap(true, Ordering::AcqRel) {
            return Err(Error::AlreadyClaimed);
        }
        let roots = active.roots();
        unsafe {
            let dist = map(active, selected.distributor, FIRST_VA)?;
            let region = map(active, selected.redistributors, SECOND_VA)?;
            if active.roots() != roots {
                return Err(Error::Mapping("active roots changed"));
            }
            let (mut offset, mut found) = (0u64, None);
            for _ in 0..128 {
                if offset
                    .checked_add(131072)
                    .is_none_or(|end| end > selected.redistributors.len)
                {
                    return Err(Error::InvalidRange);
                }
                if (region.read32(offset as usize + 0xffe8) >> 4) & 15 != 3
                    || region.read32(offset as usize) & 1 != 0 {
                    return Err(Error::Unsupported);
                }
                let (matches, next, last) = redistributor_step(
                    offset,
                    selected.redistributors.len,
                    region.read64(offset as usize + 8),
                    mpidr,
                )?;
                if matches && found.replace(offset).is_some() {
                    return Err(Error::Unsupported);
                }
                offset = next;
                if last || offset == selected.redistributors.len {
                    break;
                }
            }
            let offset = found.ok_or(Error::Unsupported)?;
            // Partition CPU0 access from the retained full mapping. Claim is
            // private and the primary range is selected by the authenticated scan.
            // No full-region register access is exposed after this point.
            let region = ManuallyDrop::new(region);
            let redist = interrupt::MmioRegion::new(
                Claim { _range: Range { start: selected.redistributors.start + offset, len: 131072 } },
                NonNull::new(core::ptr::with_exposed_provenance_mut(
                    (SECOND_VA + offset) as usize,
                ))
                .ok_or(Error::InvalidRange)?,
                selected.redistributors.start + offset,
                131072,
            )
            .map_err(Error::Mmio)?;
            let mut controller =
                interrupt::Controller::initialize(dist, redist).map_err(Error::Controller)?;
            let trigger = if gtdt.flags & 1 != 0 {
                aluminos_platform::Trigger::Edge
            } else {
                aluminos_platform::Trigger::Level
            };
            let binding = controller
                .bind(gtdt.interrupt, trigger, aluminos_platform::Polarity::High)
                .map_err(Error::Binding)?;
            let mut timer = Clock::initialize(&binding, gtdt.flags).map_err(Error::Timer)?;
            let evidence = if qualify_timer {
                controller.unmask(&binding).map_err(Error::Binding)?;
                interrupt::enable_local();
                let result = exercise(&mut timer, &binding, roots);
                interrupt::disable_local();
                timer.cancel();
                controller.mask(&binding).map_err(Error::Binding)?;
                Some(result?)
            } else {
                timer.cancel();
                controller.mask(&binding).map_err(Error::Binding)?;
                None
            };
            Ok((
                Prepared {
                    controller,
                    redistributors: Some(region),
                    primary_offset: offset as usize,
                    #[cfg(feature="test-smp-host")]
                    service_its: None,
                    #[cfg(feature="test-smp-host")]
                    service_home: None,
                    clock: timer,
                    _timer_irq: binding,
                    reserved_mmio: selected.reserved_mmio(),
                    reserved_ports: selected.reserved_ports(),
                },
                evidence,
            ))
        }
    }
    /// Run once, after every additive mapping/probe and before display borrowing.
    /// Any failure is fatal for this boot; do not retry or reclaim any backing.
    /// # Safety
    /// Sole bootstrap CPU, no other controller/timer owners, firmware relinquished
    /// devices; authentic complete unchanged Limine map, retained Acpi and Image
    /// belonging to this Active. Active/image/ACPI and all fault-handler resources
    /// must remain permanently alive even on error/unwind. No DMA/remapping owners,
    /// no aliases of claimed MMIO, no later table/control/descriptor changes.
    /// Original takeover controls and local masks must still hold. All image data
    /// (including IRQ storage/stack) is retained RW/NX, text RX. Interrupt handlers
    /// cannot call Rust, allocate, or borrow foreground state. Architecture-specific
    /// privilege/access, counter-stability and entry requirements are below.

    /// Actual nontrapping EL1t, DAIF=1111; EL2/3 permit GIC system registers and
    /// CNTP/CNTPCT/CNTFRQ. Stable truthful CNTFRQ and physical counter epoch.
    /// Entire interrupt::stack_extent() must be owned image RW/NX, never reused.
    pub unsafe fn smoke(
        active: &mut Active,
        acpi: &Acpi,
        image: Image,
        entries: &[&limine::memmap::Entry],
    ) -> Result<Evidence, Error> {
        // SAFETY: identical caller contract; the one production preparation path
        // performs the unchanged smoke, and its controller retains MMIO forever.
        unsafe { prepare(active, acpi, image, entries, true).map(|(_, evidence)| evidence.expect("timer qualification requested")) }
    }
}

// Same retained mapping used by prepare; never a physical discovery address.
#[cfg(feature="test-smp")]
pub(crate) const SECONDARY_GICR_VA: usize = 0x5100_0000;

#[cfg(feature="test-smp-host")]
#[path="irq_service.rs"]
mod service;
#[cfg(feature="test-smp-host")]
pub(crate) use service::{ServiceSource,service_source,prepare_service_irq,add_service_irq};
