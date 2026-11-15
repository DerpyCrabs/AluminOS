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

#[cfg(not(test))]
pub use hardware::{Binding, Error, InterruptState, PortRange, Runtime};
#[cfg(not(test))]
pub(crate) use hardware::with_local_interrupts_masked;
#[cfg(not(test))]
pub(crate) use hardware::{disable_host_interrupts, restore_host_interrupts, host_mask_depth, MappingContext,mapping_ticks};
#[cfg(not(test))]
mod hardware {

    use super::super::{interrupt, irq_boot, memory::Active};
    use super::*;
    use crate::boot_memory::Image;
    use aluminos_acpi::Acpi;
    use aluminos_memory::{Mapping, tables::InspectionReport};
    use aluminos_platform::{InterruptController, Polarity, Timer, Trigger};
    use core::{arch::asm, marker::PhantomData};

    #[derive(Debug)]
    pub enum Error {
        Boot(irq_boot::Error),
        OwnedMemory(super::super::memory::Error),
        Interrupt(aluminos_platform::Error),
        Clock(aluminos_platform::Error),
        ChangedState,
        Poisoned,
        InvalidRange,
        Unsupported,
    }
    /// Not cloneable or forgeable; source routing stays allocated permanently.
    pub struct Binding {
        inner: aluminos_platform::Binding,
    }
    /// Same-CPU, LIFO restoration token. Cannot be copied or manufactured safely.
    #[must_use]
    pub struct InterruptState {
        bits: u64,
        _cpu: PhantomData<*mut ()>,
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
        _cpu: PhantomData<*mut ()>,
    }
    impl Runtime {
        /// Retained immutable mapping metadata, not another controller owner.
        /// SMP admission must revoke this Runtime's programming before use.
        #[cfg(feature="test-smp")]
        pub(crate) fn secondary_lapic_region(&self) -> Result<(usize,u64),Error> {
            self.check()?;
            Ok(self.prepared.controller.secondary_region())
        }

        /// Initialize once instead of calling irq_boot::smoke separately. Executes
        /// the identical smoke and keeps its tested controller, clock and binding.
        /// # Safety
        /// All irq_boot::smoke contracts apply. Permanently retain Active, Runtime,
        /// image, ACPI, original fault vectors/GDT/TSS/IST and IRQ stack. No SMP,
        /// user mode, migration, register/descriptor mutation or other IRQ owner.
        /// Only this module may temporarily reload the two captured vector states.
        /// Host must serialize foreground access and never call from an ISR.
        pub unsafe fn initialize(
            active: &mut Active,
            acpi: &Acpi,
            image: Image,
            entries: &[&limine::memmap::Entry],
        ) -> Result<(Self, irq_boot::Evidence), Error> {
            let fatal = capture();
            let (prepared, evidence) =
                unsafe { irq_boot::prepare(active, acpi, image, entries) }.map_err(Error::Boot)?;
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
                    _cpu: PhantomData,
                },
                evidence,
            ))
        }
        /// Admit the primary's non-paging base-read control through its sole
        /// Runtime owner. Captured IRQ/fatal boundaries move together; no other
        /// architectural state is accepted as part of this transition.
        #[cfg(feature="test-smp-host")]
        pub(crate) fn admit_base_reads(&mut self) -> Result<bool, Error> {
            let _mask = LocalMask::new();
            self.check()?;
            let before = capture();
            // SAFETY: the primary is in its final owned root, serialized by
            // Host before shared execution; subsequent restoration is forbidden.
            let enabled = unsafe { aluminos_scheduler::context::admit_base_reads() };
            let after = capture();
            let mut expected = before;
            if enabled {expected.cr4 |= aluminos_scheduler::context::FSGSBASE;}
            if after != expected {self.poisoned=true;return Err(Error::ChangedState)}
            self.boundary.irq.cr4=after.cr4;
            self.boundary.fatal.cr4=after.cr4;
            Ok(enabled)
        }
        fn check(&self) -> Result<(), Error> {
            if self.poisoned {
                return Err(Error::Poisoned);
            }
            let _mask = LocalMask::new();
            if !capture().same(self.boundary.irq) {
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
        /// Unmask the owned timer binding, then program its native compare under IF=0.
        /// The incoming local mask is preserved; this does not enable local IRQs.
        /// After state checks pass, device/programming failures leave the compare
        /// cancelled and return the original cause.
        /// A previously accepted pending interrupt cannot be retracted.
        pub fn arm_timer(&mut self, absolute_ns: u64) -> Result<(), Error> {
            let _mask = LocalMask::new();
            self.check()?;
            self.prepared.clock.cancel();
            self.prepared
                .controller
                .mask(&self.prepared._timer_irq)
                .map_err(Error::Interrupt)?;
            // IF stays clear throughout this transaction. Unmask the LVT
            // before programming: an already expired compare can fire at the
            // WRMSR, and a masked LAPIC would discard that sole wakeup.
            self.prepared.controller.unmask(&self.prepared._timer_irq)
                .map_err(Error::Interrupt)?;
            if let Err(error) = self.prepared.clock.arm_deadline(absolute_ns) {
                self.prepared.clock.cancel();
                let _ = self.prepared.controller.mask(&self.prepared._timer_irq);
                return Err(Error::Clock(error));
            }
            Ok(())
        }
        /// Cancel the actual compare and mask its existing controller binding.
        /// Preserves the incoming local mask; already pending delivery may remain.
        pub fn cancel_timer(&mut self) -> Result<(), Error> {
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
        pub fn reserved_mmio(&self) -> &[irq_boot::Range] {
            &self.prepared.reserved_mmio
        }
        #[cfg(feature="test-nvidia")]
        pub(crate) fn allocate_primary_msi(&mut self)->Result<(aluminos_platform::Binding,aluminos_platform::MsiMessage),Error>{
            let _mask=LocalMask::new();self.check()?;
            self.prepared.controller.allocate_msi().map_err(Error::Interrupt)
        }
        #[cfg(feature="test-smp-host")]
        pub(crate) fn allocate_service_msi(&mut self,apic:u32)->Result<(aluminos_platform::Binding,aluminos_platform::MsiMessage),Error>{
            let _mask=LocalMask::new();self.check()?;
            let destination=u8::try_from(apic).map_err(|_|Error::Unsupported)?;
            if destination==255{return Err(Error::Unsupported);}
            self.prepared.controller.allocate_msi_to(destination).map_err(Error::Interrupt)
        }
        #[cfg(feature="test-smp-host")]
        pub(crate) fn take_service_redistributor(&mut self,started:super::super::smp::StartedRedistributor)->Result<irq_boot::ServiceRedistributor,Error>{let _=started;Err(Error::Unsupported)}
        #[cfg(feature="test-smp-host")]
        pub(crate) fn initialize_service_its(&mut self,_:crate::acpi_host::ItsMapping,_:irq_boot::ServiceRedistributor,_:&'static crate::frame_owner::Frames)->Result<irq_boot::ServiceRoute,Error>{Err(Error::Unsupported)}
        #[cfg(feature="test-smp-host")]
        pub(crate) fn add_service_requester(&mut self,_:crate::acpi_host::ItsRequester)->Result<irq_boot::ServiceRoute,Error>{Err(Error::Unsupported)}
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
            #[cfg(any(not(feature="test-smp"),feature="test-smp-host"))] {Some(self.prepared.clock.counter_reader())}
            #[cfg(all(feature="test-smp",not(feature="test-smp-host")))] {None}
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
            InterruptState {
                bits: mask_local(),
                _cpu: PhantomData,
            }
        }
        /// # Safety
        /// Consume the matching same-CPU token in LIFO order, with no live critical
        /// section that still requires masking. Counter-only IRQ entries remain live.
        pub unsafe fn restore_interrupts(&self, state: InterruptState) -> Result<(), Error> {
            self.check()?;
            restore_local(state.bits);
            Ok(())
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
        pub(crate) fn mapping_context(&self) -> Result<MappingContext, Error> {
            self.check()?;
            Ok(MappingContext { boundary: self.boundary, _cpu: PhantomData })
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
            let result=unsafe { active.map_owned_inner(pages,layout) }.map_err(Error::OwnedMemory);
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
        /// Returns backing only after verified removal and real CR3 invalidation.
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
    // Legacy bootstrap generations stay separate from admitted SMP locals.
    // The shared Host API never lends CPU0's token stack to an admitted AP.
    static HOST_MASKS: spin::Mutex<crate::irq_tokens::Stack<u64, 64>> =
        spin::Mutex::new(crate::irq_tokens::Stack::new(0));
    pub(crate) fn disable_host_interrupts() -> Result<usize, Error> {
        #[cfg(feature="test-smp")]
        if super::super::smp::mappings_active() {
            return super::super::irq_local::current().map_err(|_|Error::ChangedState)?
                .disable().map(|token|token.into_raw()).map_err(|_|Error::ChangedState);
        }
        let saved = mask_local();
        let token = HOST_MASKS.lock().push(saved);
        match token {
            Ok(token) => Ok(token),
            Err(_) => { restore_local(saved); Err(Error::ChangedState) }
        }
    }
    /// # Safety
    /// Current admitted CPU's matching LIFO token; no live critical borrow.
    pub(crate) unsafe fn restore_host_interrupts(token: usize) -> Result<(), Error> {
        #[cfg(feature="test-smp")]
        if super::super::smp::mappings_active() {
            // SAFETY: caller ended all mask-protected borrows. The local stack
            // checks CPU, generation and order before touching actual IF.
            return unsafe{super::super::irq_local::current().map_err(|_|Error::ChangedState)?.restore_raw(token)}
                .map_err(|_|Error::ChangedState);
        }
        let saved = HOST_MASKS.lock().pop(token).map_err(|_| Error::ChangedState)?;
        restore_local(saved);
        Ok(())
    }
    pub(crate) fn host_mask_depth() -> usize {
        #[cfg(feature="test-smp")]
        if super::super::smp::mappings_active() {
            return super::super::irq_local::current().and_then(|local|local.depth()).unwrap_or(usize::MAX);
        }
        // This observation can run with IF set. A preemption while holding the
        // token lock would deadlock the successor trying to mask interrupts.
        with_local_interrupts_masked(|| HOST_MASKS.lock().depth())
    }
    /// Short allocation-free critical section, valid before Runtime admission.
    /// Prevents a local preempted lock holder from blocking its own successor.
    /// No scheduling, callbacks or escaping protected borrows inside `operation`.
    pub(crate) fn with_local_interrupts_masked<R>(operation: impl FnOnce() -> R) -> R {
        let _mask = LocalMask::new();
        operation()
    }

    struct LocalMask {
        saved: u64,
    }
    impl LocalMask {
        fn new() -> Self {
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

    #[derive(Clone, Copy)]
    struct Boundary {
        fatal: State,
        irq: State,
    }
    /// Immutable mapping boundary; no timer/controller programming ownership.
    pub(crate) struct MappingContext { boundary: Boundary, _cpu: PhantomData<*mut ()> }
    impl MappingContext {
        pub(crate) fn owns(&self,active:&Active)->bool {active.roots()==self.boundary.irq.roots()}
        pub(crate) fn with_local<R>(&self,operation:impl FnOnce()->R)->Result<R,Error> {
            #[cfg(feature="test-smp")]
            if super::super::smp::mappings_active() {
                let guard=super::super::smp::MappingGuard::enter().map_err(|_|Error::ChangedState)?;
                let result=operation();drop(guard);return Ok(result);
            }
            let guard=MappingGuard::enter_roots(&self.boundary,self.boundary.irq.roots())?;
            let result=operation();drop(guard);Ok(result)
        }
        pub(crate) fn with_active<R>(&self, active: &mut Active,
            f: impl FnOnce(&mut Active) -> Result<R, Error>,
        ) -> Result<R, Error> {
            let guard = MappingGuard::enter(&self.boundary, active)?;
            let result = f(active);
            drop(guard);
            result
        }
    }
    // No arbitrary pointer or callback enters this boundary. Constructed only by
    // initialize after the production preparation path validated original Active.
    struct MappingGuard<'a> {
        boundary: &'a Boundary,
        _mask: LocalMask,
    }
    impl<'a> MappingGuard<'a> {
        fn enter(boundary: &'a Boundary, active: &Active) -> Result<Self, Error> {
            Self::enter_roots(boundary,active.roots())
        }
        fn enter_roots(boundary:&'a Boundary,roots:[u64;2])->Result<Self,Error> {
            let mask = LocalMask::new();
            let now = capture();
            if !matches_owned(
                now.vector(),
                boundary.irq.vector(),
                roots,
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
            if !capture().same(boundary.fatal) {
                fail_closed();
            }
            Ok(guard)
        }
    }
    impl Drop for MappingGuard<'_> {
        fn drop(&mut self) {
            // Unexpected controls cannot be repaired by accepting a new pointer.
            // Keep interrupts masked and stop; never continue on unknown vectors.
            if !capture().same(self.boundary.fatal) {
                fail_closed();
            }
            install_vector(self.boundary.irq.vector());
            if !capture().same(self.boundary.irq) {
                fail_closed();
            }
            // _mask drops AFTER the known IRQ vectors are verified restored.
        }
    }
    fn fail_closed() -> ! {
        super::super::halt()
    }

    #[repr(C, packed)]
    struct Descriptor {
        limit: u16,
        base: u64,
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct State {
        idtr: VectorKey,
        gdtr: VectorKey,
        cr0: u64,
        cr3: u64,
        cr4: u64,
        efer: u64,
        pat: u64,
        segments: [u16; 7],
    }
    impl State {
        fn vector(self) -> VectorKey {
            self.idtr
        }
        fn roots(self) -> [u64; 2] {
            [self.cr3, 0]
        }
        fn same(self, other: Self) -> bool {
            self == other
        }
    }
    fn capture() -> State {
        let mut idtr = Descriptor { limit: 0, base: 0 };
        let mut gdtr = Descriptor { limit: 0, base: 0 };
        let (cr0, cr3, cr4, cs, ss, ds, es, fs, gs, tr);
        unsafe {
            asm!("sidt [{idtr}]", "sgdt [{gdtr}]", "mov {cr0},cr0", "mov {cr3},cr3", "mov {cr4},cr4",
                "mov {cs:x},cs", "mov {ss:x},ss", "mov {ds:x},ds", "mov {es:x},es", "mov {fs:x},fs", "mov {gs:x},gs", "str {tr:x}",
                idtr=in(reg) &mut idtr, gdtr=in(reg) &mut gdtr,
                cr0=out(reg) cr0, cr3=out(reg) cr3, cr4=out(reg) cr4,
                cs=out(reg) cs, ss=out(reg) ss, ds=out(reg) ds, es=out(reg) es, fs=out(reg) fs, gs=out(reg) gs, tr=out(reg) tr,
                options(nostack,preserves_flags));
            State {
                idtr: VectorKey {
                    base: idtr.base,
                    limit: idtr.limit,
                },
                gdtr: VectorKey {
                    base: gdtr.base,
                    limit: gdtr.limit,
                },
                cr0,
                cr3,
                cr4,
                efer: interrupt::read_msr(0xc0000080),
                pat: interrupt::read_msr(0x277),
                segments: [cs, ss, ds, es, fs, gs, tr],
            }
        }
    }
    pub(crate) fn mapping_ticks()->u64 {
        let (lo,hi):(u32,u32);
        // SAFETY: same admitted architectural counter, observation only.
        unsafe {asm!("lfence","rdtsc","lfence",out("eax")lo,out("edx")hi,options(nostack,preserves_flags));}
        (u64::from(hi)<<32)|u64::from(lo)
    }
    fn mask_local() -> u64 {
        let saved: u64;
        unsafe {
            asm!("pushfq", "pop {}", "cli", out(reg) saved);
        }
        saved & 512
    }
    fn restore_local(saved: u64) {
        unsafe {
            if saved != 0 {
                asm!("sti", options(nostack));
            } else {
                asm!("cli", options(nostack));
            }
        }
    }
    fn install_vector(vector: VectorKey) {
        let descriptor = Descriptor {
            base: vector.base,
            limit: vector.limit,
        };
        unsafe {
            asm!("lidt [{}]",in(reg) &descriptor,options(nostack,preserves_flags));
        }
    }
    unsafe fn extend(active: &mut Active, mapping: Mapping) -> Result<InspectionReport, Error> {
        unsafe { active.extend_mapping(mapping) }.map_err(|e| {
            Error::Boot(match e {
                super::super::memory::Error::Input(message) => irq_boot::Error::Mapping(message),
                super::super::memory::Error::State(cause) => irq_boot::Error::MappingState(cause),
                super::super::memory::Error::Tables(stage, cause, report) => irq_boot::Error::MappingTables(stage, cause, report),
            })
        })
    }
    fn claim_ports<O>(owner: O, base: u16, bytes: usize) -> Result<PortRange<O>, Error> {
        port_address(base, bytes, 0, IoWidth::U8).ok_or(Error::InvalidRange)?;
        Ok(PortRange {
            _owner: owner,
            base,
            bytes,
            _cpu: PhantomData,
        })
    }
    fn read_port(port: u16, width: IoWidth) -> Result<u32, Error> {
        // IN is one native operation of exactly the requested width. No nomem:
        // compiler ordering around device I/O is part of the local boundary.
        unsafe {
            Ok(match width {
                IoWidth::U8 => {
                    let v: u8;
                    asm!("in al,dx",in("dx") port,out("al") v,options(nostack,preserves_flags));
                    v as u32
                }
                IoWidth::U16 => {
                    let v: u16;
                    asm!("in ax,dx",in("dx") port,out("ax") v,options(nostack,preserves_flags));
                    v as u32
                }
                IoWidth::U32 => {
                    let v: u32;
                    asm!("in eax,dx",in("dx") port,out("eax") v,options(nostack,preserves_flags));
                    v
                }
            })
        }
    }
    fn write_port(port: u16, width: IoWidth, value: u32) -> Result<(), Error> {
        unsafe {
            match width {
                IoWidth::U8 => {
                    asm!("out dx,al",in("dx") port,in("al") value as u8,options(nostack,preserves_flags))
                }
                IoWidth::U16 => {
                    asm!("out dx,ax",in("dx") port,in("ax") value as u16,options(nostack,preserves_flags))
                }
                IoWidth::U32 => {
                    asm!("out dx,eax",in("dx") port,in("eax") value,options(nostack,preserves_flags))
                }
            }
        }
        Ok(())
    }
}

/// Legacy images admit CPU0; focused SMP images authenticate permanent GS homes.
#[cfg(not(test))]
pub(crate) fn current_cpu_index() -> Option<usize> {
    #[cfg(feature="test-smp")] {super::smp::current_cpu_index()}
    #[cfg(not(feature="test-smp"))] {Some(0)}
}

/// Immutable prepared topology; per-CPU admission is checked separately.
pub(crate) fn cpu_count() -> usize {
    #[cfg(feature="test-smp")] {super::smp::cpu_count()}
    #[cfg(not(feature="test-smp"))] {1}
}
