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
    #[cfg(not(test))]
    MappingState(super::transition::Error),
    #[cfg(not(test))]
    MappingTables(&'static str, aluminos_memory::tables::TableError, aluminos_memory::tables::InspectionReport),
    Controller(aluminos_platform::Error),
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

#[derive(Debug)]
pub struct Selection {
    pub local: Range,
    pub io: Range,
    pub gsi_base: u32,
    pub pcat: bool,
}

impl Selection {
    /// Numeric exclusions, not mapping or port-access authority.
    pub fn reserved_mmio(&self) -> [Range; 2] {
        [self.local, self.io]
    }
    pub fn reserved_ports(&self) -> &'static [Range] {
        // PCAT_COMPAT grants the bootstrap owner legacy PIC masking. Reserve
        // both command/data pairs: another owner must not reprogram these PICs.
        // No CF8/CFC configuration mechanism is claimed by this preparation.
        if self.pcat {
            &[
                Range {
                    start: 0x20,
                    len: 2,
                },
                Range {
                    start: 0xa0,
                    len: 2,
                },
            ]
        } else {
            &[]
        }
    }
}

pub fn select<'a>(
    local: u32,
    flags: u32,
    bootstrap: u32,
    entries: impl IntoIterator<Item = aluminos_acpi::interrupts::Entry<'a>>,
) -> Result<Selection, Error> {
    use aluminos_acpi::interrupts::Entry;
    if flags & !1 != 0 || bootstrap >= 255 {
        return Err(Error::Unsupported);
    }
    let (mut address, mut io, mut cpu) = (None, None, false);
    for entry in entries {
        match entry {
            Entry::LocalAddressOverride { address: a } => {
                if address.replace(a).is_some() {
                    return Err(Error::Unsupported);
                }
            }
            Entry::IoApic {
                address, gsi_base, ..
            } => {
                if io.replace((address, gsi_base)).is_some() {
                    return Err(Error::Unsupported);
                }
            }
            Entry::LocalApic { id, flags, .. } if u32::from(id) == bootstrap => {
                if cpu || flags & 1 == 0 || flags & !3 != 0 {
                    return Err(Error::Unsupported);
                }
                cpu = true;
            }
            Entry::LocalX2Apic { id, flags, .. } if id == bootstrap => {
                if cpu || flags & 1 == 0 || flags & !3 != 0 {
                    return Err(Error::Unsupported);
                }
                cpu = true;
            }
            _ => {}
        }
    }
    let (io, gsi_base) = io.ok_or(Error::Unsupported)?;
    if !cpu {
        return Err(Error::Unsupported);
    }
    Ok(Selection {
        local: Range::new(address.unwrap_or(local as u64), 4096)?,
        io: Range::new(io as u64, 4096)?,
        gsi_base,
        pcat: flags & 1 != 0,
    })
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
        if let Some(serial) = acpi.summary().spcr.filter(|s| s.address_space == AddressSpace::SystemMemory) {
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
                active
                    .extend_mapping(mapping)
                    .map_err(|error| match error {
                        super::super::memory::Error::Input(message) => Error::Mapping(message),
                        super::super::memory::Error::State(cause) => Error::MappingState(cause),
                        super::super::memory::Error::Tables(stage, cause, report) => Error::MappingTables(stage, cause, report),
                    })?;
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

    type Clock = super::super::time::DeadlineTimer;
    /// Retains the exact controller/clock initialized and tested below. No second
    /// initialization path or safe constructor can mint this persistent ownership.
    pub(crate) struct Prepared {
        pub(crate) controller: interrupt::Controller<Claim, Claim>,
        pub(crate) clock: Clock,
        pub(crate) _timer_irq: Binding,
        pub(crate) reserved_mmio: [Range; 2],
        pub(crate) reserved_ports: &'static [Range],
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

    /// CPL0, IF=0, no red zone, permanent fatal exception IDT/GDT/TSS/IST; truthful
    /// CPUID.15 and invariant TSC deadline hardware, no migration/TSC adjustment.
    /// PCAT_COMPAT authorizes exclusive mask writes to both legacy PIC data ports;
    /// if absent, firmware supplies no active legacy PIC. No general port authority.
    pub(crate) unsafe fn prepare(
        active: &mut Active,
        acpi: &Acpi,
        image: Image,
        entries: &[&limine::memmap::Entry],
        qualify_timer: bool,
    ) -> Result<(Prepared, Option<Evidence>), Error> {
        let flags: u64;
        unsafe {
            asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags));
        }
        if flags & 512 != 0 {
            return Err(Error::Unsupported);
        }
        let _mask = Mask;
        let madt = aluminos_acpi::interrupts::Madt::parse(acpi.madt()).map_err(Error::Madt)?;
        let max = core::arch::x86_64::__cpuid(0).eax;
        let id = [0x1f, 0xb].into_iter().filter(|&leaf| leaf <= max)
            .map(|leaf| core::arch::x86_64::__cpuid_count(leaf, 0))
            .find(|r| r.ebx & 0xffff != 0)
            .map_or_else(|| core::arch::x86_64::__cpuid(1).ebx >> 24, |r| r.edx);
        let selected = select(
            madt.local_controller_address(),
            madt.flags(),
            id,
            madt.entries(),
        )?;
        validate(acpi, image, entries, &[selected.local, selected.io])?;
        if CLAIMED.swap(true, Ordering::AcqRel) {
            return Err(Error::AlreadyClaimed);
        }
        let roots = active.roots();
        unsafe {
            let local = map(active, selected.local, FIRST_VA)?;
            let io = map(active, selected.io, SECOND_VA)?;
            if active.roots() != roots {
                return Err(Error::Mapping("active roots changed"));
            }
            if selected.pcat {
                asm!("out dx, al", in("dx") 0x21u16, in("al") 0xffu8, options(nostack, preserves_flags));
                asm!("out dx, al", in("dx") 0xa1u16, in("al") 0xffu8, options(nostack, preserves_flags));
            }
            let mut controller = interrupt::Controller::initialize(local, io, selected.gsi_base)
                .map_err(Error::Controller)?;
            let binding = controller.bind_timer().map_err(Error::Binding)?;
            let mut timer = Clock::initialize().map_err(Error::Timer)?;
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

    /// CPL0, IF=0, no red zone, permanent fatal exception IDT/GDT/TSS/IST; truthful
    /// CPUID.15 and invariant TSC deadline hardware, no migration/TSC adjustment.
    /// PCAT_COMPAT authorizes exclusive mask writes to both legacy PIC data ports;
    /// if absent, firmware supplies no active legacy PIC. No general port authority.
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

/// Compatibility type for the shared legacy ITS entry. No value can exist on
/// this architecture: all corresponding operations explicitly reject the call.
#[cfg(feature="test-smp-host")]
pub(crate) struct ServiceRedistributor {pub(crate) home:usize,pub(crate) affinity:u64,pub(crate) frame:NoRedistributor}
#[cfg(feature="test-smp-host")]
pub(crate) enum NoRedistributor {}
#[cfg(feature="test-smp-host")]
impl NoRedistributor {
    pub(crate) fn virtual_base(&self)->usize{match *self{}}
    pub(crate) fn len(&self)->usize{match *self{}}
    pub(crate) fn physical(&self)->u64{match *self{}}
}
#[cfg(feature="test-smp-host")]
pub(crate) struct ServiceRoute {pub(crate) notification:super::smp::ServiceIrq,pub(crate) message:aluminos_platform::MsiMessage}

#[cfg(feature="test-smp-host")]
#[path="irq_service.rs"]
mod service;
#[cfg(feature="test-smp-host")]
pub(crate) use service::{ServiceSource,service_source,prepare_service_irq,add_service_irq};
