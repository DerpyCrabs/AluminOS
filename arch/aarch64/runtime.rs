//! Permanent sole-CPU platform owner. No callbacks execute in interrupt entry.
pub use aluminos_acpi::host::Width as IoWidth;

/// Numeric policy only; these values cannot construct an owned vector boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VectorKey {
    pub(crate) base: u64,
    pub(crate) limit: u16,
}
pub(crate) fn matches_owned(
    current: VectorKey,
    installed: VectorKey,
    roots: [u64; 2],
    owned_roots: [u64; 2],
) -> bool {
    current == installed && roots == owned_roots
}
/// Ports are byte-addressed; unaligned word/dword IN/OUT is architectural.
/// Reject wraparound and access straddling the exact exclusively claimed extent.
pub(crate) fn port_address(base: u16, bytes: usize, offset: usize, width: IoWidth) -> Option<u16> {
    if bytes == 0
        || (base as usize).checked_add(bytes)? > 65536
        || offset.checked_add(width.bytes())? > bytes
    {
        return None;
    }
    u16::try_from((base as usize).checked_add(offset)?).ok()
}
/// Bootstrap bindings use priority 0xa0. PMR reads may clear unimplemented low
/// bits (e.g. 0xff reads back 0xf8); admission depends on the real threshold.
pub(crate) fn idle_priority_admits(pmr:u64,group:u64,sre:u64)->bool {
    pmr>0xa0 && pmr<=255 && group&1!=0 && sre&1!=0
}
pub(crate) fn idle_compare_matches(control:u64,compare:u64,armed:u64)->bool {
    control&3==1 && compare==armed
}
/// Permanent sole-timer arbitration, independent of mutable Runtime borrows.
/// Every replacement/cancel invalidates old permits, including skipped waits.

pub(crate) struct IdleArmStamp {
    next:core::sync::atomic::AtomicU64,
    armed:core::sync::atomic::AtomicU64,
}

impl IdleArmStamp {
    pub(crate) const fn new()->Self {Self {next:core::sync::atomic::AtomicU64::new(1),armed:core::sync::atomic::AtomicU64::new(0)}}
    pub(crate) fn prepare(&self)->Option<u64> {
        use core::sync::atomic::Ordering;
        self.next.try_update(Ordering::Relaxed,Ordering::Relaxed,|n|n.checked_add(1)).ok()
    }
    pub(crate) fn publish(&self,generation:u64) {self.armed.store(generation,core::sync::atomic::Ordering::Release);}
    pub(crate) fn invalidate(&self) {self.armed.store(0,core::sync::atomic::Ordering::Release);}
    pub(crate) fn consume(&self,generation:u64)->bool {
        use core::sync::atomic::Ordering;
        generation!=0 && self.armed.compare_exchange(generation,0,Ordering::AcqRel,Ordering::Acquire).is_ok()
    }
}

#[cfg(not(test))]
pub use hardware::{Binding, Error, PortRange, Runtime};
#[cfg(not(test))]
pub(crate) use hardware::{LocalMask, with_local_interrupts_masked};
#[cfg(not(test))]
pub(crate) use hardware::{PrimaryIdleMask,PrimaryIdlePermit};
#[cfg(not(test))]
pub(crate) use hardware::{disable_host_interrupts, restore_host_interrupts, host_mask_depth};
#[cfg(not(test))]
mod hardware {

    use super::super::{interrupt, irq_boot, memory::Active};
    use super::*;
    use crate::boot_memory::Image;
    use aluminos_acpi::Acpi;
    use aluminos_memory::{Mapping, tables::InspectionReport};
    use aluminos_platform::{InterruptController, Polarity, Timer, Trigger};
    use core::{arch::asm, marker::PhantomData};
    // The bootstrap GIC/timer is initialized once. Only CPU0 can issue
    // permits before it transfers interrupt ownership to the SMP runtime.

    static IDLE_ARM:IdleArmStamp=IdleArmStamp::new();

    #[derive(Debug)]
    pub enum Error {
        Boot(irq_boot::Error),
        OwnedMemory(&'static str),
        Interrupt(aluminos_platform::Error),
        Clock(aluminos_platform::Error),
        ChangedState,
        Poisoned,
        InvalidRange,
        Unsupported,
    }
    impl core::fmt::Display for Error {
        fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            match self {
                Self::Boot(error) => write!(out, "interrupt bootstrap: {error:?}"),
                Self::OwnedMemory(error) => write!(out, "owned mapping: {error}"),
                Self::Interrupt(error) => write!(out, "interrupt controller: {error:?}"),
                Self::Clock(error) => write!(out, "timer: {error:?}"),
                other => write!(out, "{other:?}"),
            }
        }
    }
    /// Not cloneable or forgeable; source routing stays allocated permanently.
    pub struct Binding {
        inner: aluminos_platform::Binding,
    }
    pub type InterruptState = super::super::irq_local::Token;
    /// Affine local mask, with copied control identity only. No Runtime/controller
    /// borrow survives into WFI. The permanent exception stack owns late IRQs.

    pub(crate) struct PrimaryIdleBoundary(State);
    impl PrimaryIdleBoundary {
        pub(crate) fn mask(self) -> Result<PrimaryIdleMask,Error> {
            if host_mask_depth()!=0 || !idle_controls(false) {return Err(Error::ChangedState);}
            let token=super::super::irq_local::current().and_then(|local|local.disable())
                .map_err(|_|Error::ChangedState)?;
            Ok(PrimaryIdleMask {token,state:self.0})
        }
    }
    pub(crate) struct PrimaryIdleMask {
        token: InterruptState,
        state: State,
    }
    /// Issued only after this retained Runtime successfully armed its timer.
    /// Inert drop leaves cancellation to the separately owned Host lease.

    pub(crate) struct PrimaryIdlePermit { state:State, generation:u64, compare:u64 }

    impl PrimaryIdleMask {
        pub(crate) fn finish(self, permit: Option<PrimaryIdlePermit>) -> Result<(), Error> {
            if host_mask_depth()!=1 || !capture_runtime(self.state).same(self.state) || !idle_controls(true) {
                fail_closed();
            }
            if let Some(permit)=permit {
                let (control,compare)=idle_compare();
                if !permit.state.same(self.state) || !idle_compare_matches(control,compare,permit.compare)
                    || !IDLE_ARM.consume(permit.generation) {fail_closed();}
                // SAFETY: sole primary CPU, matching local mask, retained admitted
                // Group1 timer route and stack. Caller armed the owned compare and
                // rechecked all sources/deadlines; no mutable service borrow lives.
                unsafe { asm!("dsb sy", "wfi", options(nostack)); }
            }
            // SAFETY: all foreground borrows ended before this consuming call;
            // restore enables counter-only IRQ entry before timer cleanup.
            unsafe { super::super::irq_local::current().map_err(|_| Error::ChangedState)?
                .restore(self.token).map_err(|_| Error::ChangedState) }
        }
    }

    fn idle_controls(masked: bool) -> bool {
        let (daif, pmr, group, sre, hz): (u64,u64,u64,u64,u64);
        // SAFETY: initialized nontrapping EL1 CPU; read-only admission, never
        // modifies priorities or accepts an alternative interrupt owner.
        unsafe { asm!("mrs {0},daif", "mrs {1},icc_pmr_el1", "mrs {2},icc_igrpen1_el1",
            "mrs {3},icc_sre_el1", "mrs {4},cntfrq_el0", out(reg) daif,out(reg) pmr,
            out(reg) group,out(reg) sre,out(reg) hz,options(nostack,preserves_flags)); }
        interrupt::is_foreground_context() && current_cpu_index()==Some(0)
            && super::super::smp::before_host_release() && (daif & 0x80 != 0)==masked
            && idle_priority_admits(pmr,group,sre)
            && super::super::irq_local::current().and_then(|l|l.counter_frequency()).ok()==Some(hz)
    }

    fn idle_compare()->(u64,u64) {
        let (control,compare);
        // SAFETY: initialized nontrapping EL1 timer; read-only confirmation of
        // the retained owner's compare. No device/Runtime borrow is retained.
        unsafe {asm!("mrs {0},cntp_ctl_el0","mrs {1},cntp_cval_el0",out(reg) control,out(reg) compare,options(nostack,preserves_flags));}
        (control,compare)
    }
    /// Caller-supplied exclusive resource owner, never a bare numeric port permit.
    pub struct PortRange<O> {
        _owner: O,
        base: u16,
        bytes: usize,
        _cpu: PhantomData<*mut ()>,
    }

    pub struct Runtime {
        prepared: irq_boot::Prepared,
        boundary: Boundary,
        poisoned: bool,
        local_irqs: &'static super::super::irq_local::Local,
        _cpu: PhantomData<*mut ()>,
    }
    impl Runtime {
        /// The current GIC bootstrap exposes no primary MSI allocator. Keep
        /// admission in the platform boundary, not architecture branches in PCI.
        pub(crate) fn allocate_primary_msi(&mut self)->Result<(aluminos_platform::Binding,aluminos_platform::MsiMessage),Error>{
            Err(Error::Unsupported)
        }
        /// Initialize once and retain the controller, clock and binding returned
        /// by irq_boot::prepare.
        /// # Safety
        /// All irq_boot::prepare contracts apply. Permanently retain Active, Runtime,
        /// image, ACPI, original fault vectors/GDT/TSS/IST and IRQ stack. No SMP,
        /// user mode, migration, register/descriptor mutation or other IRQ owner.
        /// Only this module may temporarily reload the two captured vector states.
        /// Host must serialize foreground access and never call from an ISR.
        pub unsafe fn initialize(
            active: &mut Active,
            acpi: &Acpi,
            image: Image,
            entries: &[&limine::memmap::Entry],
            qualify_timer: bool,
        ) -> Result<(Self, Option<irq_boot::Evidence>), Error> {
            let fatal = capture();
            let (prepared, evidence) =
                unsafe { irq_boot::prepare(active, acpi, image, entries, qualify_timer) }.map_err(Error::Boot)?;
            let irq = capture();
            if fatal.vector() == irq.vector()
                || fatal.roots() != irq.roots()
                || irq.roots() != active.roots()
            {
                return Err(Error::ChangedState);
            }
            Ok((
                Self {
                    prepared,
                    boundary: Boundary { fatal, irq },
                    poisoned: false,
                    // SAFETY: production IRQ/roots preparation admitted the
                    // sole bootstrap CPU and its retained local resources.
                    local_irqs: unsafe { super::super::irq_local::admit(0) }.map_err(|_| Error::ChangedState)?,
                    _cpu: PhantomData,
                },
                evidence,
            ))
        }
        fn check(&self) -> Result<(), Error> {
            if self.poisoned {
                return Err(Error::Poisoned);
            }
            let _mask = LocalMask::new();
            if !capture_runtime(self.boundary.irq).same(self.boundary.irq) {
                return Err(Error::ChangedState);
            }
            Ok(())
        }
        pub fn bind(
            &mut self,
            id: u32,
            trigger: Trigger,
            polarity: Polarity,
        ) -> Result<Binding, Error> {
            let _mask = LocalMask::new();
            self.check()?;
            self.prepared
                .controller
                .bind(id, trigger, polarity)
                .map(|inner| Binding { inner })
                .map_err(Error::Interrupt)
        }
        pub fn mask(&mut self, binding: &Binding) -> Result<(), Error> {
            let _mask = LocalMask::new();
            self.check()?;
            self.prepared
                .controller
                .mask(&binding.inner)
                .map_err(Error::Interrupt)
        }
        pub fn unmask(&mut self, binding: &Binding) -> Result<(), Error> {
            let _mask = LocalMask::new();
            self.check()?;
            self.prepared
                .controller
                .unmask(&binding.inner)
                .map_err(Error::Interrupt)
        }
        /// Replace the owned native timer compare, then unmask its existing binding.
        /// The incoming local mask is preserved; this does not enable local IRQs.
        /// After state checks pass, device/programming failures leave the compare
        /// cancelled and return the original cause.
        /// A previously accepted pending interrupt cannot be retracted.
        pub fn arm_timer(&mut self, absolute_ns: u64) -> Result<(), Error> {

            IDLE_ARM.invalidate();
            let _mask = LocalMask::new();
            self.check()?;
            self.prepared.clock.cancel();
            self.prepared
                .controller
                .mask(&self.prepared._timer_irq)
                .map_err(Error::Interrupt)?;
            self.prepared
                .clock
                .arm_deadline(absolute_ns)
                .map_err(Error::Clock)?;
            if let Err(error) = self.prepared.controller.unmask(&self.prepared._timer_irq) {
                self.prepared.clock.cancel();
                return Err(Error::Interrupt(error));
            }
            Ok(())
        }

        pub(crate) fn primary_idle_boundary(&self) -> Result<PrimaryIdleBoundary, Error> {
            self.check()?;
            Ok(PrimaryIdleBoundary(self.boundary.irq))
        }
        pub(crate) fn arm_primary_idle(&mut self,deadline:u64)->Result<PrimaryIdlePermit,Error> {
            if host_mask_depth()!=1 {return Err(Error::ChangedState);}
            let generation=IDLE_ARM.prepare().ok_or(Error::ChangedState)?;
            self.arm_timer(deadline)?;
            IDLE_ARM.publish(generation);
            Ok(PrimaryIdlePermit {state:self.boundary.irq,generation,compare:idle_compare().1})
        }
        /// Cancel the actual compare and mask its existing controller binding.
        /// Preserves the incoming local mask; already pending delivery may remain.
        pub fn cancel_timer(&mut self) -> Result<(), Error> {

            IDLE_ARM.invalidate();
            let _mask = LocalMask::new();
            self.check()?;
            self.prepared.clock.cancel();
            self.prepared
                .controller
                .mask(&self.prepared._timer_irq)
                .map_err(Error::Interrupt)
        }
        /// Observe the real atomic counter, including the two initialization IRQs.
        /// Like count(), observation remains available without changing hardware.
        pub fn timer_count(&self) -> u64 {
            self.prepared._timer_irq.count()
        }
        /// Exact permanent controller mapping exclusions established by prepare.
        /// Borrowed numeric ranges confer no mapping/access authority.
        pub(crate) fn secondary_gic_region(&self) -> Result<(usize, u64), Error> {
            self.check()?;
            // prepare retains the entire validated GICR mapping at this VA.
            Ok((super::super::irq_boot::SECONDARY_GICR_VA,
                self.prepared.reserved_mmio[1].len))
        }
        pub fn reserved_mmio(&self) -> &[irq_boot::Range] {
            &self.prepared.reserved_mmio
        }
        pub(crate) fn take_service_redistributor(&mut self,
            started: super::super::smp::StartedRedistributor)
            -> Result<irq_boot::ServiceRedistributor, Error> {
            let _mask = LocalMask::new();
            self.check()?;
            self.prepared.take_service_redistributor(started).map_err(Error::Boot)
        }
        pub(crate) fn initialize_service_its(&mut self, mapping: crate::acpi_host::native::ItsMapping,
            target: irq_boot::ServiceRedistributor, frames: &'static crate::frame_owner::Frames)
            -> Result<irq_boot::ServiceRoute, Error> {
            let _mask=LocalMask::new();
            self.check()?;
            let result=self.prepared.initialize_service_its(mapping,target,frames).map_err(Error::Boot);
            if result.is_err() { self.poisoned=true; }
            result
        }
        pub(crate) fn add_service_requester(&mut self,source:crate::acpi_host::native::ItsRequester)
            -> Result<irq_boot::ServiceRoute,Error> {
            let _mask=LocalMask::new();self.check()?;
            let result=self.prepared.add_service_requester(source).map_err(Error::Boot);
            if result.is_err() {self.poisoned=true;}
            result
        }
        /// Architecture-owned port reservations; caller separately excludes serial.
        pub fn reserved_ports(&self) -> &[irq_boot::Range] {
            self.prepared.reserved_ports
        }
        pub fn count(&self, binding: &Binding) -> u64 {
            binding.inner.count()
        }
        pub fn now_ns(&self) -> Result<u64, Error> {
            self.prepared.clock.now_ns().map_err(Error::Clock)
        }
        pub fn counter_reader(&self) -> Option<super::super::time::CounterReader> {
            Some(self.prepared.clock.counter_reader())
        }
        pub fn now_ticks(&self) -> u64 {
            self.prepared.clock.now_ticks()
        }
        pub fn frequency_hz(&self) -> u64 {
            self.prepared.clock.frequency()
        }
        /// End a bootstrap smoke/failure path in a masked state without issuing
        /// a restoration token. This grants no permission to re-enable IRQs or
        /// discard active tokens; successful handoff requires their depth zero.
        pub(crate) fn mask_for_handoff(&self) {
            let _ = mask_local();
        }
        pub fn disable_interrupts(&self) -> InterruptState {
            self.local_irqs.disable().expect("admitted local IRQ mask")
        }
        /// # Safety
        /// Consume the matching same-CPU token in LIFO order, with no live critical
        /// section that still requires masking. Counter-only IRQ entries remain live.
        pub unsafe fn restore_interrupts(&self, state: InterruptState) -> Result<(), Error> {
            self.check()?;
            // SAFETY: caller's no-live-critical-borrow contract; local owner
            // checks physical CPU, generation and LIFO before changing DAIF.
            unsafe { self.local_irqs.restore(state) }.map_err(|_| Error::ChangedState)
        }
        /// # Safety
        /// No active critical section/mask token. Every unmasked source is a retained
        /// valid binding; foreground owns service/deassertion before re-unmasking.
        pub unsafe fn enable_interrupts(&self) -> Result<(), Error> {
            self.check()?;
            unsafe {
                interrupt::enable_local();
            }
            Ok(())
        }
        /// Add permanent RW/NX backing via the original Active verifier, unchanged.
        /// # Safety
        /// Active is this Runtime's same permanent owner. All extend_mapping backing,
        /// cache-alias, ownership and exclusion contracts apply, including ALL RAM
        /// exclusion for MMIO. Caller has no live conflicting aliases or display borrow.
        /// No callbacks/reentrancy/concurrent users. On any error fail closed: keep all
        /// backing and owners forever; do not retry or resume this Runtime.
        pub unsafe fn extend_mapping(
            &mut self,
            active: &mut Active,
            mapping: Mapping,
        ) -> Result<InspectionReport, Error> {
            self.check()?;
            let guard = MappingGuard::enter(&self.boundary, active)?;
            // Existing Active checks original vectors, roots, cache controls and
            // fault resources before touching descriptors and after publication.
            let result = unsafe { extend(active, mapping) };
            drop(guard); // restores only the privately captured IRQ vectors and mask
            if result.is_err() {
                self.poisoned = true;
            }
            result
        }
        /// Consume authentic initialized Pages into a bounded, exclusive virtual
        /// view. File copying/anonymous policy belongs to the personality. Guards
        /// are reserved absent pages; backing never escapes via a direct-map view.
        pub fn map_owned(&mut self, active: &mut Active, pages: crate::frame_owner::Pages<'static>,
            layout: super::super::memory::owned::Layout,
        ) -> Result<super::super::memory::owned::OwnedMapping, Error> {
            self.check()?;
            let guard=MappingGuard::enter(&self.boundary,active)?;
            // SAFETY: guard owns CPU mask/vectors; private Active authenticates
            // backing and reserves a vacant range without caller numeric authority.
            let clock = self.prepared.clock.counter_reader();
            let profile_clock = Some(&clock);
            let result=unsafe { active.map_owned_inner(pages,layout,profile_clock) }.map_err(Error::OwnedMemory);
            drop(guard);
            if result.is_err() { self.poisoned=true; }
            result
        }
        /// Whole owned view only. RO/NX does not imply physical immutability:
        /// retained internal HHDM is RW/NX, with all exposed access relinquished.
        pub fn protect_owned(&mut self, active:&mut Active,
            owner:&mut super::super::memory::owned::OwnedMapping,
            access:super::super::memory::owned::Access,
        ) -> Result<(),Error> {
            self.check()?;
            let guard=MappingGuard::enter(&self.boundary,active)?;
            // SAFETY: same permanent owner and exclusive vector/mask boundary.
            let result=unsafe { active.protect_owned_inner(owner,access) }.map_err(Error::OwnedMemory);
            drop(guard);
            if result.is_err() { self.poisoned=true; }
            result
        }
        /// Returns backing only after verified removal and completed ARM translation invalidation.
        /// Errors consume and quarantine the capability; dropping it never frees.
        pub fn unmap_owned(&mut self, active:&mut Active,
            owner:super::super::memory::owned::OwnedMapping,
        ) -> Result<crate::frame_owner::Pages<'static>,Error> {
            self.check()?;
            let guard=MappingGuard::enter(&self.boundary,active)?;
            // SAFETY: same permanent owner and exclusive vector/mask boundary.
            let result=unsafe { active.unmap_owned_inner(owner) }.map_err(Error::OwnedMemory);
            drop(guard);
            if result.is_err() { self.poisoned=true; }
            result
        }
        /// # Safety
        /// Owner authenticates an exclusive, live native port resource and permits
        /// the requested access widths/side effects. Exclude PIC, serial, PCI config
        /// and every other retained port claim. No aliases or concurrent accesses.
        pub unsafe fn claim_ports<O>(
            &self,
            owner: O,
            base: u16,
            bytes: usize,
        ) -> Result<PortRange<O>, Error> {
            self.check()?;
            claim_ports(owner, base, bytes)
        }
        pub fn io_read<O>(
            &self,
            range: &PortRange<O>,
            offset: usize,
            width: IoWidth,
        ) -> Result<u32, Error> {
            self.check()?;
            let address =
                port_address(range.base, range.bytes, offset, width).ok_or(Error::InvalidRange)?;
            read_port(address, width)
        }
        pub fn io_write<O>(
            &self,
            range: &PortRange<O>,
            offset: usize,
            width: IoWidth,
            value: u32,
        ) -> Result<(), Error> {
            self.check()?;
            let address =
                port_address(range.base, range.bytes, offset, width).ok_or(Error::InvalidRange)?;
            write_port(address, width, value)
        }
    }
    // Host mask operations deliberately borrow no Runtime or device-controller
    // state. The local owner authenticates this CPU independently (ADR0116).
    pub(crate) fn disable_host_interrupts() -> Result<usize, Error> {
        super::super::irq_local::disable_current()
            .map(|token| token.into_raw()).map_err(|_| Error::ChangedState)
    }
    /// # Safety
    /// Current CPU's matching LIFO Host token; no live critical borrow remains.
    pub(crate) unsafe fn restore_host_interrupts(token: usize) -> Result<(), Error> {
        let local = super::super::irq_local::current().map_err(|_| Error::ChangedState)?;
        // SAFETY: same opaque-token retirement obligation; local owner validates
        // CPU, generation and top-of-stack before any state or mask change.
        unsafe { local.restore_raw(token) }.map_err(|_| Error::ChangedState)
    }
    pub(crate) fn host_mask_depth() -> usize {
        with_local_interrupts_masked(|| {
            super::super::irq_local::current().and_then(|local| local.depth())
                .expect("admitted Host mask CPU")
        })
    }
    /// Short allocation-free critical section, valid before Runtime admission.
    /// Prevents a local preempted lock holder from blocking its own successor.
    /// No scheduling, callbacks or escaping protected borrows inside `operation`.
    pub(crate) fn with_local_interrupts_masked<R>(operation: impl FnOnce() -> R) -> R {
        let _mask = LocalMask::new();
        operation()
    }

    pub(crate) struct LocalMask {
        saved: u64,
    }
    impl LocalMask {
        pub(crate) fn new() -> Self {
            Self {
                saved: mask_local(),
            }
        }
    }
    impl Drop for LocalMask {
        fn drop(&mut self) {
            restore_local(self.saved);
        }
    }

    struct Boundary {
        fatal: State,
        irq: State,
    }
    // No arbitrary pointer or callback enters this boundary. Constructed only by
    // initialize after the production preparation path validated original Active.
    struct MappingGuard<'a> {
        boundary: &'a Boundary,
        _mask: LocalMask,
    }
    impl<'a> MappingGuard<'a> {
        fn enter(boundary: &'a Boundary, active: &Active) -> Result<Self, Error> {
            let mask = LocalMask::new();
            let now = capture_runtime(boundary.irq);
            if !matches_owned(
                now.vector(),
                boundary.irq.vector(),
                active.roots(),
                boundary.irq.roots(),
            ) || !now.same(boundary.irq)
            {
                return Err(Error::ChangedState);
            }
            let guard = Self {
                boundary,
                _mask: mask,
            };
            install_vector(boundary.fatal.vector());
            // No user code runs during this interval. Original verifier remains
            // authoritative for physical-memory/cache and owned fault resources.
            if !capture_runtime(boundary.fatal).same(boundary.fatal) {
                fail_closed();
            }
            Ok(guard)
        }
    }
    impl Drop for MappingGuard<'_> {
        fn drop(&mut self) {
            // Unexpected controls cannot be repaired by accepting a new pointer.
            // Keep interrupts masked and stop; never continue on unknown vectors.
            if !capture_runtime(self.boundary.fatal).same(self.boundary.fatal) {
                fail_closed();
            }
            install_vector(self.boundary.irq.vector());
            if !capture_runtime(self.boundary.irq).same(self.boundary.irq) {
                fail_closed();
            }
            // _mask drops AFTER the known IRQ vectors are verified restored.
        }
    }
    fn fail_closed() -> ! {
        super::super::halt()
    }

    #[derive(Clone, Copy)]
    struct State {
        controls: super::super::memory::State,
        vector: VectorKey,
        spsel: u64,
    }
    impl State {
        fn vector(self) -> VectorKey {
            self.vector
        }
        fn roots(self) -> [u64; 2] {
            self.controls.roots
        }
        fn same(self, other: Self) -> bool {
            self.vector == other.vector
                && self.spsel == other.spsel
                && self.controls.same_controls(other.controls)
        }
    }
    fn capture() -> State { capture_with_identity(None) }
    fn capture_runtime(admitted: State) -> State { capture_with_identity(Some(admitted)) }
    fn capture_with_identity(admitted: Option<State>) -> State {
        let (vbar, spsel): (u64, u64);
        unsafe {
            asm!("mrs {}, vbar_el1", "mrs {}, SPSel", out(reg) vbar, out(reg) spsel, options(nostack,preserves_flags));
        }
        State {
            controls: match admitted {
                Some(state) => super::super::memory::capture_runtime(state.controls),
                None => super::super::memory::capture(),
            },
            spsel,
            vector: VectorKey {
                base: vbar,
                limit: 2047,
            },
        }
    }
    fn mask_local() -> u64 {
        let saved: u64;
        unsafe {
            asm!("mrs {}, daif", "msr daifset,#15", "isb", out(reg) saved, options(nostack));
        }
        saved
    }
    fn restore_local(saved: u64) {
        unsafe {
            asm!("msr daif,{}", "isb", in(reg) saved, options(nostack));
        }
    }
    fn install_vector(vector: VectorKey) {
        unsafe {
            asm!("msr vbar_el1,{}", "isb", in(reg) vector.base, options(nostack,preserves_flags));
        }
    }
    unsafe fn extend(active: &mut Active, mapping: Mapping) -> Result<InspectionReport, Error> {
        unsafe { active.extend_mapping(mapping) }
            .map_err(|e| Error::Boot(irq_boot::Error::Mapping(e)))
    }
    fn claim_ports<O>(_owner: O, _base: u16, _bytes: usize) -> Result<PortRange<O>, Error> {
        Err(Error::Unsupported)
    }
    fn read_port(_port: u16, _width: IoWidth) -> Result<u32, Error> {
        Err(Error::Unsupported)
    }
    fn write_port(_port: u16, _width: IoWidth, _value: u32) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

/// Identity is issued by architecture CPU admission, never a caller index.
#[cfg(not(test))]
pub(crate) fn current_cpu_index() -> Option<usize> {
    super::irq_local::current().and_then(|local| local.index()).ok()
}

/// Immutable prepared topology; per-CPU admission is checked separately.
#[cfg(not(test))]
pub(crate) fn cpu_count() -> usize {
    super::smp::cpu_count()
}

/// Architectural performance tier (uniform default on aarch64).
pub(crate) fn cpu_performance_tier(_cpu: usize) -> u8 {
    2
}

/// Composite per-core rank `(tier << 8) | highest_perf`.
pub(crate) fn cpu_performance_rank(cpu: usize) -> u16 {
    u16::from(cpu_performance_tier(cpu)) << 8
}

/// Live frequency scaling factor in Q10 (uniform on aarch64).
pub(crate) fn cpu_freq_scale_q10(_cpu: usize) -> u16 {
    1024
}

/// No-op on aarch64; x86_64 switches Intel HWP between normal and GPU-priority profiles.
#[cfg(not(test))]
pub(crate) fn set_gpu_priority(_enabled: bool) {}

/// No-op on aarch64; x86_64 lazily applies pending HWP profile transitions per CPU.
#[cfg(not(test))]
pub(crate) fn sync_cpu_power_profile(_cpu: usize) {}

#[cfg(not(test))]
#[inline]
pub(crate) fn needs_power_promotion_tick(_cpu: usize) -> bool {
    false
}
