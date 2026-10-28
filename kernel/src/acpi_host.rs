//! Sole-bootstrap-thread uACPI Host. No C code runs in assembly interrupt entry.
//! Construction is an unsafe platform capability transfer; see ADR0023.
use aluminos_acpi::host::{HostError, Result};
use core::num::NonZeroUsize;
use core::sync::atomic::{AtomicBool, Ordering};

/// Mutable-state exclusion plus sticky health publication for independent,
/// immutable counter reads. This does not authorize concurrent Host execution:
/// the sole-CPU construction contract still applies to every caller.
pub(crate) struct HostAdmission {
    busy: AtomicBool,
    poisoned: AtomicBool,
    foreground: AtomicBool,
}
pub(crate) struct HostAdmissionGuard<'a>(&'a HostAdmission);
impl HostAdmission {
    pub(crate) const fn new() -> Self {
        Self { busy: AtomicBool::new(false), poisoned: AtomicBool::new(false), foreground: AtomicBool::new(true) }
    }
    pub(crate) fn enter(&self) -> Option<HostAdmissionGuard<'_>> {
        self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok().map(|_| HostAdmissionGuard(self))
    }
    pub(crate) fn counter_read_allowed(&self) -> bool {
        !self.busy.load(Ordering::Acquire) && !self.poisoned.load(Ordering::Acquire)
    }
    pub(crate) fn foreground_available(&self) -> bool {
        self.counter_read_allowed() && self.foreground.load(Ordering::Acquire)
    }
}
impl HostAdmissionGuard<'_> {
    pub(crate) fn poison(&self) { self.0.poisoned.store(true, Ordering::Release); }
    pub(crate) fn publish_foreground(&self, allowed: bool) {
        self.0.foreground.store(allowed, Ordering::Release);
    }
}
impl Drop for HostAdmissionGuard<'_> {
    fn drop(&mut self) { self.0.busy.store(false, Ordering::Release); }
}

pub(crate) fn foreground_state_allowed(poisoned: bool, irq_depth: usize, work_depth: usize) -> bool {
    !poisoned && irq_depth == 0 && work_depth == 0
}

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

/// Every Host operation, including already-issued Device/Bar handles, passes here.
pub(crate) fn require_healthy_host(poisoned: bool) {
    assert!(!poisoned, "poisoned bootstrap Host");
}

/// Retained claim policy shared by native admission and architecture tests.
#[derive(Clone, Copy)]
pub(crate) struct DeviceBar {
    pub(crate) physical: Span,
    pub(crate) lease: Option<NonZeroUsize>,
}
pub(crate) struct FunctionClaim {
    pub(crate) config: Span,
    pub(crate) lease: NonZeroUsize,
    pub(crate) bars: [Option<DeviceBar>; 6],
    pub(crate) quarantine_windows: [Option<Span>; 16],
    pub(crate) healthy: bool,
    pub(crate) borrowed_bars: u8,
}
impl FunctionClaim {
    pub(crate) fn borrow_bar(&mut self, index: u8) -> Result<u64> {
        if !self.healthy {
            return Err(HostError::Denied);
        }
        let b = self
            .bars
            .get(index as usize)
            .and_then(|b| *b)
            .ok_or(HostError::Invalid)?;
        let bit = 1 << index;
        if self.borrowed_bars & bit != 0 {
            return Err(HostError::Denied);
        }
        self.borrowed_bars |= bit;
        Ok(b.physical.bytes())
    }
    pub(crate) fn release_bar(&mut self, index: u8) {
        assert!(
            index < 6 && self.borrowed_bars & (1 << index) != 0,
            "BAR borrow ownership"
        );
        self.borrowed_bars &= !(1 << index);
    }
    pub(crate) fn conflicts(&self, span: Span) -> bool {
        self.config.overlaps(span)
            || self
                .bars
                .iter()
                .flatten()
                .any(|b| b.physical.overlaps(span))
            || (!self.healthy
                && self
                    .quarantine_windows
                    .iter()
                    .flatten()
                    .any(|w| w.overlaps(span)))
    }
}

#[cfg(not(test))]
pub use native::{BootstrapHost, Config};
#[cfg(not(test))]
pub(crate) use native::FunctionToken;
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
        devices: Pool<FunctionClaim, 32>,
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
    /// Only the successful Host claim path can construct this affine authority.
    pub(crate) struct FunctionToken(NonZeroUsize);
    pub struct BootstrapHost {
        state: UnsafeCell<State>,
        admission: HostAdmission,
        counter: Option<crate::arch::time::CounterReader>,
        heap: &'static BootstrapHeap,
        thread_anchor: u8,
    }
    // SAFETY: unsafe new restricts every caller to the permanent sole bootstrap
    // execution thread. Assembly IRQs touch atomic counters only, never this
    // object/heap. Atomic acquire/release admission grants the sole mutable State
    // borrow and rejects reentrancy rather than spinning with an alias. Foreign
    // callbacks run only after dropping that borrow and admission guard. Runtime
    // masks retain real affine CPU state; no flags or thread scheduler are forged.
    // ARM counter reads use a separate immutable capability under the same sole-
    // CPU contract. They reject busy/poisoned admission and never access State.
    unsafe impl Sync for BootstrapHost {}
    impl BootstrapHost {
        /// Nonpanicking context query for foreign entry. The caller first checks
        /// the platform's installed CPU/IRQ context. This rejects mutable Host
        /// reentry and deferred SCI/work callbacks without invoking `with` or
        /// touching the allocator. Existing foreground allocation masks are OK.
        pub fn foreground_available(&self) -> bool {
            // Every State transaction publishes these exact predicates before
            // releasing admission. No State reference, allocation or scheduling.
            self.admission.foreground_available()
        }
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
                admission: HostAdmission::new(),
                counter: runtime.counter_reader(),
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
                    devices: Pool::new(),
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
        /// Present a caller-owned frame under exclusive Host state admission.
        /// No rendering, allocation, callback, or display writer escapes this call.
        #[cfg(any(feature = "test-input", feature = "test-browser"))]
        pub fn present_frame(
            &self,
            frame: &aluminos_scene::Frame,
        ) -> core::result::Result<(), crate::arch::memory::Error> {
            self.with(|s| s.active.present_display(frame))
        }
        /// Native whole-allocation virtual view; all POSIX policy stays outside Host.
        #[cfg(feature = "test-cxx")]
        pub fn map_owned(&self, pages: crate::frame_owner::Pages<'static>,
            layout: crate::arch::memory::owned::Layout,
        ) -> Result<crate::arch::memory::owned::OwnedMapping> {
            self.with(|s| {
                if !foreground_state_allowed(s.poisoned, s.irq_depth, s.work_depth) {
                    return Err(HostError::Denied);
                }
                #[cfg(feature="test-browser-google")]
                let page_count=pages.range().page_count();
                #[cfg(feature="test-browser-google")]
                let map_start=s.runtime.now_ns().ok();
                let result=s.runtime.map_owned(s.active, pages, layout);
                #[cfg(feature="test-browser-google")]
                if let (Some(before),Ok(after))=(map_start,s.runtime.now_ns()) {
                    crate::browser_guest::mapping_time(after.saturating_sub(before));
                }
                #[cfg(feature="test-browser-google")]
                crate::browser_guest::mapping_metric(page_count,if result.is_ok(){"map"}else{"failed"});
                result.map_err(|error| {
                    s.poisoned = true;
                    #[cfg(feature="test-browser")]
                    crate::browser_guest::native_failure(format_args!("owned-map error={error:?}"));
                    #[cfg(not(feature="test-browser"))]
                    let _ = error;
                    HostError::Denied
                })
            })
        }
        #[cfg(feature = "test-cxx")]
        pub fn protect_owned(&self, owner: &mut crate::arch::memory::owned::OwnedMapping,
            access: crate::arch::memory::owned::Access,
        ) -> Result<()> {
            self.with(|s| {
                if !foreground_state_allowed(s.poisoned, s.irq_depth, s.work_depth) {
                    return Err(HostError::Denied);
                }
                s.runtime.protect_owned(s.active, owner, access).map_err(|error| {
                    s.poisoned = true;
                    #[cfg(feature="test-browser")]
                    crate::browser_guest::native_failure(format_args!("owned-protect error={error:?}"));
                    #[cfg(not(feature="test-browser"))]
                    let _ = error;
                    HostError::Denied
                })
            })
        }
        #[cfg(feature = "test-cxx")]
        pub fn unmap_owned(&self, owner: crate::arch::memory::owned::OwnedMapping,
        ) -> Result<crate::frame_owner::Pages<'static>> {
            self.with(|s| {
                if !foreground_state_allowed(s.poisoned, s.irq_depth, s.work_depth) {
                    return Err(HostError::Denied);
                }
                #[cfg(feature="test-browser-google")]
                let page_count=owner.bytes()/4096;
                let result=s.runtime.unmap_owned(s.active, owner);
                #[cfg(feature="test-browser-google")]
                if result.is_ok(){crate::browser_guest::mapping_metric(page_count,"unmap");}
                result.map_err(|error| {
                    s.poisoned = true;
                    #[cfg(feature="test-browser")]
                    crate::browser_guest::native_failure(format_args!("owned-unmap error={error:?}"));
                    #[cfg(not(feature="test-browser"))]
                    let _ = error;
                    HostError::Denied
                })
            })
        }
        /// Snapshot under Host admission; no allocation and no borrowed state escapes.
        pub fn allocation_failure(&self) -> Option<AllocationFailure> {
            self.with(|s| s.allocation_failure)
        }
        fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
            let admission = self.admission.enter()
                .expect("reentrant/concurrent bootstrap Host state");
            struct Transaction<'a> {
                state: &'a mut State,
                admission: HostAdmissionGuard<'a>,
            }
            impl Drop for Transaction<'_> {
                fn drop(&mut self) {
                    // Publish before releasing admission, including unwinding.
                    // Never clear a prior poison. Counter reads never borrow State.
                    if self.state.poisoned { self.admission.poison(); }
                    self.admission.publish_foreground(foreground_state_allowed(
                        self.state.poisoned, self.state.irq_depth, self.state.work_depth,
                    ));
                }
            }
            let transaction = Transaction {
                state: unsafe { &mut *self.state.get() }, admission,
            };
            require_healthy_host(transaction.state.poisoned);
            f(transaction.state)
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
            self.map_with_window(physical, bytes, None)
        }
        fn map_with_window(&mut self, physical: u64, bytes: usize, window: Option<Span>) -> Result<NonZeroUsize> {
            self.leases.available()?;
            let requested = Span::new(physical, bytes as u64)?;
            let pages = authorize_pages(
                requested,
                self.config
                    .mmio
                    .iter()
                    .chain(self.ecam.iter().flatten())
                    .copied().chain(window),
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
                    && Span::new(l.physical.start + (pointer - l.pointer) as u64, bytes as u64)
                        .is_ok_and(|physical| !self.claimed(physical))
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
    // No additional page-table owner or raw mapping API: every access uses the
    // original Host admission, mapping cache, retained leases and ISA barriers.
    struct NativeConfig(usize);
    impl crate::pci_device::Configuration for NativeConfig {
        fn read8(&mut self, offset: usize) -> Result<u8> {
            crate::pci_device::bounds(4096, offset, 1)?;
            // SAFETY: NativeConfig is issued only for the retained exclusive
            // ECAM lease under Host admission; bounds above cover this byte.
            Ok(unsafe { read((self.0 + offset) as *mut u8, MemoryWidth::U8) } as u8)
        }
        fn write8(&mut self, offset: usize, value: u8) -> Result<()> {
            crate::pci_device::bounds(4096, offset, 1)?;
            // SAFETY: same retained exclusive ECAM lease and checked byte; the
            // handoff driver limits writes to authenticated PCI_CFG registers.
            unsafe { write((self.0 + offset) as *mut u8, MemoryWidth::U8, value as u64); }
            Ok(())
        }
        fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
            let w = if short {
                MemoryWidth::U16
            } else {
                MemoryWidth::U32
            };
            crate::pci_device::bounds(4096, offset, width(w))?;
            Ok(unsafe { read((self.0 + offset) as *mut u8, w) } as u32)
        }
        fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
            let w = if short {
                MemoryWidth::U16
            } else {
                MemoryWidth::U32
            };
            crate::pci_device::bounds(4096, offset, width(w))?;
            unsafe {
                write((self.0 + offset) as *mut u8, w, value as u64);
            }
            Ok(())
        }
    }
    fn dma_off(c: &mut NativeConfig) -> Result<()> {
        use crate::pci_device::Configuration;
        if c.read(4, true)? & 4 != 0 {
            return Err(HostError::Denied);
        }
        translation_off(c)
    }
    fn translation_off(c: &mut NativeConfig) -> Result<()> {
        use crate::pci_device::Configuration;
        // Strict finite PCIe extended list. Reject malformed/backward links and
        // enabled ATS, PRI or PASID; no interpretation of absent capabilities.
        let mut offset = 0x100;
        for _ in 0..64 {
            let h = c.read(offset, false)?;
            if h == 0 || h == u32::MAX {
                return Ok(());
            }
            let enabled = match h & 0xffff {
                0x0f => c.read(offset + 4, false)? & (1 << 31) != 0,
                0x13 => c.read(offset + 4, false)? & 1 != 0,
                0x1b => c.read(offset + 4, false)? & (1 << 16) != 0,
                _ => false,
            };
            if enabled {
                return Err(HostError::Denied);
            }
            let next = (h >> 20) as usize;
            if next == 0 {
                return Ok(());
            }
            if next <= offset || next % 4 != 0 || next > 4092 {
                return Err(HostError::Invalid);
            }
            offset = next;
        }
        Err(HostError::Unsupported)
    }
    impl State {
        fn claimed(&self, span: Span) -> bool {
            self.claimed_except(span, None)
        }
        fn claimed_except(&self, span: Span, except: Option<NonZeroUsize>) -> bool {
            self.devices
                .iter()
                .any(|(id, d)| Some(id) != except && d.conflicts(span))
        }
        fn device_config(&self, id: NonZeroUsize) -> Result<NativeConfig> {
            let d = self.devices.get(id)?;
            if !d.healthy {
                return Err(HostError::Denied);
            }
            Ok(NativeConfig(self.leases.get(d.lease)?.pointer))
        }
    }
    impl BootstrapHost {
        pub(crate) fn claim_function(
            &self,
            root: &aluminos_acpi::pci::PciRoot,
            f: &aluminos_pci::Function,
            handoff: Option<crate::input_handoff::FirmwareHandoff<'_>>,
            stage: &mut crate::pci_device::ClaimStage,
        ) -> Result<FunctionToken> {
            self.with(|s| {
                use crate::pci_device::{ClaimStage, Configuration, size_bars, translate};
                *stage = ClaimStage::Header;
                if s.irq_depth != 0
                    || f.header_type != 0
                    || f.bridge.is_some()
                    || f.address.bus != root.base_bus()
                    || f.bar_count != 6
                {
                    return Err(HostError::Unsupported);
                }
                // Authenticate the proof's exact inventory kind before mapping or
                // accessing PCI_CFG. Live identity is independently rechecked below.
                if let Some(proof) = handoff { proof.authenticate(f)?; }
                *stage = ClaimStage::RootConfig;
                let a = PciAddress::new(
                    f.address.segment,
                    f.address.bus,
                    f.address.device(),
                    f.address.function(),
                )?;
                let physical = root
                    .configuration_address(&s.mcfg[..s.mcfg_len], a, 0, Width::U32)
                    .map_err(|_| HostError::Denied)?;
                let span = Span::new(physical, 4096)?;
                s.devices.available()?;
                *stage = ClaimStage::ConfigExclusivity;
                if s.claimed(span) || s.leases.iter().any(|(_, l)| l.physical.overlaps(span)) {
                    return Err(HostError::Denied);
                }
                *stage = ClaimStage::ConfigMap;
                let lease = s.map(physical, 4096)?;
                let mut c = NativeConfig(s.leases.get(lease)?.pointer);
                *stage = ClaimStage::Identity;
                let identity = (|| {
                    if c.read(0, false)? != (f.vendor_id as u32 | (f.device_id as u32) << 16)
                        || c.read(8, false)?
                            != (f.revision as u32
                                | (f.programming_interface as u32) << 8
                                | (f.subclass as u32) << 16
                                | (f.class as u32) << 24)
                        || ((c.read(12, false)? >> 16) & 255)
                            != (f.header_type as u32 | if f.multifunction { 128 } else { 0 })
                        || c.read(4, true)? != f.command as u32
                    {
                        return Err(HostError::Denied);
                    }
                    for (i, v) in f.bars.iter().enumerate() {
                        if c.read(16 + i * 4, false)? != *v {
                            return Err(HostError::Denied);
                        }
                    }
                    if let Some((vendor, device)) = f.subsystem {
                        if c.read(44, false)? != (vendor as u32 | (device as u32) << 16) {
                            return Err(HostError::Denied);
                        }
                    }
                    // Command was just authenticated against the inventory above.
                    *stage = if f.command & 4 != 0 {
                        ClaimStage::BusMasterEnabled
                    } else {
                        ClaimStage::DmaOff
                    };
                    if handoff.is_some() { translation_off(&mut c) } else { dma_off(&mut c) }
                })();
                if let Err(e) = identity {
                    s.leases.remove(lease)?;
                    return Err(e);
                }
                // From the first config mutation onward ownership is permanent,
                // even if sizing, restoration, authorization or mapping fails.
                *stage = ClaimStage::QuarantineWindows;
                let mut quarantine_windows = [None; 16];
                for (i, w) in root
                    .windows()
                    .filter(|w| w.kind == aluminos_acpi::pci::ResourceKind::Memory)
                    .enumerate()
                {
                    *quarantine_windows.get_mut(i).ok_or(HostError::NoMemory)? = Some(Span::new(
                        w.bus_start
                            .checked_add(w.translation)
                            .ok_or(HostError::Invalid)?,
                        w.length,
                    )?);
                }
                let id = s.devices.insert(FunctionClaim {
                    config: span,
                    lease,
                    bars: [None; 6],
                    quarantine_windows,
                    healthy: false,
                    borrowed_bars: 0,
                })?;
                // This genuine token owns an unsized, unhealthy function. No
                // public Device or BAR handle exists until the entire transaction
                // succeeds; Host admission prevents AML/interleaved config access.
                let token = FunctionToken(id);
                let mut reset_proved = handoff.is_none();
                let result = (|| {
                    if let Some(proof) = handoff {
                        *stage = proof.stage();
                        let receipt = crate::input_handoff::reset_claim(&mut c, f, &token, proof)?;
                        if !receipt.belongs_to(&token) { return Err(HostError::Denied); }
                        reset_proved = true;
                        *stage = ClaimStage::BusMasterClear;
                        // Recheck unchanged identity/assignment before command mutation.
                        if c.read(0, false)? != (f.vendor_id as u32 | (f.device_id as u32) << 16)
                            || c.read(4, true)? != f.command as u32 { return Err(HostError::Denied); }
                        for (i, bar) in f.bars.iter().enumerate() {
                            if c.read(16 + i * 4, false)? != *bar { return Err(HostError::Denied); }
                        }
                        crate::pci_device::clear_bus_master(&mut c)?;
                        dma_off(&mut c)?;
                    }
                    *stage = ClaimStage::BarSizing;
                    let bars = size_bars(&mut c)?;
                    if handoff.is_some() { crate::input_handoff::validate_sized(f, &bars)?; }
                    let mut windows = [None; 6];
                    for (i, bar) in bars.iter().enumerate() {
                        let Some(bar) = bar else { continue };
                        *stage = ClaimStage::BarTranslation;
                        let cpu = translate(*bar, root.windows())?;
                        let physical = Span::new(cpu, bar.bytes)?;
                        let pages = physical.pages()?;
                        let window = root
                            .windows()
                            .find(|w| {
                                w.kind == aluminos_acpi::pci::ResourceKind::Memory
                                    && w.translate(bar.bus, bar.bytes) == Ok(cpu)
                            })
                            .ok_or(HostError::Denied)?;
                        let allowed = Span::new(
                            window
                                .bus_start
                                .checked_add(window.translation)
                                .ok_or(HostError::Invalid)?,
                            window.length,
                        )?;
                        *stage = ClaimStage::BarExclusions;
                        if !allowed.contains(pages)
                            || s.ecam.iter().flatten().any(|e| e.overlaps(pages))
                            || s.exclusions().any(|e| e.overlaps(pages))
                            || s.claimed_except(physical, Some(id))
                            || s.devices
                                .get(id)?
                                .bars
                                .iter()
                                .flatten()
                                .any(|b| b.physical.overlaps(physical))
                            || s.leases.iter().any(|(_, l)| l.physical.overlaps(physical))
                        {
                            return Err(HostError::Denied);
                        }
                        // Reserve before mapping; subsequent BARs/claims cannot overlap.
                        s.devices.get_mut(id)?.bars[i] = Some(DeviceBar {
                            physical,
                            lease: None,
                        });
                        windows[i] = Some(allowed);
                    }
                    for (i, window) in windows.into_iter().enumerate() {
                        if let Some(window) = window {
                            let b = s.devices.get(id)?.bars[i].unwrap();
                            *stage = ClaimStage::BarMap;
                            let lease = s.map_with_window(
                                b.physical.start,
                                usize::try_from(b.physical.bytes())
                                    .map_err(|_| HostError::Invalid)?,
                                Some(window),
                            )?;
                            s.devices.get_mut(id)?.bars[i].as_mut().unwrap().lease = Some(lease);
                        }
                    }
                    s.devices.get_mut(id)?.healthy = true;
                    Ok(id)
                })();
                if result.is_err() {
                    // Do not re-enable or release on any post-mutation error.
                    if reset_proved {
                        crate::pci_device::quarantine_decode(&mut c, f.command as u32, &mut s.poisoned);
                    } else {
                        // No BME clear before a proved reset. A failed boot premise
                        // or reset cannot return to any existing Host handle (B1).
                        s.poisoned = true;
                    }
                }
                result.map(FunctionToken)
            })
        }
        pub(crate) fn device_dma_preflight(&self, token: &FunctionToken) -> Result<()> {
            let id = token.0;
            self.with(|s| dma_off(&mut s.device_config(id)?))
        }
        pub(crate) fn device_config_read(
            &self,
            token: &FunctionToken,
            offset: usize,
            w: Width,
        ) -> Result<u32> {
            let id = token.0;
            self.with(|s| {
                crate::pci_device::bounds(4096, offset, w.bytes())?;
                let c = s.device_config(id)?;
                Ok(unsafe { read((c.0 + offset) as *mut u8, memory_width(w)) } as u32)
            })
        }
        pub(crate) fn device_enable_bus_master(&self, token: &FunctionToken) -> Result<()> {
            self.with(|s| {
                use crate::pci_device::Configuration;
                let id = token.0;
                let mut c = s.device_config(id)?;
                dma_off(&mut c)?;
                let d = s.devices.get(id)?;
                if d.bars.iter().flatten().any(|b| b.lease.is_none())
                    || d.borrowed_bars == 0 { return Err(HostError::Denied); }
                let command = c.read(4, true)?;
                let result = crate::pci_device::admit_bus_master(&mut c);
                if result.is_err() {
                    s.devices.get_mut(id)?.healthy = false;
                    crate::pci_device::quarantine_decode(&mut c, command, &mut s.poisoned);
                }
                result
            })
        }
        pub(crate) fn device_enable_memory(&self, token: &FunctionToken) -> Result<()> {
            let id = token.0;
            self.with(|s| {
                use crate::pci_device::Configuration;
                let mut c = s.device_config(id)?;
                dma_off(&mut c)?;
                let command = (c.read(4, true)? & !5) | 2;
                let result = c.write(4, true, command).and_then(|_| {
                    if c.read(4, true)? == command {
                        Ok(())
                    } else {
                        Err(HostError::Mapping)
                    }
                });
                if result.is_err() {
                    s.devices.get_mut(id)?.healthy = false;
                    crate::pci_device::quarantine_decode(&mut c, command, &mut s.poisoned);
                }
                result
            })
        }
        pub(crate) fn device_bar_length(&self, token: &FunctionToken, index: u8) -> Result<u64> {
            let id = token.0;
            self.with(|s| {
                s.device_config(id)?;
                s.devices.get_mut(id)?.borrow_bar(index)
            })
        }
        pub(crate) fn device_release_bar(&self, token: &FunctionToken, index: u8) {
            let id = token.0;
            self.with(|s| {
                s.devices
                    .get_mut(id)
                    .expect("retained function claim")
                    .release_bar(index)
            });
        }
        pub(crate) fn device_access(
            &self,
            token: &FunctionToken,
            index: u8,
            offset: u64,
            w: MemoryWidth,
            value: Option<u64>,
        ) -> Result<u64> {
            let id = token.0;
            self.with(|s| {
                use crate::pci_device::Configuration;
                let mut config = s.device_config(id)?;
                if config.read(4, true)? & 2 == 0 {
                    return Err(HostError::Denied);
                }
                let d = s.devices.get(id)?;
                if index >= 6 || d.borrowed_bars & (1 << index) == 0 {
                    return Err(HostError::Denied);
                }
                let b = d
                    .bars
                    .get(index as usize)
                    .and_then(|b| *b)
                    .ok_or(HostError::Invalid)?;
                let offset = usize::try_from(offset).map_err(|_| HostError::Invalid)?;
                crate::pci_device::bounds(b.physical.bytes(), offset, width(w))?;
                let l = s.leases.get(b.lease.ok_or(HostError::Denied)?)?;
                let p = l.pointer.checked_add(offset).ok_or(HostError::Invalid)?;
                if p % width(w) != 0 {
                    return Err(HostError::Invalid);
                }
                match value {
                    Some(v) => {
                        unsafe { write(p as *mut u8, w, v) };
                        Ok(0)
                    }
                    None => Ok(unsafe { read(p as *mut u8, w) }),
                }
            })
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
                if s.claimed(Span::new(physical, bytes as u64)?) { return Err(HostError::Denied); }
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
                if s.claimed(Span::new(physical, 4096)?) { return Err(HostError::Denied); }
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
                if s.claimed(l.physical) { return Err(HostError::Denied); }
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
                if s.claimed(l.physical) { return Err(HostError::Denied); }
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
            if let Some(counter) = &self.counter {
                // No mutable State reference or timer programming authority.
                // Sole foreground CPU means the checked admission cannot change
                // during this non-scheduling read; IRQs only touch atomic counters.
                assert!(self.admission.counter_read_allowed(), "unavailable bootstrap Host clock");
                counter.now_ns().expect("real ACPI clock failed")
            } else {
                self.with(|s| s.runtime.now_ns().expect("real ACPI clock failed"))
            }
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
