//! Sole-bootstrap-thread uACPI Host. No C code runs in assembly interrupt entry.
//! Construction is an unsafe platform capability transfer; see ADR0023.
use aluminos_acpi::host::{HostError, Result};
use core::num::NonZeroUsize;

/// First failed native allocation; retained even if later calls succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllocationFailure {
    pub reason: AllocationFailureReason,
    pub requested_bytes: usize,
    pub live_allocations: usize,
    pub ledger_capacity: usize,
    pub heap_used_bytes: usize,
    pub heap_capacity_bytes: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocationFailureReason {
    /// Fallible ledger reservation failed (metadata heap exhaustion or overflow).
    LedgerCapacity,
    Layout,
    Heap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    start: u64,
    end: u64,
}
impl Span {
    pub fn new(start: u64, bytes: u64) -> Result<Self> {
        let end = start.checked_add(bytes).ok_or(HostError::Invalid)?;
        if bytes == 0 {
            return Err(HostError::Invalid);
        }
        Ok(Self { start, end })
    }
    pub fn start(self) -> u64 {
        self.start
    }
    pub fn bytes(self) -> u64 {
        self.end - self.start
    }
    pub fn contains(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }
    pub fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
    pub fn pages(self) -> Result<Self> {
        let start = self.start & !4095;
        let end = self.end.checked_add(4095).ok_or(HostError::Invalid)? & !4095;
        Self::new(start, end - start)
    }
}
/// Authenticate all page backing, not only the bytes named by an AML request.
pub(crate) fn authorize_pages(
    request: Span,
    allowed: impl Iterator<Item = Span>,
    excluded: impl Iterator<Item = Span>,
) -> Result<Span> {
    let pages = request.pages()?;
    if !allowed.into_iter().any(|r| r.contains(pages))
        || excluded.into_iter().any(|r| r.overlaps(pages))
    {
        return Err(HostError::Denied);
    }
    Ok(pages)
}
#[derive(Debug)]
pub(crate) struct SemaphoreState {
    units: u32,
    waiters: usize,
}
impl SemaphoreState {
    pub(crate) fn new(units: u32) -> Self {
        Self { units, waiters: 0 }
    }
    pub(crate) fn take(&mut self) -> bool {
        if self.units == 0 {
            false
        } else {
            self.units -= 1;
            true
        }
    }
    pub(crate) fn signal(&mut self) -> Result<()> {
        self.units = self.units.checked_add(1).ok_or(HostError::NoMemory)?;
        Ok(())
    }
    pub(crate) fn enter_wait(&mut self) -> Result<()> {
        self.waiters = self.waiters.checked_add(1).ok_or(HostError::NoMemory)?;
        Ok(())
    }
    pub(crate) fn leave_wait(&mut self) {
        self.waiters = self.waiters.checked_sub(1).expect("waiter accounting");
    }
    pub(crate) fn releasable(&self) -> Result<()> {
        if self.waiters == 0 {
            Ok(())
        } else {
            Err(HostError::Denied)
        }
    }
}
extern crate alloc;
/// Metadata is owned by the permanent Host, independently of client allocations.
/// Production callers mask interrupts for reserve; record/remove never allocate.
pub(crate) struct AllocationLedger(alloc::vec::Vec<(usize, usize)>);
impl AllocationLedger {
    pub(crate) const fn new() -> Self { Self(alloc::vec::Vec::new()) }
    pub(crate) fn reserve(&mut self, additional: usize) -> Result<()> {
        self.0.try_reserve(additional).map_err(|_| HostError::NoMemory)
    }
    pub(crate) fn record(&mut self, pointer: usize, bytes: usize) {
        assert!(self.0.len() < self.0.capacity(), "unreserved allocation record");
        self.0.push((pointer, bytes));
    }
    pub(crate) fn remove(&mut self, pointer: usize, bytes: usize) -> Result<()> {
        let index = self.0.iter().position(|entry| *entry == (pointer, bytes))
            .ok_or(HostError::Invalid)?;
        self.0.swap_remove(index);
        Ok(())
    }
    pub(crate) fn len(&self) -> usize { self.0.len() }
    pub(crate) fn capacity(&self) -> usize { self.0.capacity() }
}
/// Never-reused IDs prevent stale handles from aliasing recycled storage.
pub(crate) struct Pool<T, const N: usize> {
    slots: [Option<(NonZeroUsize, T)>; N],
    next: usize,
}
impl<T, const N: usize> Pool<T, N> {
    pub(crate) const fn new() -> Self {
        Self {
            slots: [const { None }; N],
            next: 1,
        }
    }
    pub(crate) fn available(&self) -> Result<()> {
        if self.next == 0 || !self.slots.iter().any(Option::is_none) {
            Err(HostError::NoMemory)
        } else {
            Ok(())
        }
    }
    pub(crate) fn insert(&mut self, value: T) -> Result<NonZeroUsize> {
        self.available()?;
        let id = NonZeroUsize::new(self.next).ok_or(HostError::NoMemory)?;
        self.next = self.next.checked_add(1).unwrap_or(0);
        *self.slots.iter_mut().find(|s| s.is_none()).unwrap() = Some((id, value));
        Ok(id)
    }
    pub(crate) fn get(&self, id: NonZeroUsize) -> Result<&T> {
        self.slots
            .iter()
            .flatten()
            .find(|(key, _)| *key == id)
            .map(|(_, v)| v)
            .ok_or(HostError::Invalid)
    }
    pub(crate) fn get_mut(&mut self, id: NonZeroUsize) -> Result<&mut T> {
        self.slots
            .iter_mut()
            .flatten()
            .find(|(key, _)| *key == id)
            .map(|(_, v)| v)
            .ok_or(HostError::Invalid)
    }
    pub(crate) fn remove(&mut self, id: NonZeroUsize) -> Result<T> {
        self.slots
            .iter_mut()
            .find(|s| s.as_ref().is_some_and(|(key, _)| *key == id))
            .and_then(Option::take)
            .map(|(_, v)| v)
            .ok_or(HostError::Invalid)
    }
    fn iter(&self) -> impl Iterator<Item = (NonZeroUsize, &T)> {
        self.slots.iter().flatten().map(|(id, v)| (*id, v))
    }
}
pub(crate) struct MaskStack<T, const N: usize> {
    entries: [Option<(usize, T)>; N],
    len: usize,
    next: usize,
}
impl<T, const N: usize> MaskStack<T, N> {
    pub(crate) const fn new() -> Self {
        Self {
            entries: [const { None }; N],
            len: 0,
            next: 1,
        }
    }
    fn available(&self) -> Result<()> {
        if self.len == N || self.next == 0 {
            Err(HostError::NoMemory)
        } else {
            Ok(())
        }
    }
    pub(crate) fn push(&mut self, value: T) -> Result<usize> {
        self.available()?;
        let id = self.next;
        self.next = id.checked_add(1).unwrap_or(0);
        self.entries[self.len] = Some((id, value));
        self.len += 1;
        Ok(id)
    }
    pub(crate) fn pop(&mut self, id: usize) -> Result<T> {
        if self.len == 0 || self.entries[self.len - 1].as_ref().unwrap().0 != id {
            return Err(HostError::Denied);
        }
        self.len -= 1;
        Ok(self.entries[self.len].take().unwrap().1)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sci {
    pub request: u32,
    pub gsi: u32,
    pub trigger: aluminos_platform::Trigger,
    pub polarity: aluminos_platform::Polarity,
}
#[derive(Debug, PartialEq, Eq)]
pub enum InitError {
    Firmware,
    WritableFacsRequired(u64),
    Capacity,
    Resource,
    Clock,
}
/// Pure firmware preflight: global-lock atomics bypass Host::memory_write.
pub fn firmware_policy(fadt: &[u8], madt: &[u8]) -> core::result::Result<Option<Sci>, InitError> {
    if let Some(address) =
        aluminos_acpi::shared_firmware_address(fadt).map_err(|_| InitError::Firmware)?
    {
        return Err(InitError::WritableFacsRequired(address));
    }
    sci_route(fadt, madt)
}
fn sci_route(fadt: &[u8], madt: &[u8]) -> core::result::Result<Option<Sci>, InitError> {
    use aluminos_acpi::interrupts::{Entry, Madt};
    use aluminos_platform::{Polarity, Trigger};
    aluminos_acpi::parse_psci(fadt).map_err(|_| InitError::Firmware)?;
    let fadt = &fadt[..u32::from_le_bytes(fadt[4..8].try_into().unwrap()) as usize];
    let flags = u32::from_le_bytes(fadt[112..116].try_into().unwrap());
    if flags & (1 << 20) != 0 {
        return Ok(None);
    }
    let request = u16::from_le_bytes([fadt[46], fadt[47]]) as u32;
    if request == 0 {
        return Err(InitError::Firmware);
    }
    let mut sci = Sci {
        request,
        gsi: request,
        trigger: Trigger::Level,
        polarity: Polarity::Low,
    };
    let mut found = false;
    for entry in Madt::parse(madt)
        .map_err(|_| InitError::Firmware)?
        .entries()
    {
        if let Entry::SourceOverride {
            bus,
            source,
            gsi,
            flags,
        } = entry
        {
            if source as u32 != request {
                continue;
            }
            if found || bus != 0 || flags & !15 != 0 {
                return Err(InitError::Firmware);
            }
            found = true;
            sci.gsi = gsi;
            sci.polarity = match flags & 3 {
                0 | 3 => Polarity::Low,
                1 => Polarity::High,
                _ => return Err(InitError::Firmware),
            };
            sci.trigger = match (flags >> 2) & 3 {
                0 | 3 => Trigger::Level,
                1 => Trigger::Edge,
                _ => return Err(InitError::Firmware),
            };
        }
    }
    Ok(Some(sci))
}

#[cfg(not(test))]
pub use native::{BootstrapHost, Config};
#[cfg(not(test))]
mod native {
    use super::*;
    use crate::{
        arch::{
            interrupt::Barrier,
            memory::Active,
            runtime::{Binding, InterruptState as Mask, PortRange, Runtime},
        },
        boot_memory::Image,
        heap::BootstrapHeap,
    };
    use aluminos_acpi::{Acpi, host::*, pci::Mcfg};
    use aluminos_memory::{
        Mapping, MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange,
    };
    use aluminos_platform::{OrderingBackend, work::WorkQueue};
    use core::{
        alloc::{GlobalAlloc, Layout},
        cell::UnsafeCell,
        ptr::NonNull,
        sync::atomic::{AtomicBool, Ordering},
    };
    const OBJECTS: usize = 256;
    const MAPS: usize = 128;
    /// All slices describe authenticated, permanently retained resources, not
    /// permissions inferred from firmware's request alone. See unsafe new.
    pub struct Config {
        pub entries: &'static [&'static limine::memmap::Entry],
        pub shared_firmware: Option<aluminos_acpi::SharedFirmware>,
        pub image: Image,
        pub aperture: VirtRange,
        pub mmio: &'static [Span],
        pub excluded_devices: &'static [Span],
        pub ports: &'static [Span],
        pub excluded_ports: &'static [Span],
    }
    #[derive(Clone, Copy)]
    struct CachedMap {
        physical: Span,
        virtual_start: u64,
    }
    #[derive(Clone, Copy)]
    struct Lease {
        pointer: usize,
        physical: Span,
    }
    struct Port {
        span: Span,
        range: PortRange<Span>,
    }
    struct Irq {
        binding: Binding,
        callback: Option<InterruptHandler>,
        seen: u64,
        running: bool,
    }
    struct State {
        active: &'static mut Active,
        runtime: &'static mut Runtime,
        config: Config,
        retained: [Option<Span>; 256],
        hhdm: u64,
        ecam: [Option<Span>; 64],
        // Owned MCFG bytes avoid retaining a borrow of Acpi across transition.
        mcfg: [u8; 44 + 64 * 16],
        mcfg_len: usize,
        sci: Option<Sci>,
        irq: Option<Irq>,
        irq_id: usize,
        maps: [Option<CachedMap>; MAPS],
        next_va: u64,
        leases: Pool<Lease, OBJECTS>,
        pci: Pool<NonZeroUsize, OBJECTS>,
        ports: Pool<Port, OBJECTS>,
        allocations: AllocationLedger,
        allocation_failure: Option<AllocationFailure>,
        semaphores: Pool<SemaphoreState, OBJECTS>,
        locks: Pool<Option<usize>, OBJECTS>,
        masks: MaskStack<Mask, 64>,
        work: WorkQueue<Work, OBJECTS>,
        work_depth: usize,
        irq_depth: usize,
        poisoned: bool,
    }
    pub struct BootstrapHost {
        state: UnsafeCell<State>,
        busy: AtomicBool,
        heap: &'static BootstrapHeap,
        thread_anchor: u8,
    }
    // SAFETY: unsafe new restricts every caller to the permanent sole bootstrap
    // execution thread. Assembly IRQs touch atomic counters only, never this
    // object/heap. Atomic acquire/release admission grants the sole mutable State
    // borrow and rejects reentrancy rather than spinning with an alias. Foreign
    // callbacks run only after dropping that borrow and admission guard. Runtime
    // masks retain real affine CPU state; no flags or thread scheduler are forged.
    unsafe impl Sync for BootstrapHost {}
    impl BootstrapHost {
        /// # Safety
        /// Heap is the initialized global allocator (also used for fallible ledger
        /// growth); Runtime and Active are the same tested permanent
        /// owners and are never otherwise accessed. Leak this Host before install.
        /// Sole CPU/bootstrap thread forever: no migration, SMP, ISR/fault Host
        /// calls, concurrent/reentrant heap users or callbacks outside dispatch.
        /// Entries enumerate ALL physical RAM including unmapped RAM. Image and
        /// firmware reservations are complete. Device exclusions include Runtime
        /// controllers, serial, framebuffer and all existing device claims. Port
        /// exclusions include legacy PIC/serial/config and all retained claims.
        /// MMIO/port allowlists come from validated resources and permit exact
        /// requested widths/side effects. Aperture is exclusively reserved unused
        /// VA, disjoint from every current/future owner. No live display borrow.
        /// All referenced owners/backing/slices remain live on every failure.
        /// SharedFirmware, if supplied, is the early unique authenticated FACS
        /// claim. The whole page backing must have been classified RW/NX Normal
        /// before takeover, without immutable aliases; contains_normal_ram checks
        /// actual inspected owner coverage, not just the descriptor. No Rust byte
        /// references to those shared pages may exist. Firmware-shared atomics
        /// are permitted only through this retained mapping; other firmware is RO.
        pub unsafe fn new(
            heap: &'static BootstrapHeap,
            active: &'static mut Active,
            runtime: &'static mut Runtime,
            acpi: &Acpi,
            config: Config,
        ) -> core::result::Result<Self, InitError> {
            let selected = aluminos_acpi::shared_firmware_address(acpi.fadt())
                .map_err(|_| InitError::Firmware)?;
            match (selected, config.shared_firmware.as_ref()) {
                (Some(address), Some(owner)) => {
                    let pages = owner.pages();
                    if Some(pages) != acpi.shared_firmware_pages()
                        || pages.facs_physical() != address
                        || pages.hhdm_offset() != acpi.hhdm_offset()
                    {
                        return Err(InitError::Resource);
                    }
                    let range =
                        PhysRange::new(PhysAddr::new(pages.physical_start()), pages.byte_length())
                            .map_err(|_| InitError::Resource)?;
                    if !active.contains_normal_ram(range, acpi.hhdm_offset()) {
                        return Err(InitError::WritableFacsRequired(address));
                    }
                }
                (Some(address), None) => return Err(InitError::WritableFacsRequired(address)),
                (None, Some(_)) => return Err(InitError::Resource),
                (None, None) => {}
            }
            let sci = sci_route(acpi.fadt(), acpi.madt())?;
            let regions = acpi.retained_regions().ok_or(InitError::Resource)?;
            let mut retained = [None; 256];
            for (i, r) in regions.iter().enumerate() {
                *retained.get_mut(i).ok_or(InitError::Capacity)? =
                    Some(Span::new(r.start, r.length).map_err(|_| InitError::Resource)?);
            }
            let parsed = Mcfg::parse(acpi.mcfg()).map_err(|_| InitError::Firmware)?;
            let mut ecam = [None; 64];
            for (i, a) in parsed.allocations().enumerate() {
                *ecam.get_mut(i).ok_or(InitError::Capacity)? = Some(
                    Span::new(
                        a.base + ((a.start_bus as u64) << 20),
                        ((a.end_bus as u64 - a.start_bus as u64) + 1) << 20,
                    )
                    .map_err(|_| InitError::Resource)?,
                );
            }
            let mut mcfg = [0; 44 + 64 * 16];
            let mcfg_len = acpi.mcfg().len();
            mcfg.get_mut(..mcfg_len)
                .ok_or(InitError::Capacity)?
                .copy_from_slice(acpi.mcfg());
            runtime.now_ns().map_err(|_| InitError::Clock)?;
            if config.entries.is_empty() || config.image.virtual_end <= config.image.virtual_start {
                return Err(InitError::Resource);
            }
            for e in config.entries {
                Span::new(e.base, e.length).map_err(|_| InitError::Resource)?;
            }
            for p in config.ports.iter().chain(config.excluded_ports) {
                if p.end > 65536 {
                    return Err(InitError::Resource);
                }
            }
            Span::new(
                config.image.physical,
                config.image.virtual_end - config.image.virtual_start,
            )
            .map_err(|_| InitError::Resource)?;
            let next_va = config.aperture.start().get();
            Ok(Self {
                heap,
                busy: AtomicBool::new(false),
                thread_anchor: 0,
                state: UnsafeCell::new(State {
                    active,
                    runtime,
                    config,
                    retained,
                    hhdm: acpi.hhdm_offset(),
                    ecam,
                    mcfg,
                    mcfg_len,
                    sci,
                    irq: None,
                    irq_id: 0,
                    maps: [None; MAPS],
                    next_va,
                    leases: Pool::new(),
                    pci: Pool::new(),
                    ports: Pool::new(),
                    allocations: AllocationLedger::new(),
                    allocation_failure: None,
                    semaphores: Pool::new(),
                    locks: Pool::new(),
                    masks: MaskStack::new(),
                    work: WorkQueue::new(),
                    work_depth: 0,
                    irq_depth: 0,
                    poisoned: false,
                }),
            })
        }
        /// Snapshot under Host admission; no allocation and no borrowed state escapes.
        pub fn allocation_failure(&self) -> Option<AllocationFailure> {
            self.with(|s| s.allocation_failure)
        }
        fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
            assert!(
                self.busy
                    .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                    .is_ok(),
                "reentrant/concurrent bootstrap Host state"
            );
            struct Unlock<'a>(&'a AtomicBool);
            impl Drop for Unlock<'_> {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let _unlock = Unlock(&self.busy);
            let s = unsafe { &mut *self.state.get() };
            assert!(!s.poisoned, "poisoned bootstrap Host");
            f(s)
        }
        /// Parent's sole foreground poll point, including while idle. Only actual
        /// counter-delivered SCI is dispatched; no polling a fabricated IRQ.
        pub fn dispatch(&self) -> Result<()> {
            self.with(|s| {
                if s.irq_depth != 0 || s.masks.len != 0 {
                    Err(HostError::Denied)
                } else {
                    Ok(())
                }
            })?;
            self.drain_irq()?;
            loop {
                let work = self.with(|s| {
                    let w = s.work.dequeue();
                    if w.is_some() {
                        s.work_depth += 1;
                    }
                    w
                });
                let Some(work) = work else {
                    return Ok(());
                };
                unsafe {
                    work.run();
                } // no State borrow; callback may self-free/requeue
                self.with(|s| s.work_depth -= 1);
                self.drain_irq()?;
            }
        }
        fn drain_irq(&self) -> Result<()> {
            let pending = self.with(|s| -> Result<_> {
                if s.irq_depth != 0 {
                    return Ok(None);
                }
                let Some(irq) = s.irq.as_mut() else {
                    return Ok(None);
                };
                let Some(handler) = irq.callback else {
                    return Ok(None);
                };
                let count = s.runtime.count(&irq.binding);
                if count == irq.seen {
                    return Ok(None);
                }
                let mask = s.runtime.disable_interrupts();
                s.runtime.mask(&irq.binding).expect("SCI mask failed");
                irq.seen = s.runtime.count(&irq.binding);
                irq.running = true;
                s.irq_depth = 1;
                Ok(Some((handler, mask, s.masks.len)))
            })?;
            let Some((handler, mask, mask_depth)) = pending else {
                return Ok(());
            };
            let handled = unsafe { handler.invoke() }; // atomic/masked foreground IRQ context
            self.with(|s| {
                assert_eq!(s.masks.len, mask_depth, "IRQ callback leaked mask tokens");
                let irq = s.irq.as_mut().expect("lost SCI registration");
                irq.running = false;
                s.irq_depth = 0;
                // An unhandled level source stays masked and is an honest failure.
                if handled && irq.callback.is_some() {
                    s.runtime.unmask(&irq.binding).expect("SCI unmask failed");
                }
                unsafe {
                    s.runtime
                        .restore_interrupts(mask)
                        .expect("SCI mask restoration failed");
                }
            });
            if handled {
                Ok(())
            } else {
                Err(HostError::Internal)
            }
        }
        /// # Safety
        /// Parent has retained every installed source/stack and no other owner
        /// changes interrupt delivery. Never invoke from a callback/critical section.
        pub unsafe fn enable_interrupts(&self) -> Result<()> {
            self.with(|s| {
                if s.masks.len != 0 || s.irq_depth != 0 || s.work_depth != 0 {
                    return Err(HostError::Denied);
                }
                unsafe { s.runtime.enable_interrupts() }.map_err(runtime_error)
            })
        }
        fn delay(&self, ns: u64, progress: bool) {
            let start = self.now_ns();
            loop {
                if self.now_ns().checked_sub(start).expect("clock regressed") >= ns {
                    break;
                }
                if progress {
                    self.dispatch().expect("ACPI delay dispatch failed");
                }
                core::hint::spin_loop();
            }
        }
    }
    impl State {
        fn exclusions(&self) -> impl Iterator<Item = Span> + '_ {
            let image = Span::new(
                self.config.image.physical,
                self.config.image.virtual_end - self.config.image.virtual_start,
            )
            .expect("validated image");
            core::iter::once(image)
                .chain(self.retained.iter().flatten().copied())
                .chain(self.config.excluded_devices.iter().copied())
                .chain(
                    self.config
                        .entries
                        .iter()
                        .filter(|e| e.type_ != limine::memmap::MEMMAP_RESERVED)
                        .map(|e| Span::new(e.base, e.length).expect("validated boot entry")),
                )
        }
        fn map(&mut self, physical: u64, bytes: usize) -> Result<NonZeroUsize> {
            self.leases.available()?;
            let requested = Span::new(physical, bytes as u64)?;
            let pages = authorize_pages(
                requested,
                self.config
                    .mmio
                    .iter()
                    .chain(self.ecam.iter().flatten())
                    .copied(),
                self.exclusions(),
            )?;
            let existing = self
                .maps
                .iter()
                .flatten()
                .find(|m| m.physical.contains(pages))
                .copied();
            let map = if let Some(m) = existing {
                m
            } else {
                if self
                    .maps
                    .iter()
                    .flatten()
                    .any(|m| m.physical.overlaps(pages))
                {
                    return Err(HostError::Denied);
                }
                let slot = self
                    .maps
                    .iter()
                    .position(Option::is_none)
                    .ok_or(HostError::NoMemory)?;
                let va = Span::new(self.next_va, pages.bytes())?;
                if va.end > self.config.aperture.end().get() {
                    return Err(HostError::NoMemory);
                }
                let mapping = Mapping::new(
                    VirtRange::new(VirtAddr::new(va.start), va.bytes())
                        .map_err(|_| HostError::Invalid)?,
                    PhysRange::new(PhysAddr::new(pages.start), pages.bytes())
                        .map_err(|_| HostError::Invalid)?,
                    Permissions::ReadWrite,
                    MemoryKind::Device,
                )
                .map_err(|_| HostError::Invalid)?;
                if unsafe { self.runtime.extend_mapping(self.active, mapping) }.is_err() {
                    self.poisoned = true;
                    return Err(HostError::Mapping);
                }
                let m = CachedMap {
                    physical: pages,
                    virtual_start: va.start,
                };
                self.maps[slot] = Some(m);
                self.next_va = va.end;
                m
            };
            let pointer = usize::try_from(
                map.virtual_start
                    .checked_add(physical - map.physical.start)
                    .ok_or(HostError::Mapping)?,
            )
            .map_err(|_| HostError::Mapping)?;
            self.leases.insert(Lease {
                pointer,
                physical: requested,
            })
        }
        fn authorize(&self, pointer: usize, bytes: usize, write: bool) -> Result<()> {
            let span = Span::new(pointer as u64, bytes as u64)?;
            if pointer % bytes != 0 {
                return Err(HostError::Invalid);
            }
            if self.leases.iter().any(|(_, l)| {
                Span::new(l.pointer as u64, l.physical.bytes()).is_ok_and(|r| r.contains(span))
            }) {
                return Ok(());
            }
            if write
                && self.config.shared_firmware.as_ref().is_some_and(|owner| {
                    let p = owner.pages();
                    p.facs_physical()
                        .checked_add(p.hhdm_offset())
                        .and_then(|start| Span::new(start, p.facs_byte_length() as u64).ok())
                        .is_some_and(|r| r.contains(span))
                })
            {
                return Ok(());
            }
            if !write
                && self.retained.iter().flatten().any(|r| {
                    r.start
                        .checked_add(self.hhdm)
                        .and_then(|start| Span::new(start, r.bytes()).ok())
                        .is_some_and(|r| r.contains(span))
                })
            {
                return Ok(());
            }
            Err(HostError::Denied)
        }
    }
    fn width(w: MemoryWidth) -> usize {
        match w {
            MemoryWidth::U8 => 1,
            MemoryWidth::U16 => 2,
            MemoryWidth::U32 => 4,
            MemoryWidth::U64 => 8,
        }
    }
    unsafe fn read(p: *mut u8, w: MemoryWidth) -> u64 {
        let value = unsafe {
            match w {
                MemoryWidth::U8 => p.read_volatile() as u64,
                MemoryWidth::U16 => p.cast::<u16>().read_volatile() as u64,
                MemoryWidth::U32 => p.cast::<u32>().read_volatile() as u64,
                MemoryWidth::U64 => p.cast::<u64>().read_volatile(),
            }
        };
        Barrier::acquire();
        value
    }
    unsafe fn write(p: *mut u8, w: MemoryWidth, v: u64) {
        Barrier::publish();
        unsafe {
            match w {
                MemoryWidth::U8 => p.write_volatile(v as u8),
                MemoryWidth::U16 => p.cast::<u16>().write_volatile(v as u16),
                MemoryWidth::U32 => p.cast::<u32>().write_volatile(v as u32),
                MemoryWidth::U64 => p.cast::<u64>().write_volatile(v),
            }
        };
        Barrier::complete();
    }
    fn memory_width(w: Width) -> MemoryWidth {
        match w {
            Width::U8 => MemoryWidth::U8,
            Width::U16 => MemoryWidth::U16,
            Width::U32 => MemoryWidth::U32,
        }
    }
    unsafe impl Host for BootstrapHost {
        fn allocate(&self, bytes: usize) -> Result<NonNull<u8>> {
            self.with(|s| {
                if s.irq_depth != 0 {
                    return Err(HostError::Denied);
                }
                let mask = s.runtime.disable_interrupts();
                let attempt = (|| {
                    s.allocations.reserve(1)
                        .map_err(|_| AllocationFailureReason::LedgerCapacity)?;
                    let layout = Layout::from_size_align(bytes.max(1), 16)
                        .map_err(|_| AllocationFailureReason::Layout)?;
                    let pointer = NonNull::new(unsafe { self.heap.alloc(layout) })
                        .ok_or(AllocationFailureReason::Heap)?;
                    s.allocations.record(pointer.as_ptr() as usize, bytes);
                    Ok(pointer)
                })();
                if let Err(reason) = attempt {
                    if s.allocation_failure.is_none() {
                        s.allocation_failure = Some(AllocationFailure {
                            reason,
                            requested_bytes: bytes,
                            live_allocations: s.allocations.len(),
                            ledger_capacity: s.allocations.capacity(),
                            heap_used_bytes: self.heap.used_bytes(),
                            heap_capacity_bytes: crate::heap::ARENA_BYTES,
                        });
                    }
                }
                unsafe {
                    s.runtime.restore_interrupts(mask).expect("heap mask restore");
                }
                attempt.map_err(|_| HostError::NoMemory)
            })
        }
        unsafe fn free(&self, p: NonNull<u8>, bytes: usize) {
            self.with(|s| {
                assert_eq!(s.irq_depth, 0, "heap free from IRQ callback");
                s.allocations.remove(p.as_ptr() as usize, bytes)
                    .expect("free layout/ownership mismatch");
                let mask = s.runtime.disable_interrupts();
                unsafe {
                    self.heap.dealloc(
                        p.as_ptr(),
                        Layout::from_size_align(bytes.max(1), 16).expect("live layout"),
                    );
                }
                unsafe {
                    s.runtime
                        .restore_interrupts(mask)
                        .expect("heap mask restore");
                }
            });
        }
        fn map(&self, physical: u64, bytes: usize) -> Result<NonNull<u8>> {
            self.with(|s| {
                if s.irq_depth != 0 {
                    return Err(HostError::Denied);
                }
                let id = s.map(physical, bytes)?;
                NonNull::new(s.leases.get(id)?.pointer as *mut u8).ok_or(HostError::Mapping)
            })
        }
        unsafe fn unmap(&self, p: NonNull<u8>, bytes: usize) {
            self.with(|s| {
                let id = s
                    .leases
                    .iter()
                    .find(|(_, l)| {
                        l.pointer == p.as_ptr() as usize && l.physical.bytes() == bytes as u64
                    })
                    .map(|(id, _)| id)
                    .expect("unmap ownership mismatch");
                s.leases.remove(id).unwrap();
            });
            // Mapping/table pages remain reserved. This releases only the exact lease.
        }
        unsafe fn memory_read(&self, p: NonNull<u8>, w: MemoryWidth) -> u64 {
            self.with(|s| {
                s.authorize(p.as_ptr() as usize, width(w), false)
                    .expect("unauthorized ACPI memory read");
                unsafe { read(p.as_ptr(), w) }
            })
        }
        unsafe fn memory_write(&self, p: NonNull<u8>, w: MemoryWidth, v: u64) {
            self.with(|s| {
                s.authorize(p.as_ptr() as usize, width(w), true)
                    .expect("unauthorized ACPI memory write");
                unsafe {
                    write(p.as_ptr(), w, v);
                }
            });
        }
        fn pci_open(&self, address: PciAddress) -> Result<PciDevice> {
            self.with(|s| {
                if s.irq_depth != 0 {
                    return Err(HostError::Denied);
                }
                s.pci.available()?;
                let physical = Mcfg::parse(&s.mcfg[..s.mcfg_len])
                    .map_err(|_| HostError::Invalid)?
                    .configuration_address(address, 0, Width::U32)
                    .map_err(|_| HostError::Denied)?;
                let lease = s.map(physical, 4096)?;
                Ok(PciDevice(s.pci.insert(lease).expect("reserved PCI slot")))
            })
        }
        fn pci_close(&self, d: PciDevice) {
            self.with(|s| {
                let lease = s.pci.remove(d.0).expect("PCI close ownership");
                s.leases.remove(lease).expect("PCI lease");
            });
        }
        fn pci_read(&self, d: &PciDevice, offset: usize, w: Width) -> Result<u32> {
            self.with(|s| {
                let l = s.leases.get(*s.pci.get(d.0)?)?;
                if offset % w.bytes() != 0 || offset.checked_add(w.bytes()).is_none_or(|n| n > 4096)
                {
                    return Err(HostError::Invalid);
                }
                Ok(unsafe { read((l.pointer + offset) as *mut u8, memory_width(w)) } as u32)
            })
        }
        fn pci_write(&self, d: &PciDevice, offset: usize, w: Width, v: u32) -> Result<()> {
            self.with(|s| {
                let l = s.leases.get(*s.pci.get(d.0)?)?;
                if offset % w.bytes() != 0 || offset.checked_add(w.bytes()).is_none_or(|n| n > 4096)
                {
                    return Err(HostError::Invalid);
                }
                unsafe {
                    write((l.pointer + offset) as *mut u8, memory_width(w), v as u64);
                }
                Ok(())
            })
        }
        fn io_map(&self, base: u64, bytes: usize) -> Result<IoRange> {
            self.with(|s| {
                s.ports.available()?;
                let span = Span::new(base, bytes as u64)?;
                if span.end > 65536
                    || !s.config.ports.iter().any(|r| r.contains(span))
                    || s.config.excluded_ports.iter().any(|r| r.overlaps(span))
                    || s.ports.iter().any(|(_, p)| p.span.overlaps(span))
                {
                    return Err(HostError::Denied);
                }
                let range = unsafe { s.runtime.claim_ports(span, base as u16, bytes) }
                    .map_err(runtime_error)?;
                Ok(IoRange(
                    s.ports
                        .insert(Port { span, range })
                        .expect("reserved port slot"),
                ))
            })
        }
        fn io_unmap(&self, r: IoRange) {
            self.with(|s| {
                s.ports.remove(r.0).expect("port release ownership");
            });
        }
        fn io_read(&self, r: &IoRange, offset: usize, w: Width) -> Result<u32> {
            self.with(|s| {
                s.runtime
                    .io_read(&s.ports.get(r.0)?.range, offset, w)
                    .map_err(runtime_error)
            })
        }
        fn io_write(&self, r: &IoRange, offset: usize, w: Width, v: u32) -> Result<()> {
            self.with(|s| {
                s.runtime
                    .io_write(&s.ports.get(r.0)?.range, offset, w, v)
                    .map_err(runtime_error)
            })
        }
        fn now_ns(&self) -> u64 {
            self.with(|s| s.runtime.now_ns().expect("real ACPI clock failed"))
        }
        fn stall_us(&self, us: u8) {
            self.delay(us as u64 * 1000, false);
        }
        fn sleep_ms(&self, ms: u64) {
            self.with(|s| {
                assert!(
                    s.irq_depth == 0 && s.masks.len == 0,
                    "sleep in atomic context"
                )
            });
            self.delay(
                ms.checked_mul(1_000_000).expect("sleep duration overflow"),
                true,
            );
        }
        fn thread_id(&self) -> NonZeroUsize {
            NonZeroUsize::new((&self.thread_anchor as *const u8) as usize)
                .expect("permanent bootstrap thread anchor")
        }
        fn disable_interrupts(&self) -> InterruptState {
            self.with(|s| {
                s.masks.available().expect("IRQ mask token capacity");
                let mask = s.runtime.disable_interrupts();
                InterruptState(s.masks.push(mask).expect("reserved mask token"))
            })
        }
        fn restore_interrupts(&self, state: InterruptState) {
            self.with(|s| {
                let mask = s.masks.pop(state.0).expect("out-of-order IRQ restoration");
                unsafe {
                    s.runtime
                        .restore_interrupts(mask)
                        .expect("IRQ restoration failed");
                }
            });
        }
        fn semaphore_create(&self, units: u32) -> Result<Semaphore> {
            self.with(|s| {
                s.semaphores
                    .insert(SemaphoreState::new(units))
                    .map(Semaphore)
            })
        }
        fn semaphore_free(&self, sem: Semaphore) {
            self.with(|s| {
                s.semaphores
                    .get(sem.0)
                    .expect("semaphore ownership")
                    .releasable()
                    .expect("free semaphore with waiters");
                s.semaphores.remove(sem.0).unwrap();
            });
        }
        fn semaphore_wait(&self, sem: &Semaphore, timeout: Wait) -> Result<()> {
            self.with(|s| s.semaphores.get_mut(sem.0)?.enter_wait())?;
            let result = (|| {
                let started = self.now_ns();
                loop {
                    let taken = self.with(|s| Ok(s.semaphores.get_mut(sem.0)?.take()))?;
                    if taken {
                        return Ok(());
                    }
                    match timeout {
                        Wait::Poll => return Err(HostError::Timeout),
                        Wait::Milliseconds(ms)
                            if self
                                .now_ns()
                                .checked_sub(started)
                                .ok_or(HostError::Internal)?
                                >= ms as u64 * 1_000_000 =>
                        {
                            return Err(HostError::Timeout);
                        }
                        _ => {}
                    }
                    self.with(|s| {
                        if s.irq_depth != 0 || s.masks.len != 0 {
                            Err(HostError::Denied)
                        } else {
                            Ok(())
                        }
                    })?;
                    self.dispatch()?;
                    core::hint::spin_loop();
                }
            })();
            self.with(|s| {
                s.semaphores
                    .get_mut(sem.0)
                    .expect("waiting semaphore retained")
                    .leave_wait()
            });
            result
        }
        fn semaphore_signal(&self, sem: &Semaphore) {
            self.with(|s| {
                s.semaphores
                    .get_mut(sem.0)
                    .expect("live semaphore")
                    .signal()
                    .expect("semaphore overflow");
            });
        }
        fn spinlock_create(&self) -> Result<Spinlock> {
            self.with(|s| s.locks.insert(None).map(Spinlock))
        }
        fn spinlock_free(&self, lock: Spinlock) {
            self.with(|s| {
                assert!(
                    s.locks.get(lock.0).expect("live lock").is_none(),
                    "free locked spinlock"
                );
                s.locks.remove(lock.0).unwrap();
            });
        }
        fn spinlock_lock(&self, lock: &Spinlock) -> InterruptState {
            self.with(|s| {
                assert!(
                    s.locks.get(lock.0).expect("live lock").is_none(),
                    "recursive sole-thread spinlock"
                );
                s.masks.available().expect("mask capacity");
                let mask = s.runtime.disable_interrupts();
                let token = s.masks.push(mask).expect("reserved token");
                *s.locks.get_mut(lock.0).unwrap() = Some(token);
                InterruptState(token)
            })
        }
        fn spinlock_unlock(&self, lock: &Spinlock, flags: InterruptState) {
            self.with(|s| {
                assert_eq!(
                    *s.locks.get(lock.0).expect("live lock"),
                    Some(flags.0),
                    "lock/token mismatch"
                );
                let mask = s.masks.pop(flags.0).expect("LIFO spinlock restore");
                *s.locks.get_mut(lock.0).unwrap() = None;
                unsafe {
                    s.runtime
                        .restore_interrupts(mask)
                        .expect("lock IRQ restore");
                }
            });
        }
        fn interrupt_install(&self, request: u32, handler: InterruptHandler) -> Result<Interrupt> {
            self.with(|s| {
                let sci = s.sci.ok_or(HostError::Unsupported)?;
                if request != sci.request {
                    return Err(HostError::Unsupported);
                }
                if s.irq
                    .as_ref()
                    .is_some_and(|i| i.callback.is_some() || i.running)
                {
                    return Err(HostError::Denied);
                }
                let id = s
                    .irq_id
                    .checked_add(1)
                    .and_then(NonZeroUsize::new)
                    .ok_or(HostError::NoMemory)?;
                if s.irq.is_none() {
                    let binding = s
                        .runtime
                        .bind(sci.gsi, sci.trigger, sci.polarity)
                        .map_err(runtime_error)?;
                    let seen = s.runtime.count(&binding);
                    s.irq = Some(Irq {
                        binding,
                        callback: None,
                        seen,
                        running: false,
                    });
                }
                let irq = s.irq.as_mut().unwrap();
                irq.seen = s.runtime.count(&irq.binding);
                irq.callback = Some(handler);
                if let Err(e) = s.runtime.unmask(&irq.binding) {
                    irq.callback = None;
                    s.runtime
                        .mask(&irq.binding)
                        .expect("failed SCI install rollback");
                    return Err(runtime_error(e));
                }
                s.irq_id = id.get();
                Ok(Interrupt(id))
            })
        }
        fn interrupt_uninstall(&self, id: &Interrupt) -> Result<()> {
            self.with(|s| {
                if s.irq_id != id.0.get() {
                    return Err(HostError::Invalid);
                }
                let irq = s.irq.as_mut().ok_or(HostError::Invalid)?;
                if irq.callback.is_none() {
                    return Err(HostError::Invalid);
                }
                if irq.running {
                    return Err(HostError::Denied);
                } // never self-join
                s.runtime.mask(&irq.binding).map_err(runtime_error)?;
                irq.callback = None;
                Ok(()) // sole foreground: no callback can be in flight
            })
        }
        fn work_create(&self) -> Result<WorkItem> {
            self.with(|s| {
                s.work
                    .reserve()
                    .map(|id| WorkItem(NonZeroUsize::new(id.get()).unwrap()))
                    .map_err(|_| HostError::NoMemory)
            })
        }
        fn work_free(&self, item: WorkItem) {
            self.with(|s| {
                let id = s.work.resolve(item.0.get()).expect("work ownership");
                s.work.release(id).expect("free pending work");
            });
        }
        fn work_schedule(&self, _kind: WorkKind, item: &WorkItem, work: Work) {
            // Sole bootstrap CPU is the boot CPU for both supported work kinds.
            self.with(|s| {
                let id = s.work.resolve(item.0.get()).expect("work ownership");
                assert!(s.work.enqueue(id, work).is_ok(), "duplicate pending work");
            });
        }
        fn work_completion(&self) -> Result<()> {
            self.with(|s| {
                if s.irq_depth != 0 || s.work_depth != 0 || s.masks.len != 0 {
                    Err(HostError::Denied)
                } else {
                    Ok(())
                }
            })?;
            self.dispatch()
        }
    }
    fn runtime_error(e: crate::arch::runtime::Error) -> HostError {
        match e {
            crate::arch::runtime::Error::Unsupported => HostError::Unsupported,
            crate::arch::runtime::Error::InvalidRange => HostError::Invalid,
            _ => HostError::Internal,
        }
    }
}
