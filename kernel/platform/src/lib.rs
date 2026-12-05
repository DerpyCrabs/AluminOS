#![no_std]
//! Bootstrap sole-CPU interrupt primitives. No heap, callbacks, or mutable ISR state.
pub mod work;
use core::{
    marker::PhantomData,
    ptr::NonNull,
    sync::atomic::{AtomicU64, Ordering},
};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unsupported,
    InvalidResource,
    InvalidInterrupt,
    Busy,
    Timeout,
    Overflow,
    ChangedHardware,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trigger {
    Edge,
    Level,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Polarity {
    High,
    Low,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MsiMessage {
    pub address: u64,
    pub data: u32,
}
/// Private construction through the controller; no automatic release while a source can fire.
#[derive(Debug)]
pub struct Binding {
    id: u32,
}
impl Binding {
    /// # Safety
    /// The caller exclusively owns routing for this ID and keeps it installed permanently.
    pub unsafe fn new(id: u32) -> Self {
        Self { id }
    }
    pub fn id(&self) -> u32 {
        self.id
    }
    /// Read-only receipt for the permanently retained interrupt counter.
    /// This does not grant route programming or device acknowledgement rights.
    pub fn source(&self) -> IrqSource { IrqSource { id: self.id } }
    pub fn count(&self) -> u64 {
        IRQ_COUNTS[self.id as usize].load(Ordering::Acquire)
    }
    /// Read-only observation of this permanently installed route. Capture before
    /// foreground notification draining and recheck under the idle CPU's mask.
    pub fn observe(&self) -> IrqObservation {
        IrqObservation { id: self.id, count: self.count() }
    }
}
/// Copyable observation source. Routing ownership remains with Binding.
#[derive(Clone, Copy)]
pub struct IrqSource { id:u32 }
impl IrqSource {
    pub fn observe(self)->IrqObservation {IrqObservation{id:self.id,count:IRQ_COUNTS[self.id as usize].load(Ordering::Acquire)}}
}
/// Confers no routing, masking or counter-write authority. The binding contract
/// retains the route/counter permanently, so an observation cannot dangle.
#[derive(Clone, Copy)]
pub struct IrqObservation { id: u32, count: u64 }
impl IrqObservation {
    pub fn is_current(&self) -> bool {
        IRQ_COUNTS[self.id as usize].load(Ordering::Acquire) == self.count
    }
}
/// Bounded read-only idle predicate for independently routed device interrupts.
/// Adding an observation never replaces an older snapshot of the same route.
pub const IRQ_OBSERVATION_CAPACITY: usize = 64;
#[derive(Clone, Copy)]
pub struct IrqObservations { entries: [Option<IrqObservation>; IRQ_OBSERVATION_CAPACITY] }
impl Default for IrqObservations {
    fn default() -> Self { Self { entries: [None; IRQ_OBSERVATION_CAPACITY] } }
}
impl IrqObservations {
    pub const fn empty() -> Self {
        Self { entries: [None; IRQ_OBSERVATION_CAPACITY] }
    }
    pub fn is_empty(&self) -> bool {
        self.entries.iter().all(Option::is_none)
    }
    pub fn add(&mut self, observation: IrqObservation) -> bool {
        if self.entries.iter().flatten().any(|old| old.id == observation.id) { return false; }
        let Some(slot) = self.entries.iter_mut().find(|slot| slot.is_none()) else { return false; };
        *slot = Some(observation);
        true
    }
    /// Merge without replacing an earlier observation of the same source.
    /// False means capacity was insufficient; the caller must not enter idle.
    pub fn merge(&mut self, other: Self) -> bool {
        for observation in other.entries.into_iter().flatten() {
            if self.entries.iter().flatten().any(|old|old.id==observation.id){continue;}
            if !self.add(observation){return false;}
        }
        true
    }
    pub fn is_current(&self) -> bool {
        self.entries.iter().flatten().all(IrqObservation::is_current)
    }
}
impl From<Option<IrqObservation>> for IrqObservations {
    fn from(observation: Option<IrqObservation>) -> Self {
        let mut result = Self::default();
        if let Some(observation) = observation { assert!(result.add(observation)); }
        result
    }
}
#[cfg(test)]
mod observation_tests {
    use super::*;
    #[test]
    fn idle_set_checks_each_source_and_rejects_replacement_or_overflow() {
        let mut observations = IrqObservations::default();
        assert!(observations.is_current());
        for id in 16000..16064 {
            IRQ_COUNTS[id].store(0, Ordering::Release);
            assert!(observations.add(Binding { id: id as u32 }.observe()));
        }
        assert!(observations.is_current());
        for id in 16000..16064 {
            IRQ_COUNTS[id].store(1, Ordering::Release);
            assert!(!observations.is_current());
            assert!(!observations.add(Binding { id: id as u32 }.observe()));
            assert!(!observations.is_current());
            IRQ_COUNTS[id].store(0, Ordering::Release);
        }
        assert!(!observations.add(Binding { id: 16064 }.observe()));
        assert!(observations.is_current());
    }
    #[test]
    fn merging_idle_sources_preserves_older_epochs_and_reports_capacity() {
        let mut first=IrqObservations::default();
        for id in 16100..16164 {IRQ_COUNTS[id].store(0,Ordering::Release);assert!(first.add(Binding{id:id as u32}.observe()));}
        IRQ_COUNTS[16100].store(1,Ordering::Release);
        let duplicate=Some(Binding{id:16100}.observe()).into();
        assert!(first.merge(duplicate));assert!(!first.is_current());
        assert!(!first.merge(Some(Binding{id:16164}.observe()).into()));
    }
    #[test]
    fn source_receipt_observes_new_deliveries_without_owning_the_route() {
        let binding=Binding{id:16382};let source=binding.source();
        IRQ_COUNTS[16382].store(0,Ordering::Release);let before=source.observe();
        IRQ_COUNTS[16382].store(1,Ordering::Release);
        assert!(!before.is_current());assert!(source.observe().is_current());
    }
    #[test]
    fn delivered_irq_invalidates_prior_idle_observation() {
        // Private model identity, no hardware route or public construction.
        let binding = Binding { id: 16383 };
        IRQ_COUNTS[16383].store(0, Ordering::Release);
        let before = binding.observe();
        assert!(before.is_current());
        IRQ_COUNTS[16383].store(1, Ordering::Release);
        assert!(!before.is_current());
        let after = binding.observe();
        assert!(after.is_current());
        assert!(!before.is_current());
    }
}
// Assembly touches only atomic counter storage, never Rust component state.
#[unsafe(no_mangle)]
static IRQ_COUNTS: [AtomicU64; 16384] = [const { AtomicU64::new(0) }; 16384];
pub trait InterruptController {
    fn bind(&mut self, id: u32, trigger: Trigger, polarity: Polarity) -> Result<Binding, Error>;
    fn mask(&mut self, irq: &Binding) -> Result<(), Error>;
    fn unmask(&mut self, irq: &Binding) -> Result<(), Error>;
    /// Only for explicit polling with IRQs disabled; normal entry acknowledges itself.
    /// # Safety
    /// ID must be the currently active, acknowledged interrupt on this CPU, exactly once.
    unsafe fn acknowledge(&self, id: u32);
}
pub trait Timer {
    fn now_ns(&self) -> Result<u64, Error>;
    fn arm_deadline(&mut self, absolute_ns: u64) -> Result<(), Error>;
    fn cancel(&mut self);
}
mod tick_scale;
pub use tick_scale::TickScale;

pub fn ticks_to_ns(ticks: u64, hz: u64) -> Result<u64, Error> {
    if hz == 0 {
        return Err(Error::Unsupported);
    }
    u64::try_from(ticks as u128 * 1_000_000_000 / hz as u128).map_err(|_| Error::Overflow)
}
pub fn ns_to_ticks(ns: u64, hz: u64) -> Result<u64, Error> {
    if hz == 0 {
        return Err(Error::Unsupported);
    }
    u64::try_from((ns as u128 * hz as u128).div_ceil(1_000_000_000)).map_err(|_| Error::Overflow)
}
/// Retains the mapping owner. Register access is deliberately unsafe: bounds alone
/// cannot authorize a hardware register or its access width/side effects.
pub struct MmioRegion<O, B: OrderingBackend> {
    base: NonNull<u8>,
    physical: u64,
    len: usize,
    _owner: O,
    _cpu: PhantomData<(*mut (), B)>,
}
impl<O, B: OrderingBackend> MmioRegion<O, B> {
    /// # Safety
    /// Owner retains exclusive ACPI-discovered, validated RW/NX Device-nGnRnE (ARM)
    /// or UC (x86) mapping for the entire extent, without aliases. Sole CPU only.
    /// Owner must not release hardware resources on error/unwind while hardware is live.
    pub unsafe fn new(
        owner: O,
        base: NonNull<u8>,
        physical: u64,
        len: usize,
    ) -> Result<Self, Error> {
        if len == 0
            || (base.as_ptr() as usize) & 4095 != 0
            || physical & 4095 != 0
            || physical.checked_add(len as u64).is_none()
            || (base.as_ptr() as usize).checked_add(len).is_none()
        {
            return Err(Error::InvalidResource);
        }
        Ok(Self {
            base,
            physical,
            len,
            _owner: owner,
            _cpu: PhantomData,
        })
    }
    pub fn physical(&self) -> u64 {
        self.physical
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn virtual_base(&self) -> usize {
        self.base.as_ptr() as usize
    }
    pub unsafe fn read32(&self, offset: usize) -> u32 {
        assert!(offset % 4 == 0 && offset.checked_add(4).is_some_and(|n| n <= self.len));
        let v = unsafe { self.base.as_ptr().add(offset).cast::<u32>().read_volatile() };
        B::acquire();
        v
    }
    pub unsafe fn write32(&self, offset: usize, value: u32) {
        assert!(offset % 4 == 0 && offset.checked_add(4).is_some_and(|n| n <= self.len));
        B::publish();
        unsafe {
            self.base
                .as_ptr()
                .add(offset)
                .cast::<u32>()
                .write_volatile(value)
        };
        B::complete();
    }
    pub unsafe fn read64(&self, offset: usize) -> u64 {
        assert!(offset % 8 == 0 && offset.checked_add(8).is_some_and(|n| n <= self.len));
        let v = unsafe { self.base.as_ptr().add(offset).cast::<u64>().read_volatile() };
        B::acquire();
        v
    }
    pub unsafe fn write64(&self, offset: usize, value: u64) {
        assert!(offset % 8 == 0 && offset.checked_add(8).is_some_and(|n| n <= self.len));
        B::publish();
        unsafe {
            self.base
                .as_ptr()
                .add(offset)
                .cast::<u64>()
                .write_volatile(value)
        };
        B::complete();
    }
}
/// Numeric extent validation used by the retained-memory constructor.
pub fn table_extent_is_valid(base: usize, physical: u64, len: usize) -> bool {
    len != 0 && base.checked_add(len).is_some() && physical.checked_add(len as u64).is_some()
}

/// Coherent normal-WB, inner-shareable RAM with physical backing. Tokens are retained
/// permanently by controllers, including failures after a hardware pointer is published.
pub struct TableMemory<O, B: OrderingBackend> {
    base: NonNull<u8>,
    physical: u64,
    len: usize,
    _owner: O,
    _cpu: PhantomData<(*mut (), B)>,
}
impl<O, B: OrderingBackend> TableMemory<O, B> {
    /// # Safety
    /// Owner proves exclusive contiguous physical RAM backing and permanent stable VA,
    /// Normal WB inner-shareable mapping and hardware cache coherency (including ITS).
    /// Reject noncoherent/unknown domains before calling. No heap-VA-as-PA conversion.
    /// No aliases or CPU references while hardware owns bytes; permanently pin owner.
    pub unsafe fn new(
        owner: O,
        base: NonNull<u8>,
        physical: u64,
        len: usize,
    ) -> Result<Self, Error> {
        if !table_extent_is_valid(base.as_ptr() as usize, physical, len) {
            return Err(Error::InvalidResource);
        }
        Ok(Self {
            base,
            physical,
            len,
            _owner: owner,
            _cpu: PhantomData,
        })
    }
    pub fn virtual_base(&self) -> usize {
        self.base.as_ptr() as usize
    }
    pub fn physical(&self) -> u64 {
        self.physical
    }
    pub fn len(&self) -> usize {
        self.len
    }
    /// # Safety
    /// Device must not own/read any byte in the extent until publication completes.
    pub unsafe fn zero(&mut self) {
        unsafe { core::ptr::write_bytes(self.base.as_ptr(), 0, self.len) };
        B::publish();
    }
    /// # Safety
    /// Caller owns this byte, or follows the architecture's LPI property update protocol.
    pub unsafe fn write8(&mut self, offset: usize, value: u8) {
        assert!(offset < self.len);
        unsafe { self.base.as_ptr().add(offset).write_volatile(value) };
        B::publish();
    }
    /// # Safety
    /// Caller owns this command slot until publishing CWRITER; device has completed prior use.
    pub unsafe fn write64(&mut self, offset: usize, value: u64) {
        assert!(
            offset.checked_add(8).is_some_and(|end| end <= self.len)
                && self
                    .base
                    .as_ptr()
                    .wrapping_add(offset)
                    .cast::<u64>()
                    .is_aligned()
        );
        unsafe {
            self.base
                .as_ptr()
                .add(offset)
                .cast::<u64>()
                .write_volatile(value)
        };
        B::publish();
    }
}

/// Architecture-owned ordering for Device registers and coherent normal-WB RAM.
/// # Safety
/// Implementations must order compiler memory operations and actual CPU/device
/// accesses: publish orders prior normal-memory writes before subsequent device
/// writes; acquire orders a completed device read before subsequent normal
/// memory reads; complete finishes prior stores/maintenance before returning.
/// This trait provides ordering, not noncoherent cache maintenance. Constructors
/// require independent hardware coherency proof; unsupported models must reject.
pub unsafe trait OrderingBackend {
    fn publish();
    fn acquire();
    fn complete();
}
