//! Exclusive controller lifecycle, admin commands and owned asynchronous I/O.
//! This layer never exposes raw admin passthrough.
mod io;
pub use io::{Cancelled, IoCompletion, Operation};
use crate::{queue::Pair, wire::{Capabilities, Command, Completion}, Error, Result};
pub const PAGE: usize = 4096;
pub const IO_LARGE_SLOTS: usize = 16;
pub const IO_SMALL_SLOTS: usize = 48;
pub const IO_SLOTS: usize = IO_LARGE_SLOTS + IO_SMALL_SLOTS;
pub const IO_PAYLOAD_BYTES: usize = 256 * PAGE;
pub const IO_SMALL_PAYLOAD_BYTES: usize = 16 * PAGE;
pub const DEMAND_RESERVED_LARGE: usize = 2;
pub const DEMAND_RESERVED_TAGS: usize = 4;
pub const IO_SQ: usize = 3 * PAGE; // 2 pages = 128 SQ entries (64 B each)
pub const IO_CQ: usize = 5 * PAGE; // 1 page  = 128 CQ entries (16 B each)
pub const PAYLOAD_LARGE: usize = 6 * PAGE;
pub const PAYLOAD_SMALL: usize = PAYLOAD_LARGE + IO_LARGE_SLOTS * IO_PAYLOAD_BYTES;
pub const PRP_LISTS: usize = PAYLOAD_SMALL + IO_SMALL_SLOTS * IO_SMALL_PAYLOAD_BYTES;
pub const DMA_BYTES: usize = PRP_LISTS + IO_SLOTS * PAGE;
const LARGE_FREE_ALL: u16 = u16::MAX;
const SMALL_FREE_ALL: u64 = (1u64 << IO_SMALL_SLOTS) - 1;
const ASQ: usize = 0;
const ACQ: usize = PAGE;
const SCRATCH: usize = 2 * PAGE;
const CC: usize = 0x14;
const CSTS: usize = 0x1c;
const POLL_LIMIT: usize = 1_000_000;

/// Owns a dedicated PCI function, mapped BAR and contiguous coherent DMA pages.
/// MMIO and DMA scalar accesses must be volatile. acquire/publish are platform
/// DMA barriers, not compiler-only fences. Construction leaves IRQ routes masked.
/// Drop releases the allocation: Controller retains this entire owner on a
/// failed reset, including mappings and interrupt routes, rather than freeing it.
pub trait Bus {
    /// Successful data command after acknowledgement of its completion.
    fn completed_transfer(&mut self, _operation: Operation, _bytes: usize) {}

    fn dma_base(&self) -> u64;
    fn dma_bytes(&self) -> usize;
    fn bar_bytes(&self) -> u64;
    fn read_reg(&mut self, offset: usize) -> Result<u32>;
    fn write_reg(&mut self, offset: usize, value: u32) -> Result<()>;
    fn read_word(&mut self, offset: usize) -> Result<u32>;
    fn read_bytes(&mut self, offset: usize, output: &mut [u8]) -> Result<()>;
    fn write_bytes(&mut self, offset: usize, input: &[u8]) -> Result<()>;
    fn acquire(&mut self);
    fn publish(&mut self);
    fn now_ns(&self) -> u64;
}

/// Platform IRQ authority is moved into the DMA owner before enabling MSI-X.
/// The route must survive failed reset and any late/spurious notifications.
pub trait InterruptBus: Bus {
    type Route;
    fn enable_interrupts(&mut self, route: Self::Route) -> Result<()>;
}

pub struct Controller<B: Bus> {
    bus: Option<B>,
    caps: Capabilities,
    admin: Pair<1>,
    io: Option<Pair<IO_SLOTS>>,
    requests: [Option<io::Request>; IO_SLOTS],
    large_free: u16,
    small_free: u64,
    io_class: aluminos_block::IoClass,
    info: Option<crate::identify::ControllerInfo>,
    apst_deepest_ps: Option<u8>,
    armed: bool,
    failed: bool,
    interrupts: bool,
}
impl<B: Bus> Controller<B> {
    pub fn initialize(bus: B) -> Result<Self> {
        // Guard the bus before the first fallible MMIO operation: firmware may
        // have left the controller running. An unknown initial state is not a
        // proof of quiescence. A conservative fallback timeout only bounds the
        // cleanup attempt if CAP cannot be read; failed cleanup retains owners.
        let mut controller = Self { bus: Some(bus),
            caps: Capabilities { queue_entries: 2, doorbell_stride: 4, ready_timeout_ns: 500_000_000 },
            admin: Pair::new(0, 2)?, io: None, requests: core::array::from_fn(|_| None),
            large_free: LARGE_FREE_ALL, small_free: SMALL_FREE_ALL,
            io_class: aluminos_block::IoClass::Demand,
            info: None, apst_deepest_ps: None, armed: true, failed: false, interrupts: false };
        controller.admit()?;
        Ok(controller)
    }
    fn admit(&mut self) -> Result<()> {
        let bus = self.bus();
        if bus.dma_base() == 0 || bus.dma_base() & 4095 != 0 || bus.dma_bytes() < DMA_BYTES
            || bus.dma_base().checked_add(DMA_BYTES as u64).is_none() || bus.bar_bytes() < 0x1008 {
            return Err(Error::Bounds);
        }
        let cap = u64::from(bus.read_reg(0)?) | (u64::from(bus.read_reg(4)?) << 32);
        let caps = Capabilities::parse(cap)?;
        caps.doorbell(0, true, bus.bar_bytes())?;
        let entries = caps.queue_entries.min(16);
        self.caps = caps;
        self.admin = Pair::new(0, entries)?;
        self.setup(entries)
    }
    fn bus(&mut self) -> &mut B { self.bus.as_mut().unwrap() }
    pub fn capabilities(&self) -> Capabilities { self.caps }
    pub fn io_queue_depth(&self) -> usize { self.io.as_ref().map_or(0, Pair::capacity) }
    pub fn apst_deepest_ps(&self) -> Option<u8> { self.apst_deepest_ps }
    pub fn set_io_class(&mut self, class: aluminos_block::IoClass) { self.io_class = class; }
    fn wait_status(&mut self, mask: u32, value: u32, fatal: bool) -> Result<()> {
        let start = self.bus().now_ns();
        for _ in 0..POLL_LIMIT {
            let status = self.bus().read_reg(CSTS)?;
            if fatal && status & 2 != 0 { return Err(Error::Controller); }
            if status & mask == value { return Ok(()); }
            if self.bus().now_ns().saturating_sub(start) >= self.caps.ready_timeout_ns { return Err(Error::Timeout); }
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
    fn disable(&mut self) -> Result<()> {
        self.bus().write_reg(CC, 0)?;
        // Flush the posted write and verify that disable was accepted even
        // when RDY was already zero during an unsuccessful enable transition.
        if self.bus().read_reg(CC)? & 1 != 0 { return Err(Error::Controller); }
        self.wait_status(1, 0, false)?;
        self.bus().acquire();
        self.armed = false;
        Ok(())
    }
    fn setup(&mut self, entries: u32) -> Result<()> {
        // NVMe 1.4 §3.1.4: INTMS shall not be accessed when configured for MSI-X.
        if !self.interrupts {
            self.bus().write_reg(0x0c, u32::MAX)?;
        }
        self.disable()?;
        let zeros = [0u8; PAGE];
        for offset in (0..DMA_BYTES).step_by(PAGE) { self.bus().write_bytes(offset, &zeros)?; }
        let base = self.bus().dma_base();
        // From publication onward, failure must prove quiescence before Drop.
        self.armed = true;
        self.bus().write_reg(0x24, (entries-1) | ((entries-1)<<16))?;
        for (offset, address) in [(0x28, base + ASQ as u64), (0x30, base + ACQ as u64)] {
            self.bus().write_reg(offset, address as u32)?;
            self.bus().write_reg(offset+4, (address>>32) as u32)?;
        }
        self.bus().publish();
        // NVM command set, 4 KiB pages, round robin, 64-byte SQ / 16-byte CQ.
        self.bus().write_reg(CC, 1 | (6<<16) | (4<<20))?;
        self.wait_status(1, 1, true)
    }
    fn admin_command(&mut self, command: Command) -> Result<Completion> {
        if self.failed || !self.armed { return Err(Error::Controller); }
        let result = self.execute_admin(command);
        if result.is_err() { self.failed = true; self.admin.poison(); }
        result
    }
    fn execute_admin(&mut self, command: Command) -> Result<Completion> {
        if self.bus().read_reg(CSTS)? & 3 != 1 { return Err(Error::Controller); }
        let submission = self.admin.submit(command)?;
        self.bus().write_bytes(ASQ + usize::from(submission.sq_index)*64, &submission.command.bytes())?;
        self.bus().publish();
        let bar_bytes = self.bus().bar_bytes();
        let doorbell = self.caps.doorbell(0, false, bar_bytes)? as usize;
        self.bus().write_reg(doorbell, u32::from(submission.tail))?;
        let start = self.bus().now_ns();
        for _ in 0..POLL_LIMIT {
            if self.bus().read_reg(CSTS)? & 3 != 1 { return Err(Error::Controller); }
            let offset = ACQ + usize::from(self.admin.cq_index()) * 16;
            let status = self.bus().read_word(offset+12)?;
            if (status & (1<<16) != 0) == self.admin.phase() {
                self.bus().acquire();
                let mut bytes = [0;16]; self.bus().read_bytes(offset, &mut bytes)?;
                let completion = Completion::parse(bytes);
                let receipt = self.admin.complete(completion)?.ok_or(Error::Completion)?;
                self.bus().publish();
                let doorbell = self.caps.doorbell(0, true, bar_bytes)? as usize;
                self.bus().write_reg(doorbell, u32::from(receipt.cq_head))?;
                return Ok(completion);
            }
            if self.bus().now_ns().saturating_sub(start) >= self.caps.ready_timeout_ns { return Err(Error::Timeout); }
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
    fn identify(&mut self, namespace: u32, cns: u32) -> Result<[u8;PAGE]> {
        if self.failed || !self.armed { return Err(Error::Controller); }
        let mut command = Command::new(6, 0, namespace);
        command.set_prps(self.bus().dma_base() + SCRATCH as u64, 0);
        command.0[10] = cns;
        let completion = self.admin_command(command)?;
        if completion.status != 0 { return Err(Error::Unsupported); }
        let mut output = [0;PAGE];
        if let Err(error) = self.bus().read_bytes(SCRATCH, &mut output) {
            self.failed = true; return Err(error);
        }
        Ok(output)
    }
    pub fn identify_controller(&mut self) -> Result<[u8;PAGE]> { self.identify(0, 1) }
    pub fn identify_namespace(&mut self, namespace: u32) -> Result<[u8;PAGE]> {
        if namespace == 0 || namespace == u32::MAX { return Err(Error::Bounds); }
        self.identify(namespace, 0)
    }
    pub fn controller_info(&mut self) -> Result<crate::identify::ControllerInfo> {
        crate::identify::ControllerInfo::parse(&self.identify_controller()?)
    }
    pub fn namespace_info(&mut self, namespace: u32) -> Result<crate::identify::Namespace> {
        crate::identify::Namespace::parse(namespace, &self.identify_namespace(namespace)?)
    }
    pub fn active_namespaces(&mut self, after: u32) -> Result<crate::identify::ActiveNamespaces> {
        if after == u32::MAX { return Err(Error::Bounds); }
        crate::identify::ActiveNamespaces::parse(after, &self.identify(after, 2)?)
    }
    /// Configure one independently owned I/O SQ/CQ pair. Both queues request
    /// contiguous host memory; CQ interrupts target vector zero, whose host
    /// route must remain masked until the platform has installed its handler.
    pub fn configure_io(&mut self) -> Result<crate::identify::ControllerInfo> {
        if self.failed || !self.armed { return Err(Error::Controller); }
        if self.io.is_some() { return Err(Error::Busy); }
        let entries = self.caps.queue_entries.min(128);
        let pair = Pair::<IO_SLOTS>::new(1, entries)?;
        let bar_bytes = self.bus().bar_bytes();
        self.caps.doorbell(1, true, bar_bytes)?;
        let result = self.create_io(entries);
        match result {
            Ok(info) => { self.io = Some(pair); self.info = Some(info); Ok(info) }
            Err(error) => { self.failed = true; self.admin.poison(); Err(error) }
        }
    }
    fn create_io(&mut self, entries: u32) -> Result<crate::identify::ControllerInfo> {
        let info = self.controller_info()?;
        // Number of Queues uses zero-based requested/allocated counts: request
        // exactly one CQ and one SQ. Every successful result grants at least one.
        let mut command = Command::new(9, 0, 0);
        command.0[10] = 7;
        if self.admin_command(command)?.status != 0 { return Err(Error::Unsupported); }
        let base = self.bus().dma_base();
        let mut cq = Command::new(5, 0, 0);
        cq.set_prps(base + IO_CQ as u64, 0);
        cq.0[10] = 1 | ((entries-1) << 16);
        cq.0[11] = 1 | (u32::from(self.interrupts) << 1); // Contiguous CQ, vector zero when routed.
        if self.admin_command(cq)?.status != 0 { return Err(Error::Controller); }
        let mut sq = Command::new(1, 0, 0);
        sq.set_prps(base + IO_SQ as u64, 0);
        sq.0[10] = 1 | ((entries-1) << 16);
        sq.0[11] = 1 | (1 << 16); // PC=1, QPRIO=0, CQID=1.
        if self.admin_command(sq)?.status != 0 { return Err(Error::Controller); }
        self.apst_deepest_ps = None;
        if let Some((table, deepest_ps)) = info.build_apst_table(crate::identify::DEFAULT_APST_MAX_LATENCY_US) {
            if self.bus().write_bytes(SCRATCH, &table).is_ok() {
                self.bus().publish();
                let mut apst = Command::new(9, 0, 0);
                apst.set_prps(base + SCRATCH as u64, 0);
                apst.0[10] = 0x0c; // Feature ID: Autonomous Power State Transition
                apst.0[11] = 1;    // APSTE = 1
                if self.admin_command(apst)?.status == 0 {
                    self.apst_deepest_ps = Some(deepest_ps);
                }
            }
        }
        Ok(info)
    }
    /// Explicit restart after successful cancellation. Old work is never
    /// replayed. Callers must identify namespaces again before resuming I/O.
    pub fn restart_io(&mut self) -> Result<crate::identify::ControllerInfo> {
        if self.armed || self.pending_io() != 0 { return Err(Error::Busy); }
        self.failed = true;
        self.io = None;
        self.info = None;
        self.apst_deepest_ps = None;
        self.large_free = LARGE_FREE_ALL;
        self.small_free = SMALL_FREE_ALL;
        let entries = self.caps.queue_entries.min(16);
        self.admin = Pair::new(0, entries)?;
        self.setup(entries)?;
        self.failed = false;
        self.configure_io()
    }
    /// Requests normal shutdown, then disables the controller before releasing
    /// memory. A shutdown error is still reported even if reset safely fences it.
    pub fn shutdown(&mut self) -> Result<()> {
        if !self.armed { return Ok(()); }
        self.failed = true;
        let graceful = (|| {
            let cc = self.bus().read_reg(CC)?;
            self.bus().write_reg(CC, (cc & !(3<<14)) | (1<<14))?;
            self.wait_status(0xc, 8, true)
        })();
        self.disable()?;
        graceful
    }
}
impl<B: InterruptBus> Controller<B> {
    pub fn enable_interrupts(&mut self, route: B::Route) -> Result<()> {
        if self.interrupts { return Err(Error::Busy); }
        // Select PCI interrupt mode before creating ANY queue that references
        // its vectors. Changing mode under live queues can lose notifications.
        // Caller explicitly cancels, installs the route, then restarts queues.
        if self.armed || self.pending_io()!=0 { return Err(Error::Busy); }
        // Retained MSI-X routing is independent of CC.EN. Cancel/restart keeps
        // that route installed; new CQs again request IEN and vector zero.
        let result = self.bus().enable_interrupts(route);
        match result {
            Ok(()) => { self.interrupts = true; Ok(()) }
            Err(error) => { self.failed = true; Err(error) }
        }
    }
}
impl<B: Bus> Drop for Controller<B> {
    fn drop(&mut self) {
        if self.armed && self.disable().is_err() {
            // Safety fallback: the bus may still DMA. Reclaiming its pages or
            // BAR/IRQ owners here would turn a device failure into corruption.
            if let Some(bus) = self.bus.take() { core::mem::forget(bus); }
        }
    }
}
