//! Serialized native ANV callback provider, borrowing the admitted Intel owner.
//! C retains every allocation and joins CPU users before release. These calls
//! run synchronously on the device home; there is no process-global GPU state.
#![deny(unsafe_op_in_unsafe_fn)]
use super::*;
use crate::derpl_bridge::{self as bridge,ImVa};
use alloc::{rc::Rc,vec::Vec};
use core::ffi::c_void;
const OK:i32=0;const INVALID:i32=1;const NOMEM:i32=2;const BUSY:i32=3;const LOST:i32=4;
const ZERO_OWNER:u64=u64::MAX;
static DIAG_STAGE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static DIAG_SEQ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static DIAG_PREFIX: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static DIAG_PENDING: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
// A read guard pins the page through the load. The home takes the writer
// before switching, losing the device or releasing any DMA backing.
struct FastWindow {
    epoch:u64, vm:usize, ptr:usize, base:u64, submitted:u64, fence:u64,
}
static FAST:spin::RwLock<Option<FastWindow>>=spin::RwLock::new(None);
static FAST_ACK_EPOCH: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);
static FAST_ACK_HW: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);
static FAST_ACK_NS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static IDLE_POWER_DEADLINE_NS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
fn publish_idle_power_deadline(wake_held: bool, wake_until: u64, boosted: bool, boost_until: u64) {
    let deadline = crate::derpl_bridge::gf_idle_deadline(wake_held, wake_until, boosted, boost_until);
    IDLE_POWER_DEADLINE_NS.store(deadline, core::sync::atomic::Ordering::Release);
}
pub(crate) fn idle_power_due(now_ns: u64) -> bool {
    let deadline = IDLE_POWER_DEADLINE_NS.load(core::sync::atomic::Ordering::Acquire);
    deadline != 0 && now_ns >= deadline
}
fn fast_poll_disable() {
    use core::sync::atomic::Ordering;
    *FAST.write()=None;
    FAST_ACK_EPOCH.store(u64::MAX, Ordering::Release);
}
pub(crate) fn diag_gpu() -> (u64, u64, u64, u64) {
    use core::sync::atomic::Ordering::Relaxed;
    (DIAG_STAGE.load(Relaxed), DIAG_SEQ.load(Relaxed), DIAG_PREFIX.load(Relaxed), DIAG_PENDING.load(Relaxed))
}
type Buffer=dma::DeviceBuffer<'static,'static,'static,'static>;
#[repr(C)]
#[derive(Default)]
pub struct Allocation{pub token:u64,pub size:u64,pub cpu:*mut u8}
#[repr(C)]
#[derive(Default)]
pub struct Completion{pub sequence:u64,pub irq_identity:u32}
#[repr(C)]
pub struct Operations{
    pub allocate:unsafe extern "C" fn(*mut c_void,u64,u8,*mut Allocation)->i32,
    pub release:unsafe extern "C" fn(*mut c_void,u64)->i32,
    pub bind:unsafe extern "C" fn(*mut c_void,u64,u64,u64,u8)->i32,
    pub unbind:unsafe extern "C" fn(*mut c_void,u64,u64,u64)->i32,
    pub execute:unsafe extern "C" fn(*mut c_void,u64,u64,u64,*mut Completion)->i32,
    pub zero_range:unsafe extern "C" fn(*mut c_void,u64,u64,bool)->i32,
    pub execute_video:unsafe extern "C" fn(*mut c_void,u64,u64,u64,*mut Completion)->i32,
    pub submit_render:Option<unsafe extern "C" fn(*mut c_void,u64,u64,u64)->i32>,
    pub retire_render:Option<unsafe extern "C" fn(*mut c_void,u64,*mut Completion)->i32>,
    pub poll_render:Option<unsafe extern "C" fn(*mut c_void,u64,*mut Completion)->i32>,
}
const _:()={
    assert!(core::mem::size_of::<Allocation>()==24);
    assert!(core::mem::offset_of!(Allocation,cpu)==16);
    assert!(core::mem::size_of::<Completion>()==16);
    assert!(core::mem::offset_of!(Completion,irq_identity)==8);
    assert!(core::mem::size_of::<Operations>()==80);
    assert!(core::mem::offset_of!(Operations,zero_range)==40);
};
pub const OPERATIONS:Operations=Operations{allocate,release,bind,unbind,execute,zero_range,execute_video,submit_render:None,retire_render:None,poll_render:None};
impl BrowserScanout {
    // Each call borrows BAR0 only for programming or observing the plane.
    pub(crate) fn primary_linear_step(&mut self,address:u32,pitch:u32,arm:bool,damage:&aluminos_scene::DamageRegion)
        ->Result<Option<u64>,crate::intel_c10_bus::Error<Fault>> {
        use crate::intel_c10_bus::{Error,PlaneLayout,frame_timestamp_ns};
        let mut bus=self.output.registers();
        let mut phy=self.phy.take().ok_or(Error::Active)?.resume(&mut bus,&self.power);
        let latched=if arm {
            phy.arm_surface_damage(address,PlaneLayout::Linear,pitch,false,damage).map(|()|false)
        } else {
            phy.poll_surface(address,PlaneLayout::Linear,pitch)
        };
        self.phy=Some(phy.suspend());
        if latched? {frame_timestamp_ns(&mut bus,display_timing::Pipe::A).map(Some)} else {Ok(None)}
    }
}
pub(super) struct Record {
    pub(super) token:u64,pub(super) pat:u8,pub(super) buffer:Rc<Buffer>,
    pub(super) writable:bool,pub(super) address:Option<u64>,
    tag:u64,
    va:[Option<ImVa>;2],
    scanout:Option<ImVa>,
    scanout_dpt:Option<Buffer>,
}
impl Record {
    fn unbound(&mut self)->bool {
        if !self.va.iter().flatten().all(|v|bridge::im_va_release(*v,true)){return false;}
        self.va=[None;2];
        self.address=None;
        true
    }
}
/// Bindings, saved hardware LRC state, and completion numbering retained while
/// another client uses RCS.
#[derive(Default)]
pub struct AddressSpace {
    records: Vec<Record>,
    zero: Option<crate::intel_ppgtt::ZeroRange>,
    tree: crate::intel_ppgtt::LiveTree,
    lrc: Option<alloc::boxed::Box<[u8; crate::intel_lrc::CLIENT_STATE_BYTES]>>,
    sequence: u64,
    zero_va: Option<ImVa>,
    render_sequence:u64,
}
const BATCH_CACHE_SIZE: usize = 32;

pub struct Provider<'a>{
    memory:&'a mut Memory,
    device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost,
    route:Option<crate::pci_device::MsiRoute>,
    irq_sources:crate::intel_irq::Interrupts,
    interrupts:Option<crate::completion_event::Registration>,
    records:Vec<Record>,next_token:u64,
    batch_cache:[usize;BATCH_CACHE_SIZE],batch_cache_next:usize,
    ct_send:Vec<u32>,ct_recv:Vec<u32>,
    zero_page:Option<Buffer>,zero:Option<crate::intel_ppgtt::ZeroRange>,
    scratch_tables:Option<Buffer>,
    tree:crate::intel_ppgtt::LiveTree,
    lrc:Option<alloc::boxed::Box<[u8; crate::intel_lrc::CLIENT_STATE_BYTES]>>,
    dirty_pages:Vec<usize>,
    tlb_dirty:bool,
    wake:Option<gt::RenderWake>,
    wake_hold_until:u64,
    base_sequence:u64,client_sequence:u64,disabled:bool,lost:bool,
    boosted:bool,boost_hold_until:u64,waitboosts:u64,
    vm:usize, zero_va:Option<ImVa>,
    render_sequence:u64,
    receipts:alloc::collections::VecDeque<(u64,u64)>,
    private_tags:[u64;2],
    consecutive_seals:u8, render_pairs:u64, overlapped_pairs:u64,
    pat0_bytes:u64, pat1_bytes:u64, pat3_bytes:u64,
    align_2m_fallbacks:u64,
    bind_calls:u64, bind_fast:u64, bind_drains:u64,
    pub error:Option<Error>,
}
const WAKE_HOLD_NS: u64 = 2_000_000;
const BOOST_HOLD_NS: u64 = 100_000_000;

impl<'a> Provider<'a>{
    pub fn new(memory:&'a mut Memory,device:&'static crate::pci_device::Device<'static>,
        host:&'static crate::acpi_host::BootstrapHost)->Result<Self,Error>{
        if !memory.domain.belongs_to(device) || memory.render_lost || !memory.ledger.running() || !memory.rcs_registered || memory.retirement_attempted {
            return Err(Error::Io(HostError::Denied));
        }
        let disabled=!memory.scheduled || memory.owner_disabled.is_some();
        let base_sequence=memory.rcs_queue.last_sequence().ok_or(Error::Io(HostError::Denied))?;
        let pages=memory.frames.allocate(1,1).map_err(|_|Error::Io(HostError::NoMemory))?;
        let mut zero=memory.domain.map_owned(pages,dma::Direction::Bidirectional,(1<<40)-1).map_err(Error::Mapping)?;
        zero.as_bytes_mut().fill(0);
        // 4 static pages for the 4-level PPGTT scratch hierarchy (scratch page,
        // scratch PT, scratch PD, scratch PDP) matching Linux i915/xe pre-Xe2.
        let scratch_pages=memory.frames.allocate(4,1).map_err(|_|Error::Io(HostError::NoMemory))?;
        let mut scratch_buf=memory.domain.map_owned(scratch_pages,dma::Direction::Bidirectional,(1<<40)-1).map_err(Error::Mapping)?;
        let scratch_base = scratch_buf.address().get();
        let scratch_tables = crate::intel_ppgtt::ScratchTables {
            page_dma: scratch_base,
            pt_dma: scratch_base + 4096,
            pd_dma: scratch_base + 8192,
            pdp_dma: scratch_base + 12288,
        };
        {
            let bytes = scratch_buf.as_bytes_mut();
            bytes[..4096].fill(0);
            for (page, entry_val) in [
                (1usize, scratch_tables.page_dma | 3),
                (2usize, scratch_tables.pt_dma | 3),
                (3usize, scratch_tables.pd_dma | 3),
            ] {
                let encoded = entry_val.to_le_bytes();
                for slot in 0..512 {
                    let off = page * 4096 + slot * 8;
                    bytes[off..off + 8].copy_from_slice(&encoded);
                }
            }
        }
        let mut tree = crate::intel_ppgtt::LiveTree::default();
        tree.set_scratch(Some(scratch_tables));
        let route=device.enable_msi(memory.domain)?;
        let Some(zero_tag)=memory.ledger.register() else{return Err(HostError::NoMemory.into())};
        let Some(scratch_tag)=memory.ledger.register() else{
            memory.ledger.reclaim(zero_tag);
            return Err(HostError::NoMemory.into());
        };
        let mut provider=Self{memory,device,host,irq_sources:crate::intel_irq::Interrupts::new(route.binding.count()),route:Some(route),
            interrupts:None,
            records:Vec::new(),next_token:1,
            batch_cache:[usize::MAX;BATCH_CACHE_SIZE],batch_cache_next:0,
            ct_send:alloc::vec![0;ct_setup::H2G_BYTES/4],ct_recv:alloc::vec![0;ct_setup::G2H_BYTES/4],
            zero_page:Some(zero.publish()),zero:None,
            scratch_tables:Some(scratch_buf.publish()),
            tree,
            lrc:None,
            dirty_pages:Vec::new(),
            tlb_dirty:false,
            wake:None,
            wake_hold_until:0,
            base_sequence,client_sequence:0,
            disabled,lost:false,boosted:false,boost_hold_until:0,waitboosts:0,vm:1,zero_va:None,render_sequence:0,receipts:Default::default(),private_tags:[zero_tag,scratch_tag],consecutive_seals:0,render_pairs:0,overlapped_pairs:0,
            pat0_bytes:0,pat1_bytes:0,pat3_bytes:0,align_2m_fallbacks:0,bind_calls:0,bind_fast:0,bind_drains:0,error:None};
        let mut bus=Registers{device,window:None,base:0,pending_reads:0,host};
        crate::intel_irq::arm(&mut bus).map_err(Error::Irq)?;
        drop(bus);
        if let Some(boot)=provider.memory.boot_va {
            // Remove the shared diagnostic root before either client can
            // claim its addresses. Both engines have completed boot work.
            if provider.rebuild_tree(&[],None)!=OK || !bridge::im_va_release(boot,true) {
                provider.memory.ledger.poison();
                return Err(HostError::Denied.into());
            }
            provider.memory.boot_va=None;
            provider.tree.invalidate();
        }
        Ok(provider)
    }
    fn observe_render(&mut self)->Result<(),Error>{
        let hw=self.memory.rcs_queue.retired_sequence();
        if self.receipts.front().is_none_or(|&(seq,_)|seq>hw){return Ok(());}
        let index=self.receipts.iter().position(|&(seq,_)|seq==hw).ok_or(HostError::Denied)?;
        let fence=self.receipts[index].1;
        self.memory.ledger.advance(RCS,fence)?;
        self.receipts.drain(..=index);
        Ok(())
    }
    fn update_fast_window(&self) {
        let window=self.receipts.back().map(|&(submitted,fence)|FastWindow{
            epoch:self.memory.ledger.epoch,vm:self.vm,ptr:self.memory.fence.virtual_base(),
            base:self.base_sequence,submitted,fence,
        });
        *FAST.write()=window;
    }
    fn update_idle_power_deadline(&self) {
        publish_idle_power_deadline(
            self.wake.is_some(),
            self.wake_hold_until,
            self.boosted,
            self.boost_hold_until,
        );
    }
    fn release_wake(&mut self) -> Result<(), Error> {
        if let Some(wake) = self.wake.take() {
            let mut bus = Registers { device: self.device, window: None, base: 0, pending_reads: 0, host: self.host };
            wake.release(&mut bus).map_err(Error::Wake)?;
        }
        self.wake_hold_until = 0;
        self.update_idle_power_deadline();
        Ok(())
    }
    pub(crate) fn release_idle_power(&mut self, now: u64, on_drain: bool) -> Result<(), Error> {
        if self.memory.rcs_queue.has_in_flight() {
            return Ok(());
        }
        // Outside exclusive fullscreen 3D scanout, drop SLPC boost and release
        // FORCEWAKE together as soon as the GPU queue empties so the iGPU enters
        // RC6 at RPn immediately instead of staying waitboosted across long
        // desktop/idle/CPU-compute intervals and consuming shared PSYS PL1 power.
        let desktop_drain = on_drain && !crate::desktop_window::scanout_exclusive();
        if self.boosted && (now >= self.boost_hold_until || desktop_drain) {
            self.set_boost(false)?;
        }
        let release_now = now >= self.wake_hold_until || desktop_drain;
        if self.wake.is_some() && release_now {
            self.release_wake()?;
        } else {
            self.update_idle_power_deadline();
        }
        Ok(())
    }
    pub fn enable_irq_wait(&mut self)->Result<(),Error>{
        let route=self.route.as_ref().ok_or(Error::Io(HostError::Denied))?;
        let home=crate::arch::runtime::current_cpu_index().ok_or(Error::Io(HostError::Denied))?;
        self.interrupts=Some(crate::completion_event::Registration::new(home,route.binding.source())
            .ok_or(Error::Io(HostError::NoMemory))?);
        Ok(())
    }
    pub(crate) fn render_event(&self)->crate::completion_event_abi::Handle {
        let registration=self.interrupts.as_ref().expect("Intel render IRQ registration");
        crate::completion_event_abi::Handle::new(registration.event())
    }
    pub fn allocation_count(&self)->usize {self.records.len()}
    pub fn allocated_bytes(&self)->u64 {self.records.iter().map(|r|r.buffer.len() as u64).sum()}
    fn set_boost(&mut self,boost:bool)->Result<(),Error>{
        if self.boosted==boost{
            if boost {
                self.boost_hold_until=self.host.now_ns().saturating_add(BOOST_HOLD_NS);
                self.update_idle_power_deadline();
            }
            return Ok(());
        }
        let (min,max)=self.memory.slpc_range_mhz;
        if min==0 || min>=max{return Ok(());}
        // Match Linux i915 waitboost (RP0): allow SLPC/PCODE to boost up to the
        // full thermal/power envelope whenever render batches are in flight.
        let target = if boost { max } else { min };
        let mut bus=Registers{device:self.device,window:None,base:0,pending_reads:0,host:self.host};
        let queue=self.memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
        let start=self.host.now_ns();
        let mut spins=0u32;
        loop {
            let sent=gt::RenderWake::with(self.wake.as_ref(),&mut bus,|regs|{
                let mut io=CtIo{notify:crate::intel_guc_mmio::NOTIFY,memory:&mut self.memory.ct,registers:regs};
                Ok(queue.try_set_min_frequency(&mut io,target,&mut self.ct_send))
            }).map_err(Error::Wake)?.map_err(Error::Ct)?;
            if sent{
                self.boosted=boost;
                if boost{
                    self.waitboosts+=1;
                    self.boost_hold_until=self.host.now_ns().saturating_add(BOOST_HOLD_NS);
                }else{
                    self.boost_hold_until=0;
                }
                self.update_idle_power_deadline();
                return Ok(());
            }
            if boost{return Ok(());}
            if self.host.now_ns().wrapping_sub(start)>=100_000_000{return Err(Error::Io(HostError::Denied));}
            if spins < 16 {
                spins += 1;
                core::hint::spin_loop();
            } else if crate::smp_runtime::admitted() {
                if let Ok(home) = crate::smp_runtime::homes().current() {
                    aluminos_scheduler::Thread::yield_now(home);
                } else {
                    core::hint::spin_loop();
                }
            } else {
                core::hint::spin_loop();
            }
        }
    }
    fn boost_wait(&mut self,status:i32)->i32{
        if self.memory.rcs_queue.has_in_flight() && let Err(error)=self.set_boost(true) {
            return self.fail(error);
        }
        status
    }
    fn clear_batch_cache(&mut self) {
        self.batch_cache = [usize::MAX; BATCH_CACHE_SIZE];
        self.batch_cache_next = 0;
    }
    fn contains_bound_batch(&mut self, address: u64, bytes: u64) -> bool {
        let matches = |r: &Record| {
            r.address.is_some_and(|gpu| {
                address >= gpu && address - gpu < r.buffer.len() as u64
                    && bytes <= r.buffer.len() as u64 - (address - gpu)
                    && !self.memory.ledger.pinned(r.tag)
            })
        };
        for &idx in &self.batch_cache {
            if let Some(r) = self.records.get(idx) && matches(r) {
                return true;
            }
        }
        if let Some(idx) = self.records.iter().position(matches) {
            self.batch_cache[self.batch_cache_next] = idx;
            self.batch_cache_next = (self.batch_cache_next + 1) & (BATCH_CACHE_SIZE - 1);
            return true;
        }
        false
    }
    #[track_caller]
    fn fail(&mut self,error:Error)->i32{
        fast_poll_disable();
        self.memory.ledger.poison();
        if let Some(queue)=self.memory.ct_queue.as_mut(){queue.quarantine();}
        if let Some(queue)=self.memory.media_queue.as_mut(){queue.quarantine();}
        let loc = core::panic::Location::caller();
        if matches!(error, Error::Irq(_)) {
            let mut bus = Registers { device: self.device, window: None, base: 0, pending_reads: 0, host: self.host };
            let tile = bus.read(crate::intel_irq::TILE).ok();
            let master = bus.read(crate::intel_irq::MASTER).ok();
            let bank = bus.read(crate::intel_irq::BANK).ok();
            let ident = bus.read(crate::intel_irq::IDENTITY).ok();
            let disp = bus.read(0x44200).ok();
            crate::application_runtime::output(alloc::format!(
                "AluminOS: Intel IRQ diag tile={tile:x?} master={master:x?} bank={bank:x?} ident={ident:x?} disp={disp:x?} msi={} obs={} pipes={:#x}\n",
                self.route.as_ref().map_or(0, |r| r.binding.count()),
                self.irq_sources.observed_msi(),
                self.irq_sources.owned_pipes()
            ).as_bytes());
        }
        crate::boot_journal::record_reason(format_args!("Intel GPU owner lost: {error:?} at {loc}"));
        crate::application_runtime::output(alloc::format!("AluminOS: Intel GPU owner lost: {error:?} at {loc}\n").as_bytes());
        self.lost=true;self.memory.render_lost=true;self.error=Some(error);LOST}
    fn mappings(&self,change:Option<(u64,Option<u64>)>)->Result<Vec<crate::intel_ppgtt::Mapping>,i32>{
        let mut mappings=Vec::new();mappings.try_reserve(self.records.len()).map_err(|_|NOMEM)?;
        for record in &self.records{
            let address=match change{Some((token,address)) if token==record.token=>address,_=>record.address};
            if let Some(gpu)=address{mappings.push(crate::intel_ppgtt::Mapping{
                gpu,dma:record.buffer.address().get(),bytes:record.buffer.len() as u64,writable:record.writable,
                pat: if record.pat == 1 { 0 } else { record.pat }});}
        }
        Ok(mappings)
    }
    /// Exchange the active PPGTT at an idle boundary. DMA buffers stay owned
    /// throughout the replacement and the required heavy TLB invalidation.
    /// Each client retains its disjoint PPGTT sub-tree in `memory.ppgtt`, so
    /// switching spaces copies and flushes only the 4 KiB PML4 root page.
    pub fn exchange_space(&mut self, other: &mut AddressSpace) -> Result<(), i32> {
        if self.lost || !self.memory.ledger.running() {return Err(LOST);}
        let queue = &self.memory.rcs_queue;
        if queue.has_in_flight() || queue.needs_flush() || !self.receipts.is_empty() {
            return Err(BUSY);
        }
        let last = queue.last_sequence().ok_or(INVALID)?;
        fast_poll_disable();
        if other.tree.scratch().is_none() {
            other.tree.set_scratch(self.tree.scratch());
        }
        self.clear_batch_cache();
        self.tree.save_root(self.memory.ppgtt_staging.as_bytes());
        core::mem::swap(&mut self.records, &mut other.records);
        core::mem::swap(&mut self.zero, &mut other.zero);
        core::mem::swap(&mut self.tree, &mut other.tree);
        let status = if self.tree.activate_root(self.memory.ppgtt_staging.as_bytes_mut()) {
            self.dirty_pages.clear();
            self.dirty_pages.push(0);
            self.publish_dirty_pages(true)
        } else {
            let zero = self.zero;
            self.mappings(None).map_or_else(|error| error, |maps| self.rebuild_tree(&maps, zero))
        };
        if status != OK {
            core::mem::swap(&mut self.tree, &mut other.tree);
            core::mem::swap(&mut self.zero, &mut other.zero);
            core::mem::swap(&mut self.records, &mut other.records);
            let _ = self.tree.activate_root(self.memory.ppgtt_staging.as_bytes_mut());
            return Err(status);
        }
        if self.memory.scheduled {
            if let Err(error) = self.swap_lrc(&mut other.lrc) {
                return Err(self.fail(error));
            }
        }
        core::mem::swap(&mut self.client_sequence, &mut other.sequence);
        core::mem::swap(&mut self.render_sequence,&mut other.render_sequence);
        core::mem::swap(&mut self.zero_va,&mut other.zero_va);
        self.vm=3-self.vm;
        self.base_sequence = last.saturating_sub(self.client_sequence);
        Ok(())
    }
    /// Save the outgoing client's hardware-saved RCS LRC (pages 1..14) and load
    /// the incoming client's LRC (or a clean initial LRC for a first-time client)
    /// while preserving the shared ring's live HEAD/TAIL. Caller already disabled
    /// context scheduling via `publish_dirty_pages`.
    fn swap_lrc(
        &mut self,
        other_lrc: &mut Option<alloc::boxed::Box<[u8; crate::intel_lrc::CLIENT_STATE_BYTES]>>,
    ) -> Result<(), Error> {
        let mut outgoing = self.lrc.take().unwrap_or_else(|| {
            alloc::vec![0u8; crate::intel_lrc::CLIENT_STATE_BYTES]
                .into_boxed_slice()
                .try_into()
                .expect("LRC size")
        });
        // SAFETY: `publish_dirty_pages` just acknowledged GuC context disable;
        // the sole RCS context is switched out and CPU exclusively owns its pages.
        unsafe {
            self.memory.context.read_owned_payload(4096, &mut outgoing[..]).map_err(Error::Mapping)?;
            let live_head = u32::from_le_bytes(outgoing[5 * 4..6 * 4].try_into().unwrap());
            let live_tail = u32::from_le_bytes(outgoing[7 * 4..8 * 4].try_into().unwrap());
            let incoming = match other_lrc.take() {
                Some(mut saved) => {
                    crate::intel_lrc::transfer_ring_state(&mut saved[..], &outgoing[..]).map_err(Error::Lrc)?;
                    saved
                }
                None => {
                    let mut fresh: alloc::boxed::Box<[u8; crate::intel_lrc::CLIENT_STATE_BYTES]> =
                        alloc::vec![0u8; crate::intel_lrc::CLIENT_STATE_BYTES]
                            .into_boxed_slice()
                            .try_into()
                            .expect("LRC size");
                    crate::intel_lrc::reset_client_state_for(
                        &mut fresh[..],
                        crate::intel_lrc::GGTT,
                        crate::intel_lrc::RING_GGTT,
                        crate::intel_lrc::RING_BYTES,
                        self.memory.hw_ppgtt_root(),
                        live_head,
                        live_tail,
                        crate::intel_gpu::is_panther_lake(self.memory.pci_id),
                    )
                    .map_err(Error::Lrc)?;
                    fresh
                }
            };
            self.memory.context.write_owned_table_pages(4096, &incoming[..]).map_err(Error::Mapping)?;
            *other_lrc = Some(outgoing);
            // Keep the buffer allocated for the next switch to avoid per-frame 52 KiB heap churn.
            self.lrc = Some(incoming);
        }
        Ok(())
    }
    /// Share a retained producer allocation with the active consumer VM. The
    /// consumer receives a fresh token and its PTEs grant read access only.
    /// The caller owns the parked space and has retired producer submissions.
    pub fn import_for_read(&mut self, producer: &AddressSpace, token: u64) -> Result<u64, i32> {
        if self.lost || !self.memory.ledger.running() {return Err(LOST);}
        let source = producer.records.iter().find(|r| r.token == token && r.writable).ok_or(INVALID)?;
        let token = self.next_token;
        if token == 0 || token == ZERO_OWNER {return Err(NOMEM);}
        self.records.try_reserve(1).map_err(|_| NOMEM)?;
        self.records.push(Record {token, pat:source.pat, buffer:source.buffer.clone(),
            writable:false, address:None, tag:source.tag,va:[None;2],scanout:None,scanout_dpt:None});
        self.next_token=token.checked_add(1).unwrap_or(0);
        Ok(token)
    }
    pub fn scanout_address(&self,address:u64)->Option<u32> {
        self.records.iter().find(|r|r.address==Some(address))?.scanout.map(|v|v.base as u32)
    }
    pub fn service_backlight(&self) {
        crate::intel_backlight::service_pending(self.device, self.host);
    }
    /// Flush Xe2/Xe3 L2/fabric cache to DRAM (`XE2_GLOBAL_INVAL = 0xb404`,
    /// matching Linux `xe_device_l2_flush`) before Display 30 scans out a
    /// newly rendered Tile4 swapchain image. Reuses the retained render wake
    /// when held so active 120 Hz flips add no forcewake handshake overhead.
    pub fn flush_l2_for_display(&mut self) {
        if !crate::intel_gpu::is_panther_lake(self.memory.pci_id) {
            return;
        }
        let mut bus = Registers {
            device: self.device,
            window: None,
            base: 0,
            pending_reads: 0,
            host: self.host,
        };
        let _ = gt::RenderWake::with(self.wake.as_ref(), &mut bus, |regs| {
            let _ = regs.write(0xb404, 1);
            let start = regs.now_ns();
            while regs.read(0xb404).unwrap_or(0) & 1 != 0
                && regs.now_ns().wrapping_sub(start) < 2_000_000
            {
                regs.relax();
            }
            Ok(())
        });
    }
    /// Stable GGTT address for a dedicated ANV linear scanout allocation. Slots above
    /// the boot mappings permit old and replacement swapchains to coexist.
    pub fn scanout_mapping(&mut self,address:u64,install:bool)->Result<(),i32> {
        self.scanout_mapping_mode(address, install, false, 0)
    }
    /// Stable GGTT address for a dedicated ANV Tile4 scanout allocation.
    /// On Display 30 (Xe3LPD / Panther Lake), tiled planes always translate
    /// `PLANE_SURF` through a 1-level Display Page Table (DPT) in GGTT with
    /// power-of-two (POT) tile-row stride padding (`dst_tiles = max(src_tiles, 8).next_power_of_two()`),
    /// matching Linux `intel_fb_needs_pot_stride_remap`. Linear planes and
    /// Display 14 (with `PLANE_CHICKEN_DISABLE_DPT`) scan GGTT directly.
    pub fn scanout_mapping_tiled(&mut self,address:u64,install:bool,pitch:u32)->Result<(),i32> {
        let use_dpt = crate::intel_gpu::is_panther_lake(self.memory.pci_id);
        self.scanout_mapping_mode(address, install, use_dpt, pitch)
    }
    fn scanout_mapping_mode(&mut self,address:u64,install:bool,use_dpt:bool,pitch:u32)->Result<(),i32> {
        if self.lost || !self.memory.ledger.running() {return Err(LOST);}
        let index=self.records.iter().position(|r|r.address==Some(address)).ok_or(INVALID)?;
        let record=&self.records[index];
        let bytes=record.buffer.len() as u64;
        if bytes==0 || bytes%ggtt::PAGE!=0 {return Err(INVALID);}
        let fb_dma=record.buffer.address().get();
        let tag=record.tag;
        let memory=&mut self.memory;
        let mut new_dpt: Option<Buffer> = None;
        let (lease, map_dma, map_bytes) = if install {
            if record.scanout.is_some(){return Err(BUSY);}
            if use_dpt {
                let fb_pages = bytes / ggtt::PAGE;
                let (src_tiles, dst_tiles, tiles_y) = if pitch != 0 && pitch % 128 == 0 {
                    let s = u64::from(pitch / 128);
                    let d = s.max(8).next_power_of_two();
                    (s, d, fb_pages.div_ceil(s))
                } else {
                    (fb_pages, fb_pages, 1)
                };
                let dpt_entries = tiles_y.checked_mul(dst_tiles).ok_or(INVALID)?;
                let dpt_bytes = (dpt_entries.checked_mul(8).ok_or(INVALID)?).next_multiple_of(ggtt::PAGE);
                let dpt_pages = dpt_bytes / ggtt::PAGE;
                let dpt_alloc = memory.frames.allocate_wc(dpt_pages).map_err(|_| NOMEM)?;
                let mut dpt_cpu = memory.domain.map_owned(dpt_alloc, dma::Direction::Bidirectional, (1 << 40) - 1)
                    .map_err(|_| INVALID)?;
                let scratch_pte = ggtt::system_pte(memory.scratch.address().get(), 2).map_err(|_| INVALID)?;
                let table = dpt_cpu.as_bytes_mut();
                for (i, slot) in table.chunks_exact_mut(8).enumerate() {
                    let idx = i as u64;
                    let pte = if idx < dpt_entries {
                        let row = idx / dst_tiles;
                        let col = idx % dst_tiles;
                        if col < src_tiles {
                            let src_page = row * src_tiles + col;
                            if src_page < fb_pages {
                                ggtt::system_pte(fb_dma + src_page * ggtt::PAGE, 2).map_err(|_| INVALID)?
                            } else {
                                scratch_pte
                            }
                        } else {
                            scratch_pte
                        }
                    } else {
                        scratch_pte
                    };
                    slot.copy_from_slice(&pte.to_le_bytes());
                }
                let dpt_dev = dpt_cpu.publish();
                let dpt_dma = dpt_dev.address().get();
                let lease = memory.ledger.scanout(record.token, dpt_bytes).ok_or(NOMEM)?;
                new_dpt = Some(dpt_dev);
                (lease, dpt_dma, dpt_bytes)
            } else {
                let lease = memory.ledger.scanout(record.token, bytes).ok_or(NOMEM)?;
                (lease, fb_dma, bytes)
            }
        } else {
            if memory.ledger.pinned(tag){return Err(BUSY);}
            let lease = record.scanout.ok_or(INVALID)?;
            let (dma, len) = match &record.scanout_dpt {
                Some(dpt) => (dpt.address().get(), dpt.len() as u64),
                None => (fb_dma, bytes),
            };
            (lease, dma, len)
        };
        let base=lease.base as u32;
        let mapping=ggtt::Mapping{gpu:u64::from(base),dma:map_dma,bytes:map_bytes,pat:2};
        let scratch=(!install).then(||memory.scratch.address().get());
        let mut bus=Registers{device:self.device,window:None,base:0,pending_reads:0,host:self.host};
        // GGTT programming needs the GT awake. Reuse the retained wake lease
        // when active so we never clobber an active render wake.
        let temp_wake=if self.wake.is_none() {
            match gt::RenderWake::acquire(&mut bus){Ok(w)=>Some(w),Err(e)=>return Err(self.fail(Error::Wake(e)))}
        } else { None };
        let active_wake = self.wake.as_ref().or(temp_wake.as_ref());
        let result=(||{
            ggtt::write_range(&mut bus,memory.geometry,mapping,scratch).map_err(|e|match e{
                ggtt::InstallError::Layout(_)=>Error::Io(HostError::Denied),
                ggtt::InstallError::Io(f)=>Error::Wake(gt::Error::Io(f)),
            })?;
            // Match Linux xe_ggtt_invalidate() on Xe2/Xe3: blind MMIO read of
            // VF_CAP_REG (0x1901f8) acts as a posted-write barrier before TLB invalidation.
            let _ = bus.read(0x1901f8);
            let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
            let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
            gt::RenderWake::with(active_wake,&mut bus,|regs|{
                let mut io=CtIo{notify:crate::intel_guc_mmio::NOTIFY,memory:&mut memory.ct,registers:regs};
                Ok(queue.invalidate_tlb(crate::intel_guc_ct::TlbTarget::GuC,&mut io,&mut self.ct_send,&mut self.ct_recv,&mut out))
            }).map_err(Error::Wake)?.map_err(Error::Ct)?;
            if let Some(queue)=memory.media_queue.as_mut(){
                gt::with_forcewake(&mut MediaRegisters(&mut bus),|regs|{
                    let mut io=CtIo{notify:crate::intel_guc_mmio::MEDIA_NOTIFY,memory:&mut memory.media_ct,registers:regs.0};
                    Ok(queue.invalidate_tlb(crate::intel_guc_ct::TlbTarget::GuC,&mut io,&mut self.ct_send,&mut self.ct_recv,&mut out))
                }).map_err(Error::Wake)?.map_err(Error::Ct)?;
            }
            Ok(())
        })();
        let release = if let Some(wake) = temp_wake {
            wake.release(&mut bus).map_err(Error::Wake)
        } else { Ok(()) };
        if let Err(e)=result.and(release){return Err(self.fail(e));}
        let ok=if install {memory.ledger.track(base,tag)}
            else {memory.ledger.untrack(base,tag) && bridge::im_va_release(lease,true)};
        if !ok{return Err(self.fail(HostError::Denied.into()));}
        self.records[index].scanout=install.then_some(lease);
        self.records[index].scanout_dpt=if install { new_dpt } else { None };
        Ok(())
    }
    fn rebuild_tree(&mut self, mappings: &[crate::intel_ppgtt::Mapping], zero: Option<crate::intel_ppgtt::ZeroRange>) -> i32 {
        let root = self.memory.ppgtt.address().get();
        match self.tree.rebuild(self.memory.ppgtt_staging.as_bytes_mut(), root, mappings, zero, &mut self.dirty_pages) {
            Ok(()) => self.publish_dirty_pages(true),
            Err(crate::intel_ppgtt::Error::Capacity) => NOMEM,
            Err(_) => INVALID,
        }
    }
    fn publish_dirty_pages(&mut self, invalidate_now: bool) -> i32 {
        if self.dirty_pages.is_empty() && !invalidate_now {
            return OK;
        }
        // Fast path for non-overlapping, scratch-only incremental bind():
        // publish dirty PPGTT pages strictly bottom-up (L1 PT -> L2 PD ->
        // L3 PDP -> L4 PML4) with CLFLUSHOPT+MFENCE per level so no parent
        // pointer becomes visible before its child table, then defer TLB
        // invalidation to the next submission while keeping GuC scheduling
        // enabled for FAST_SUBMIT.
        if !invalidate_now && !self.memory.vcs_scheduled {
            let level_ends = self.tree.dirty_level_ends();
            return match publish_ppgtt_pages_leveled(
                &mut self.memory.ppgtt,
                self.memory.ppgtt_staging.as_bytes(),
                &self.dirty_pages,
                level_ends,
            ) {
                Ok(()) => {
                    self.tlb_dirty = true;
                    OK
                }
                Err(e) => self.fail(e),
            };
        }
        let result = (|| {
            let memory = &mut self.memory;
            let registers = self.device.bar_window(0, 0, 65536)?;
            let mut bus = Registers { device: self.device, window: Some(registers), base: 0, pending_reads: 0, host: self.host };
            if self.wake.is_none() {
                self.wake = Some(gt::RenderWake::acquire(&mut bus).map_err(Error::Wake)?);
                if memory.scheduled {
                    gt::apply_rcs_workarounds_for(&mut bus, memory.pci_id).map_err(Error::Wake)?;
                }
            }
            let wake_now = self.host.now_ns();
            self.wake_hold_until = wake_now.saturating_add(WAKE_HOLD_NS);
            let mut out = [0; crate::intel_guc_transport::MAX_MESSAGE_WORDS];
            disable_vcs(memory, &mut bus, &mut self.ct_send, &mut self.ct_recv, &mut out)?;
            let queue = memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
            let mut io = PpgttIo {
                tables: &mut memory.ppgtt,
                ct: &mut memory.ct,
                queue,
                registers: &mut bus,
                send: &mut self.ct_send,
                recv: &mut self.ct_recv,
                out: &mut out,
                already_disabled: self.disabled,
                held_wake: self.wake.as_ref(),
            };
            use crate::intel_ppgtt::UpdateIo;
            let disabled = io.disable()?;
            if !self.dirty_pages.is_empty() {
                io.publish_pages(memory.ppgtt_staging.as_bytes(), &self.dirty_pages)?;
            }
            if invalidate_now {
                let _ = io.invalidate()?;
                self.tlb_dirty = false;
            } else {
                self.tlb_dirty = true;
            }
            Ok(disabled)
        })();
        match result {
            Ok(disabled) => {
                if let Some(reply) = disabled { self.memory.owner_disabled = Some(reply); }
                self.disabled = true;
                let now = self.host.now_ns();
                if let Err(error) = self.release_idle_power(now, true) {
                    return self.fail(error);
                }
                OK
            }
            Err(e) => self.fail(e),
        }
    }
    /// Mark a tracked scanout surface as handed off to the presenter after its
    /// render fence has been queued, so subsequent frames' conservative backing
    /// pins do not block its flip in `gpu_fence`.
    pub fn scanout_queue(&mut self, address: u64) -> Result<(), i32> {
        if self.lost || !self.memory.ledger.running() {
            return Err(LOST);
        }
        let base = self.scanout_address(address).ok_or(INVALID)?;
        if !self.memory.ledger.queue_present(base) {
            return Err(BUSY);
        }
        Ok(())
    }
    /// Clear the presenter handoff pin on a superseded Mailbox frame after its
    /// render fence has retired without ever flipping to hardware.
    pub fn scanout_unqueue(&mut self, address: u64) -> Result<(), i32> {
        if self.lost || !self.memory.ledger.running() {
            return Err(LOST);
        }
        let base = self.scanout_address(address).ok_or(INVALID)?;
        if !self.memory.ledger.unqueue_present(base) {
            return Err(BUSY);
        }
        Ok(())
    }
    /// Fallback full RCS drain if a direct-scanout surface was presented without
    /// a prior presenter handoff or before its own fence retired in `gpu_fence`.
    pub fn flush_for_flip(&mut self) -> Result<(), Error> {
        if self.memory.rcs_queue.needs_flush() && stream_flush_and_drain(self) != OK {
            return Err(HostError::Denied.into());
        }
        Ok(())
    }
    pub fn flip_event(&mut self,pipe:usize)->Result<Option<(alloc::sync::Arc<crate::completion_event::Event>,u64)>,Error>{
        // Advance `gpu_fence` for all already-completed RCS batches without
        // blocking on newer in-flight frames (which skip queued scanout images).
        if !self.memory.ledger.pending(pipe) && self.memory.rcs_queue.stream_depth() > 0 {
            let _ = stream_poll_step(self, self.render_sequence, false)?;
        }
        let Some(registration)=self.interrupts.as_ref() else{return Ok(None)};
        let event=registration.interrupt_event();
        let epoch=event.snapshot();
        let display30 = crate::intel_gpu::is_panther_lake(self.memory.pci_id);
        let msi=self.route.as_ref().ok_or(Error::Io(HostError::Denied))?.binding.count();
        let mut bus=Registers{device:self.device,window:None,base:0,pending_reads:0,host:self.host};
        crate::intel_dmc::with_wakelock(&mut bus, display30, |bus| -> Result<(), Error> {
            if display30 {
                self.irq_sources.ensure_plane_enabled(bus, pipe).map_err(Error::Irq)?;
            } else {
                self.irq_sources.enable_plane(bus, pipe).map_err(Error::Irq)?;
            }
            self.irq_sources.service(bus, msi, self.irq_sources.owned_pipes()).map_err(Error::Irq)?;
            Ok(())
        })?;
        self.irq_sources.take_flips(1<<pipe);
        Ok(Some((event,epoch)))
    }
    fn cleanup_irq(&mut self)->Result<(),Error>{
        drop(self.interrupts.take());
        if let Some(route)=self.route.take(){
            let masked=(||{
                let registers=self.device.bar_window(0,0,65536)?;
                let mut bus=Registers{device:self.device,window:Some(registers),base:0,pending_reads:0,host:self.host};
                let masked=crate::intel_irq::mask(&mut bus);
                self.irq_sources.restore_planes(&mut bus).map_err(Error::Irq)?;
                masked.map_err(Error::Irq)
            })();
            let disabled=self.device.disable_msi(route).map_err(Error::Io);
            masked?;disabled?;
        }
        Ok(())
    }
    pub fn finish(mut self)->Result<(),Error>{
        fast_poll_disable();
        if self.memory.rcs_queue.needs_flush() && stream_flush_and_drain(&mut self)!=OK {
            return Err(HostError::Denied.into());
        }
        if self.lost || !self.records.is_empty() || self.zero.is_some() || self.memory.rcs_queue.has_in_flight()
            || !self.receipts.is_empty() || !self.memory.ledger.running() {return Err(Error::Io(HostError::Denied));}
        if self.render_pairs!=0 {
            crate::application_runtime::output(alloc::format!("AluminOS: Intel GuC waitboosts={} active={} range-mhz={:?}\n",self.waitboosts,self.boosted,self.memory.slpc_range_mhz).as_bytes());
            crate::application_runtime::output(alloc::format!("AluminOS: Intel render pairs={} first-fence-pending-after-second-kick={}\n",self.render_pairs,self.overlapped_pairs).as_bytes());
        }
        // Unpublish scratch pointers too, before releasing the two private BOs.
        self.tree.set_scratch(None);
        if self.rebuild_tree(&[],None)!=OK || !self.private_tags.iter().all(|&tag|self.memory.ledger.reclaim(tag)) {
            return Err(HostError::Denied.into());
        }
        self.release_wake()?;
        self.cleanup_irq()?;
        // SAFETY: all clients and PPGTT bindings were removed with heavy invalidation;
        // no allocation or C mapping ever exposes the private zero or scratch pages.
        unsafe {
            if let Some(zero)=self.zero_page.take(){drop(zero.reclaim_quiesced());}
            if let Some(scratch)=self.scratch_tables.take(){drop(scratch.reclaim_quiesced());}
        }
        Ok(())
    }
}
impl Drop for Provider<'_>{
    fn drop(&mut self){
        fast_poll_disable();
        if self.zero_page.is_some(){self.memory.ledger.poison();self.memory.render_lost=true;}
        if self.set_boost(false).is_err(){self.memory.render_lost=true;}
        if self.release_wake().is_err(){self.memory.render_lost=true;}
        if self.cleanup_irq().is_err(){self.memory.render_lost=true;}
        // DeviceBuffer retains backing on every unfinished or failed path.
    }
}
fn batch_cache_on_unbind(cache: &mut [usize; BATCH_CACHE_SIZE], index: usize) {
    for slot in cache.iter_mut() {
        if *slot == index {
            *slot = usize::MAX;
        }
    }
}

fn batch_cache_on_swap_remove(cache: &mut [usize; BATCH_CACHE_SIZE], removed: usize, moved_from: usize) {
    for slot in cache.iter_mut() {
        if *slot == removed {
            *slot = usize::MAX;
        } else if *slot == moved_from {
            *slot = removed;
        }
    }
}

fn bind_requires_drain(tree_initialized: bool, overlaps_zero: bool, vcs_scheduled: bool) -> bool {
    !tree_initialized || overlaps_zero || vcs_scheduled
}

fn add_pat_bytes(pat0: &mut u64, pat1: &mut u64, pat3: &mut u64, pat: u8, bytes: u64) {
    match pat {
        0 => *pat0 = pat0.saturating_add(bytes),
        1 => *pat1 = pat1.saturating_add(bytes),
        3 => *pat3 = pat3.saturating_add(bytes),
        _ => {}
    }
}

fn sub_pat_bytes(pat0: &mut u64, pat1: &mut u64, pat3: &mut u64, pat: u8, bytes: u64) {
    match pat {
        0 => *pat0 = pat0.saturating_sub(bytes),
        1 => *pat1 = pat1.saturating_sub(bytes),
        3 => *pat3 = pat3.saturating_sub(bytes),
        _ => {}
    }
}

// SAFETY of every callback: the C adapter lends this live provider exclusively,
// and output structures for this synchronous call. Returned CPU views are held
// until release and joined before execute/release; no callback may reenter it.
unsafe extern "C" fn allocate(context:*mut c_void,bytes:u64,pat:u8,out:*mut Allocation)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost || !p.memory.ledger.running(){return LOST;}
    let Some(out) = (unsafe { out.cast::<core::mem::MaybeUninit<Allocation>>().as_mut() }) else { return INVALID; };
    let status = allocate_record(p.memory,&mut p.next_token,&mut p.records,&mut p.align_2m_fallbacks,bytes,pat,out);
    if status == OK {
        add_pat_bytes(&mut p.pat0_bytes, &mut p.pat1_bytes, &mut p.pat3_bytes, pat, bytes);
    }
    status
}

fn allocate_record(memory:&mut Memory,next_token:&mut u64,records:&mut Vec<Record>,
    align_2m_fallbacks:&mut u64,bytes:u64,pat:u8,out:&mut core::mem::MaybeUninit<Allocation>)->i32 {
    if bytes==0 || bytes%4096!=0 || bytes>isize::MAX as u64{return INVALID;}
    if *next_token==0 || *next_token==ZERO_OWNER{return NOMEM;}
    if records.try_reserve(1).is_err(){return NOMEM;}
    let pages_count = bytes / 4096;
    let align_pages = if pages_count >= 512 { 512 } else { 1 };
        let backing = match pat {
        0 | 3 => {
            if align_pages > 1 {
                memory.frames.allocate(pages_count, align_pages)
                    .or_else(|_| {
                        *align_2m_fallbacks = align_2m_fallbacks.saturating_add(1);
                        memory.frames.allocate(pages_count, 1)
                    })
            } else {
                memory.frames.allocate(pages_count, 1)
            }
        }
        1 | 2 => {
            if align_pages > 1 {
                memory.frames.allocate_wc_aligned(pages_count, align_pages)
                    .or_else(|_| {
                        *align_2m_fallbacks = align_2m_fallbacks.saturating_add(1);
                        memory.frames.allocate_wc(pages_count)
                    })
            } else {
                memory.frames.allocate_wc(pages_count)
            }
        }
        _ => return INVALID,
    };
    let pages=match backing{
        Ok(pages)=>pages,
        Err(_)=>return NOMEM,
    };
    let mut cpu=match memory.domain.map_owned(pages,dma::Direction::Bidirectional,(1<<40)-1){Ok(cpu)=>cpu,Err(_)=>return INVALID};
    // Frames::allocate / allocate_wc already zero-initializes every page before
    // returning Pages, so a second full-buffer zero pass over WC/WB memory is redundant.
    let pointer=cpu.as_bytes_mut().as_mut_ptr();
    let Some(tag)=memory.ledger.register() else{return if memory.ledger.running(){NOMEM}else{LOST}};
    let published = if pat == 0 {
        match cpu.publish_nonsnooping() { Ok(buf) => buf, Err(_) => {memory.ledger.reclaim(tag);return INVALID;} }
    } else {
        cpu.publish()
    };
    let token=*next_token;*next_token=token.checked_add(1).unwrap_or(0);
    records.push(Record{token,pat,buffer:Rc::new(published),writable:true,address:None,tag,va:[None;2],scanout:None,scanout_dpt:None});
    out.write(Allocation{token,size:bytes,cpu:pointer});
    OK
}
unsafe extern "C" fn release(context:*mut c_void,token:u64)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost || !p.memory.ledger.running(){return LOST;}
    match unsafe { release_record(&p.memory.ledger,p.vm,&mut p.records,token) } {
        Ok((removed, moved_from, pat, bytes, reclaimed)) => {
            batch_cache_on_swap_remove(&mut p.batch_cache, removed, moved_from);
            if reclaimed {
                sub_pat_bytes(&mut p.pat0_bytes, &mut p.pat1_bytes, &mut p.pat3_bytes, pat, bytes);
            }
            OK
        }
        Err(status) => status,
    }
}

unsafe fn release_record(ledger:&Ledger,vm:usize,records: &mut Vec<Record>, token: u64) -> Result<(usize, usize, u8, u64, bool), i32> {
    let Some(index)=records.iter().position(|r|r.token==token) else {return Err(INVALID);};
    if records[index].address.is_some() || records[index].scanout.is_some(){return Err(BUSY);}
    // Both unbind paths already fenced the PPGTT and require the scanout to
    // be untracked after GGTT invalidation. Sweep residual reservations before
    // losing the token, even if an imported alias keeps the BO tag alive.
    if !ledger.drain_owner(vm,token) || !ledger.drain_owner(0,token){return Err(LOST);}
    if Rc::strong_count(&records[index].buffer)==1 && !ledger.reclaim(records[index].tag){return Err(LOST);}
    let record=records.swap_remove(index);
    let moved_from=records.len();
    let pat=record.pat;
    let bytes=record.buffer.len() as u64;
    // SAFETY: either never bound, or unbound after GPU retirement and heavy
    // invalidation. The C owner has joined all mapped CPU users before release.
    let reclaimed = if let Ok(buffer)=Rc::try_unwrap(record.buffer) {
        drop(unsafe{buffer.reclaim_quiesced()});
        true
    } else {
        false
    };
    Ok((index, moved_from, pat, bytes, reclaimed))
}
unsafe extern "C" fn bind(context:*mut c_void,token:u64,address:u64,bytes:u64,pat:u8)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost || !p.memory.ledger.running(){return LOST;}
    let Some(index)=p.records.iter().position(|r|r.token==token)else{return INVALID;};
    if address==0 || address%4096!=0 || address>=1<<48 ||
        p.records[index].address.is_some() || bytes!=p.records[index].buffer.len() as u64 || pat!=p.records[index].pat{return INVALID;}
    let Some(end) = address.checked_add(bytes).filter(|&e| e <= (1 << 48)) else { return INVALID; };
    for r in &p.records {
        if let Some(gpu) = r.address && address < gpu + r.buffer.len() as u64 && gpu < end {
            return INVALID;
        }
    }
    // A zero heap is one retained reservation. Existing BO overlap checks
    // govern suballocations within it. Lease any portions outside it too.
    let spans=match p.zero_va {
        Some(z)=>[(address,end.min(z.base)),(address.max(z.base+z.bytes),end)],
        None=>[(address,end),(0,0)],
    };
    let mut leases=[None;2];
    for (i,(start,stop)) in spans.into_iter().enumerate() {
        if start>=stop {continue;}
        let Some(lease)=p.memory.ledger.claim(p.vm,token,start,stop-start) else {
            if let Some(v)=leases[0] && !bridge::im_va_release(v,true){return p.fail(HostError::Denied.into());}
            return NOMEM;
        };
        leases[i]=Some(lease);
    }
    let result=bind_record(p,index,address,bytes,pat,token);
    if result==OK {
        p.records[index].va=leases;
    } else if result!=LOST && !leases.into_iter().flatten().all(|v|bridge::im_va_release(v,true)) {
        return p.fail(HostError::Denied.into());
    }
    result
}
fn bind_record(p:&mut Provider<'_>,index:usize,address:u64,bytes:u64,pat:u8,token:u64)->i32 {
    let mapping = crate::intel_ppgtt::Mapping {
        gpu: address,
        dma: p.records[index].buffer.address().get(),
        bytes,
        writable: p.records[index].writable,
        pat: if pat == 1 { 0 } else { pat },
    };
    let needs_drain = bind_requires_drain(
        p.tree.is_initialized(),
        p.tree.overlaps_zero(address, bytes),
        p.memory.vcs_scheduled,
    );
    let (result, fast_path) = if !needs_drain {
        let root = p.memory.ppgtt.address().get();
        match p.tree.map_incremental(p.memory.ppgtt_staging.as_bytes_mut(), root, mapping, &mut p.dirty_pages) {
            Ok(false) => (p.publish_dirty_pages(false), true),
            Ok(true) => {
                if p.memory.rcs_queue.has_in_flight() || p.memory.rcs_queue.needs_flush() {
                    let status = stream_flush_and_drain(p);
                    if status != OK { return status; }
                }
                (p.publish_dirty_pages(true), false)
            }
            Err(crate::intel_ppgtt::Error::Capacity) => {
                if p.memory.rcs_queue.has_in_flight() {
                    return BUSY;
                }
                if p.memory.rcs_queue.needs_flush() {
                    let status = stream_flush_and_drain(p);
                    if status != OK { return status; }
                }
                let status = match p.mappings(Some((token, Some(address)))) {
                    Ok(m) => p.rebuild_tree(&m, p.zero),
                    Err(e) => e,
                };
                (status, false)
            }
            Err(_) => (INVALID, false),
        }
    } else {
        if p.memory.rcs_queue.has_in_flight() {
            return BUSY;
        }
        if p.memory.rcs_queue.needs_flush() {
            let status = stream_flush_and_drain(p);
            if status != OK { return status; }
        }
        let status = if p.tree.is_initialized() {
            let root = p.memory.ppgtt.address().get();
            match p.tree.map_incremental(p.memory.ppgtt_staging.as_bytes_mut(), root, mapping, &mut p.dirty_pages) {
                Ok(_) => p.publish_dirty_pages(true),
                Err(crate::intel_ppgtt::Error::Capacity) => {
                    match p.mappings(Some((token, Some(address)))) {
                        Ok(m) => p.rebuild_tree(&m, p.zero),
                        Err(e) => e,
                    }
                }
                Err(_) => INVALID,
            }
        } else {
            match p.mappings(Some((token, Some(address)))) {
                Ok(m) => p.rebuild_tree(&m, p.zero),
                Err(e) => e,
            }
        };
        (status, false)
    };
    if result == OK {
        p.records[index].address = Some(address);
        p.bind_calls = p.bind_calls.saturating_add(1);
        if fast_path {
            p.bind_fast = p.bind_fast.saturating_add(1);
        } else {
            p.bind_drains = p.bind_drains.saturating_add(1);
        }
    }
    result
}
unsafe extern "C" fn unbind(context:*mut c_void,token:u64,address:u64,bytes:u64)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost || !p.memory.ledger.running(){return LOST;}
    if p.memory.rcs_queue.needs_flush() {
        let status = stream_flush_and_drain(p);
        if status != OK { return status; }
    }
    if p.memory.rcs_queue.has_in_flight(){return BUSY;}
    let index=match bound_index(&p.records,token,address,bytes){Ok(i)=>i,Err(e)=>return e};
    let result = if p.tree.is_initialized() {
        let root = p.memory.ppgtt.address().get();
        match p.tree.unmap_incremental(p.memory.ppgtt_staging.as_bytes_mut(), root, address, bytes, &mut p.dirty_pages) {
            Ok(()) => p.publish_dirty_pages(true),
            Err(_) => INVALID,
        }
    } else {
        match p.mappings(Some((token, None))) {
            Ok(m) => p.rebuild_tree(&m, p.zero),
            Err(e) => e,
        }
    };
    if result==OK{
        if !p.records[index].unbound(){return p.fail(HostError::Denied.into());}
        batch_cache_on_unbind(&mut p.batch_cache, index);
    }
    result
}
fn bound_index(records: &[Record], token: u64, address: u64, bytes: u64) -> Result<usize,i32> {
    let Some(index)=records.iter().position(|r|r.token==token)else{return Err(INVALID);};
    if records[index].scanout.is_some(){return Err(BUSY);}
    if records[index].address!=Some(address) || bytes!=records[index].buffer.len() as u64{return Err(INVALID);}
    Ok(index)
}

unsafe extern "C" fn zero_range(context:*mut c_void,address:u64,bytes:u64,install:bool)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost || !p.memory.ledger.running(){return LOST;}
    if p.memory.rcs_queue.needs_flush() {
        let status = stream_flush_and_drain(p);
        if status != OK { return status; }
    }
    if p.memory.rcs_queue.has_in_flight(){return BUSY;}
    if install && p.zero.is_some(){return BUSY;}
    if !install && !p.zero.is_some_and(|z|z.gpu==address && z.bytes==bytes){return INVALID;}
    let end=match address.checked_add(bytes){Some(e) if e<=1<<48=>e,_=>return INVALID};
    if address==0 || address%4096!=0 || bytes==0 || bytes%4096!=0{return INVALID;}
    for r in &p.records{
        if r.address.is_some_and(|gpu|gpu<end && address<gpu+r.buffer.len() as u64){return BUSY;}
    }
    let zero=if install{Some(crate::intel_ppgtt::ZeroRange{gpu:address,bytes,
        page_dma:p.zero_page.as_ref().unwrap().address().get()})}else{None};
    let mappings=match p.mappings(None){Ok(m)=>m,Err(e)=>return e};
    let lease=if install {
        let Some(v)=p.memory.ledger.claim(p.vm,ZERO_OWNER,address,bytes) else{return NOMEM};
        v
    } else if let Some(v)=p.zero_va {v} else{return INVALID};
    let result=p.rebuild_tree(&mappings,zero);
    if result!=LOST && (result==OK)!=install && !bridge::im_va_release(lease,true){
        return p.fail(HostError::Denied.into());
    }
    if result==OK && !install && !p.memory.ledger.drain_owner(p.vm,ZERO_OWNER) {
        return p.fail(HostError::Denied.into());
    }
    if result==OK {p.zero=zero;p.zero_va=install.then_some(lease);}
    result
}
unsafe extern "C" fn execute(context:*mut c_void,address:u64,bytes:u64,sequence:u64,out:*mut Completion)->i32{
    unsafe { execute_engine(context,address,bytes,sequence,out,false,false) }
}
unsafe extern "C" fn execute_video(context:*mut c_void,address:u64,bytes:u64,sequence:u64,out:*mut Completion)->i32 {
    unsafe { execute_engine(context,address,bytes,sequence,out,true,false) }
}
unsafe fn execute_engine(context:*mut c_void,address:u64,bytes:u64,sequence:u64,out:*mut Completion,video:bool,defer:bool)->i32 {
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost || !p.memory.ledger.running(){return LOST;}
    if address==0 || address%8!=0 || sequence==0 || sequence<=p.client_sequence || bytes==0 || bytes%4!=0{return INVALID;}
    if !p.contains_bound_batch(address, bytes){return INVALID;}
    let Some(hardware_sequence)=p.base_sequence.checked_add(sequence)else{return p.fail(Error::Io(HostError::Denied));};
    if !video {
        if p.memory.rcs_queue.stream_depth()>=crate::intel_rcs::MAX_STREAM_DEPTH {
            if let Err(e)=stream_poll_step(p,sequence,false){return p.fail(e);}
            if p.memory.rcs_queue.stream_depth()>=crate::intel_rcs::MAX_STREAM_DEPTH{return BUSY;}
        }
        if p.receipts.try_reserve(1).is_err(){return NOMEM;}
    }
    let tags=p.private_tags.into_iter().chain(p.records.iter().filter(|r|r.address.is_some()).map(|r|r.tag));
    let Some(fence)=p.memory.ledger.submit(if video{VCS}else{RCS},tags) else {
        return if p.memory.ledger.running(){NOMEM}else{LOST};
    };
    p.client_sequence=sequence;
    // All admitted batch resources use coherent PAT[3]. This publication
    // barrier orders CPU writes to every resource before the engine kick.
    crate::arch::dma::before_doorbell();
    if video {
        return match execute_vcs(p.memory,p.device,p.host,address).and_then(|()|p.memory.ledger.advance(VCS,fence)) {
            Ok(()) => { unsafe { out.write(Completion{sequence,irq_identity:0}); } OK }
            Err(e) => p.fail(e),
        };
    }
    p.receipts.push_back((hardware_sequence,fence));
    p.render_sequence=sequence;
    let status=render_packet(p,Some((address,hardware_sequence)),defer,out);
    if status==OK && defer && out.is_null(){p.update_fast_window();}
    status
}

#[cfg(test)]
fn start_with_prefix(consecutive_seals:u8,pending:bool,sequence:u64)->bool {
    pending || consecutive_seals<2 || sequence%64==0
}

#[cfg(test)]
fn can_observe_prefix_fence(prefix: Option<u64>, pending: Option<u64>, first: u64) -> bool {
    prefix == Some(first) || (prefix.is_none() && pending.is_some_and(|pend| pend > first))
}

#[cfg(test)]
#[test]
fn deferred_render_adapts_to_serial_and_overlapping_batches() {
    assert!(start_with_prefix(0,false,1));
    assert!(start_with_prefix(1,false,2));
    assert!(!start_with_prefix(2,false,3));
    assert!(start_with_prefix(2,true,4));
    assert!(start_with_prefix(u8::MAX,false,64));
    assert!(can_observe_prefix_fence(Some(10), None, 10));
    assert!(can_observe_prefix_fence(None, Some(11), 10));
    assert!(!can_observe_prefix_fence(None, Some(10), 10));
    assert!(!can_observe_prefix_fence(Some(12), Some(11), 10));
    assert!(!can_observe_prefix_fence(None, None, 10));
}

#[cfg(test)]
#[test]
fn batch_cache_targeted_eviction_and_bind_drain_policy() {
    let mut cache = [usize::MAX; BATCH_CACHE_SIZE];
    cache[0] = 2;
    cache[1] = 5;
    cache[2] = 7;
    cache[31] = 5;

    batch_cache_on_unbind(&mut cache, 2);
    assert_eq!(cache[0], usize::MAX);
    assert_eq!(cache[1], 5);
    assert_eq!(cache[2], 7);

    // swap_remove(3) when len becomes 7 (moved_from == 7): slot holding 7 remaps to 3.
    cache[3] = 3;
    batch_cache_on_swap_remove(&mut cache, 3, 7);
    assert_eq!(cache[3], usize::MAX);
    assert_eq!(cache[2], 3);
    assert_eq!(cache[1], 5);

    // swap_remove(5) when 5 was the last element (moved_from == 5): evicted cleanly.
    batch_cache_on_swap_remove(&mut cache, 5, 5);
    assert_eq!(cache[1], usize::MAX);
    assert_eq!(cache[31], usize::MAX);
    assert_eq!(cache[2], 3);

    // Fast non-draining bind only when initialized, outside ZeroRange, and VCS idle.
    assert!(!bind_requires_drain(true, false, false));
    assert!(bind_requires_drain(false, false, false));
    assert!(bind_requires_drain(true, true, false));
    assert!(bind_requires_drain(true, false, true));

    let (mut p0, mut p1, mut p3) = (0u64, 0u64, 0u64);
    add_pat_bytes(&mut p0, &mut p1, &mut p3, 0, 4 << 20);
    add_pat_bytes(&mut p0, &mut p1, &mut p3, 1, 2 << 20);
    add_pat_bytes(&mut p0, &mut p1, &mut p3, 3, 1 << 20);
    sub_pat_bytes(&mut p0, &mut p1, &mut p3, 1, 1 << 20);
    assert_eq!((p0, p1, p3), (4 << 20, 1 << 20, 1 << 20));
}

fn render_packet(p:&mut Provider<'_>,submission:Option<(u64,u64)>,defer:bool,out:*mut Completion)->i32 {
    let out_is_null=out.is_null();
    let result=(||{
        let memory=&mut p.memory;
        let mut bus=Registers{device:p.device,window:None,base:0,pending_reads:0,host:p.host};
        let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
        if submission.is_some() {
            if p.wake.is_none() {
                p.wake = Some(gt::RenderWake::acquire(&mut bus).map_err(Error::Wake)?);
                if memory.scheduled {
                    gt::apply_rcs_workarounds_for(&mut bus, memory.pci_id).map_err(Error::Wake)?;
                }
            }
            p.wake_hold_until = p.host.now_ns().saturating_add(WAKE_HOLD_NS);
            publish_idle_power_deadline(true, p.wake_hold_until, p.boosted, p.boost_hold_until);
            if p.tlb_dirty {
                let queue = memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
                let mut inv = None;
                gt::RenderWake::with(p.wake.as_ref(), &mut bus, |registers| {
                    let mut io = CtIo { notify: crate::intel_guc_mmio::NOTIFY, memory: &mut memory.ct, registers };
                    inv = Some(queue.invalidate_tlb(crate::intel_guc_ct::TlbTarget::Engines, &mut io, &mut p.ct_send, &mut p.ct_recv, &mut out));
                    Ok(())
                }).map_err(Error::Wake)?;
                inv.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Ct)?;
                p.tlb_dirty = false;
            }
        }
        let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
        let irq_event=p.interrupts.as_ref().map(|registration|registration.interrupt_event());
        let mut io=RcsIo{pci_id:memory.pci_id,ring:&mut memory.ring,context:&mut memory.context,
            fence:&memory.fence,hwsp:&memory.hwsp,ct:&mut memory.ct,queue,registers:&mut bus,
            interrupts:&mut p.irq_sources,route:p.route.as_ref().ok_or(Error::Io(HostError::Denied))?,send:&mut p.ct_send,recv:&mut p.ct_recv,out:&mut out,
            irq_event:irq_event.as_deref(),
            first:!memory.scheduled,resume:p.disabled,held_wake:p.wake.as_ref(),records:Some(&p.records)};
        let queue=&mut memory.rcs_queue;
        if submission.is_none() && queue.pending_sequence().is_none() && queue.prefix_sequence().is_some() {
            queue.seal_prefix(&mut io,0x07400000).map_err(|error|match error{
                crate::intel_rcs::Error::Io(e)=>e,crate::intel_rcs::Error::Protocol(e)=>Error::Rcs(e)})?;
            p.consecutive_seals=p.consecutive_seals.saturating_add(1);
        }
        if let Some((_, seq)) = submission {
            DIAG_SEQ.store(seq, core::sync::atomic::Ordering::Relaxed);
            DIAG_STAGE.store(if defer { 1 } else { 3 }, core::sync::atomic::Ordering::Relaxed);
        } else if !defer {
            DIAG_STAGE.store(6, core::sync::atomic::Ordering::Relaxed);
        }
        let result=match submission {
            Some((address,sequence)) if defer && out_is_null => {
                if queue.stream_depth() >= 12 {
                    queue.reap_stream_fence(&mut io).map_err(|error|match error{
                        crate::intel_rcs::Error::Io(e)=>e,crate::intel_rcs::Error::Protocol(e)=>Error::Rcs(e)})?;
                }
                queue.submit_stream(&mut io,address,0x07400000,sequence).map(|()|None)
            }
            Some((address,sequence)) if defer=>queue.submit(&mut io,address,0x07400000,sequence).map(|()|None),
            Some((address,sequence))=>queue.execute(&mut io,address,0x07400000,sequence).map(Some),
            None if defer=>queue.poll(&mut io),
            None=>queue.retire(&mut io).map(Some),
        };
        if submission.is_some() && result.is_ok() {
            if defer && out_is_null {
                p.disabled=false;
                memory.owner_disabled=None;
            }
            crate::browser_idle::gpu_submit();
            memory.scheduled = true;
        }
        {
            use core::sync::atomic::Ordering::Relaxed;
            DIAG_PREFIX.store(memory.rcs_queue.stream_depth() as u64, Relaxed);
            DIAG_PENDING.store(memory.rcs_queue.stream_tail_sequence().or(memory.rcs_queue.pending_sequence()).unwrap_or(0), Relaxed);
            if let Some((_, seq)) = submission { DIAG_SEQ.store(seq, Relaxed); }
            DIAG_STAGE.store(if submission.is_some() { 1 } else if defer { 2 } else { 3 }, Relaxed);
        }
        super::sample_if_requested(&mut bus);
        // Sample on the submitting home while it still owns the BAR window.
        // MTL_MIRROR_TARGET_WP1 reports the actual GT ratio even under a
        // platform power limit. SLPC's requested range alone cannot show that.
        if let Some((_, sequence)) = submission {
            if result.is_ok() && sequence % 256 == 0 {
                if let (Ok(workpoint), Ok(request), Ok(aux_lo), Ok(limit), Ok(rc6)) = (
                    Bus::read(&mut bus, 0xc60),
                    Bus::read(&mut bus, 0xa008),
                    Bus::read(&mut bus, 0x4200),
                    Bus::read(&mut bus, 0x1381a8),
                    Bus::read(&mut bus, 0x138108),
                ) {
                    let mhz = ((workpoint & 0x1ff) * 50 + 1) / 3;
                    let requested = ((request >> 23) * 50 + 1) / 3;
                    let limits = limit & 0xde3;
                    let pkg_c = crate::arch::package_temp_c().unwrap_or(0);
                    let (large, small) = p.tree.page_counts();
                    let (p0, p1, p3) = (p.pat0_bytes >> 20, p.pat1_bytes >> 20, p.pat3_bytes >> 20);
                    let (binds, fast, drains, fb2m) = (p.bind_calls, p.bind_fast, p.bind_drains, p.align_2m_fallbacks);
                    crate::application_runtime::output(alloc::format!(
                        "AluminOS: Intel render sequence={sequence} gt-mhz={mhz} requested-mhz={requested} limits={limits:#x} rc6-ticks={rc6} pkg-c={pkg_c} waitboost={} aux={aux_lo:#x} pg2m={large} pg4k={small} pat_mb=({p0},{p1},{p3}) binds={binds}({fast}) drains={drains} fb2m={fb2m}\n",
                        p.boosted
                    ).as_bytes());
                }
            }
        }
        result.map_err(|error|match error{
            crate::intel_rcs::Error::Io(e)=>e,crate::intel_rcs::Error::Protocol(e)=>Error::Rcs(e)})
    })();
    if result.is_ok() && let Err(e)=p.observe_render(){return p.fail(e);}
    match result{
        Ok(None) if submission.is_none()=>BUSY,
        Ok(None)=>{
            if p.memory.rcs_queue.stream_depth() >= 2 {
                p.boost_wait(OK)
            } else {
                OK
            }
        }
        Ok(Some(receipt))=>{
            let now = p.host.now_ns();
            if let Err(error) = p.release_idle_power(now, true) { return p.fail(error); }
            p.disabled=false;p.memory.owner_disabled=None;
            unsafe{out.write(Completion{sequence:receipt.sequence-p.base_sequence,irq_identity:receipt.identity});}OK
        },
        Err(e)=>p.fail(e),
    }
}

fn stream_poll_step(p: &mut Provider<'_>, target: u64, blocking: bool) -> Result<(u64, bool), Error> {
    let irq_epoch = crate::completion_event::service_epoch();
    let retired_hw = {
        let mut bus = Registers { device: p.device, window: None, base: 0, pending_reads: 0, host: p.host };
        let mut out = [0; crate::intel_guc_transport::MAX_MESSAGE_WORDS];
        let queue = p.memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
        let irq_event = p.interrupts.as_ref().map(|registration| registration.interrupt_event());
        let mut io = RcsIo {
            pci_id: p.memory.pci_id,
            ring: &mut p.memory.ring, context: &mut p.memory.context,
            fence: &p.memory.fence, hwsp: &p.memory.hwsp, ct: &mut p.memory.ct, queue, registers: &mut bus,
            interrupts: &mut p.irq_sources, route: p.route.as_ref().ok_or(Error::Io(HostError::Denied))?,
            send: &mut p.ct_send, recv: &mut p.ct_recv, out: &mut out,
            irq_event: irq_event.as_deref(),
            first: !p.memory.scheduled, resume: p.disabled, held_wake: p.wake.as_ref(), records: Some(&p.records),
        };
        let target_hw = p.base_sequence.saturating_add(target);
        if blocking {
            p.memory.rcs_queue.retire_stream(&mut io, target_hw)
        } else {
            p.memory.rcs_queue.poll_stream(&mut io)
        }.map_err(|error| match error {
            crate::intel_rcs::Error::Io(e) => e,
            crate::intel_rcs::Error::Protocol(e) => Error::Rcs(e),
        })?
    };
    p.observe_render()?;
    let now = p.host.now_ns();
    {
        use core::sync::atomic::Ordering::Release;
        FAST_ACK_HW.store(retired_hw, Release);
        FAST_ACK_NS.store(now, Release);
        FAST_ACK_EPOCH.store(irq_epoch, Release);
    }
    let empty = p.memory.rcs_queue.stream_depth() == 0;
    {
        use core::sync::atomic::Ordering::Relaxed;
        DIAG_PREFIX.store(p.memory.rcs_queue.stream_depth() as u64, Relaxed);
        DIAG_PENDING.store(p.memory.rcs_queue.stream_tail_sequence().unwrap_or(0), Relaxed);
        DIAG_STAGE.store(if blocking { 6 } else { 2 }, Relaxed);
    }
    if empty {
        p.release_idle_power(now, true)?;
    }
    Ok((retired_hw.saturating_sub(p.base_sequence).min(p.render_sequence), empty))
}

fn stream_flush_and_drain(p: &mut Provider<'_>) -> i32 {
    if p.lost || !p.memory.ledger.running() { return LOST; }
    let result = (|| {
        let memory = &mut p.memory;
        let mut bus = Registers { device: p.device, window: None, base: 0, pending_reads: 0, host: p.host };
        let mut out = [0; crate::intel_guc_transport::MAX_MESSAGE_WORDS];
        if p.wake.is_none() {
            p.wake = Some(gt::RenderWake::acquire(&mut bus).map_err(Error::Wake)?);
            if memory.scheduled {
                gt::apply_rcs_workarounds_for(&mut bus, memory.pci_id).map_err(Error::Wake)?;
            }
        }
        p.wake_hold_until = p.host.now_ns().saturating_add(WAKE_HOLD_NS);
        let queue = memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
        let irq_event = p.interrupts.as_ref().map(|registration| registration.interrupt_event());
        let mut io = RcsIo {
            pci_id: memory.pci_id,
            ring: &mut memory.ring, context: &mut memory.context,
            fence: &memory.fence, hwsp: &memory.hwsp, ct: &mut memory.ct, queue, registers: &mut bus,
            interrupts: &mut p.irq_sources, route: p.route.as_ref().ok_or(Error::Io(HostError::Denied))?,
            send: &mut p.ct_send, recv: &mut p.ct_recv, out: &mut out,
            irq_event: irq_event.as_deref(),
            first: !memory.scheduled, resume: p.disabled, held_wake: p.wake.as_ref(), records: Some(&p.records),
        };
        memory.rcs_queue.flush_and_drain_stream(&mut io, 0x07400040, 64).map_err(|error| match error {
            crate::intel_rcs::Error::Io(e) => e,
            crate::intel_rcs::Error::Protocol(e) => Error::Rcs(e),
        })?;
        p.disabled = false;
        memory.owner_disabled = None;
        p.observe_render()
    })();
    match result {
        Ok(()) => {
            let now = p.host.now_ns();
            if let Err(error) = p.release_idle_power(now, true) {
                return p.fail(error);
            }
            OK
        }
        Err(e) => p.fail(e),
    }
}

/// Synchronous Vulkan clients on one device home. Each callback selects its
/// caller's bindings before entering the existing KMD operation.
pub struct ClientSwitch {
    provider: *mut c_void,
    inactive: AddressSpace,
    epoch:u64,
    active: usize,
}

pub struct ClientContext {
    switch: *mut ClientSwitch,
    epoch:u64,
    id: usize,
    dispatch: *mut c_void,
    dispatch_call: Option<DispatchCall>,
}

impl ClientSwitch {
    // The provider and switch must outlive all C owners. The caller runs all
    // callbacks on one device home and joins them before releasing either.
    pub unsafe fn new(provider: *mut c_void) -> Self {
        let p = unsafe { &mut *provider.cast::<Provider<'_>>() };
        if !p.tree.is_initialized() {
            // Partition the 8192-page PPGTT arena: Client 0 (compositor) owns
            // pages 1..512 (~1 GiB of leaf PTs), Client 1 (app) owns 512..8192 (~15 GiB).
            p.tree.set_pool(1, 512);
        }
        let mut inactive_tree = crate::intel_ppgtt::LiveTree::new(512, 8192);
        inactive_tree.set_scratch(p.tree.scratch());
        let inactive = AddressSpace {
            tree: inactive_tree,
            ..AddressSpace::default()
        };
        fast_poll_disable();
        Self {provider, inactive,epoch:p.memory.ledger.epoch,active:0}
    }

    pub fn contexts(&mut self) -> [ClientContext; 2] {
        core::array::from_fn(|id| ClientContext {switch: self, epoch:self.epoch, id, dispatch: core::ptr::null_mut(), dispatch_call: None})
    }

    unsafe fn select(&mut self, id: usize) -> Result<*mut c_void, i32> {
        if self.active != id {
            let provider = unsafe {&mut *self.provider.cast::<Provider<'_>>()};
            // Another client may release a retained texture while this queue
            // owns an in-flight batch. Retire on the same device home before
            // replacing its PPGTT, retaining the proof for its Vulkan fence.
            if provider.memory.rcs_queue.stream_depth() > 0 || provider.memory.rcs_queue.needs_flush() {
                let status = stream_flush_and_drain(provider);
                if status != OK { return Err(status); }
            }
            while provider.memory.rcs_queue.pending_sequence().is_some()
                || provider.memory.rcs_queue.prefix_sequence().is_some(){
                let mut completion=Completion::default();
                let status=render_packet(provider,None,false,&mut completion);
                if status!=OK && !(status==BUSY && completion.sequence!=0){return Err(status);}
            }
            if let Err(status)=provider.exchange_space(&mut self.inactive){
                crate::application_runtime::record(format_args!("Intel address-space switch {} to {} failed status={status}",self.active,id));
                return Err(status);
            }
            self.active = id;
        }
        Ok(self.provider)
    }
}

impl ClientContext {
    /// Attach before either context is published to Mesa. Both clients use
    /// the same device-home dispatcher for selection and the entire operation.
    pub fn attach(&mut self, home: &Home) {
        self.dispatch = home.context();
        self.dispatch_call = Some(aluminos_nvk_dispatch_call_named);
    }

    unsafe fn with_switch(&self, name: &'static core::ffi::CStr, call: impl FnOnce(&mut ClientSwitch) -> i32) -> i32 {
        match self.dispatch_call {
            Some(submit) => unsafe { dispatch_using(submit, self.dispatch, name, |_| call(&mut *self.switch)) },
            None => unsafe { call(&mut *self.switch) },
        }
    }

    pub fn allocated_bytes(&self)->u64 {
        let mut bytes=0;
        unsafe {self.with_switch(c"intel-memory-usage", |switch|{
            let provider=&*switch.provider.cast::<Provider<'_>>();
            bytes=provider.allocated_bytes()+switch.inactive.records.iter().map(|r|r.buffer.len() as u64).sum::<u64>();
            OK
        });}
        bytes
    }

    /// Called on the device home. Display fetch uses GGTT and is independent
    /// of which client's per-process translations are installed on RCS.
    pub unsafe fn scanout_on_home(&self, address: u64) -> Option<(u32, usize, usize)> {
        let switch = unsafe { &*self.switch };
        let record = if switch.active == self.id {
            let provider = unsafe { &*switch.provider.cast::<Provider<'_>>() };
            provider.records.iter().find(|r| r.address == Some(address))?
        } else {
            switch.inactive.records.iter().find(|r| r.address == Some(address))?
        };
        let base = record.scanout.map(|v| v.base as u32)?;
        Some((base, record.buffer.virtual_base(), record.buffer.len()))
    }

    pub unsafe fn with_provider(&self, name: &'static core::ffi::CStr, call: impl FnOnce(*mut c_void) -> i32) -> i32 {
        unsafe {self.with_switch(name, |switch| match switch.select(self.id) {
            Ok(provider) => call(provider),
            Err(status) => status,
        })}
    }
}

pub unsafe extern "C" fn retain_client_buffer(dst:*mut c_void, src:*mut c_void, token:u64, alias:*mut u64)->i32 {
    let (dst,src)=unsafe {(&*dst.cast::<ClientContext>(),&*src.cast::<ClientContext>())};
    if dst.switch!=src.switch || dst.id==src.id || alias.is_null() {return INVALID;}
    unsafe {dst.with_switch(c"intel-import", |switch| {
        let provider=match switch.select(dst.id) {Ok(p)=>&mut *p.cast::<Provider<'_>>(),Err(status)=>return status};
        match provider.import_for_read(&switch.inactive,token) {
            Ok(token)=>{alias.write(token); OK}
            Err(status)=>status,
        }
    })}
}

macro_rules! client_operations {
    ($($name:ident($($arg:ident:$ty:ty),*) => $label:literal),*) => {
        pub mod client {
            use super::*;
            $(unsafe extern "C" fn $name(context:*mut c_void,$($arg:$ty),*) -> i32 {
                let client = unsafe {&*context.cast::<ClientContext>()};
                unsafe {client.with_provider($label, |provider|super::$name(provider,$($arg),*))}
            })*
            unsafe extern "C" fn allocate(context:*mut c_void,bytes:u64,pat:u8,out:*mut Allocation)->i32 {
                let client=unsafe {&*context.cast::<ClientContext>()};
                unsafe {client.with_switch(c"intel-allocate", |s| {
                    let provider=&mut *s.provider.cast::<Provider<'_>>();
                    if provider.lost || !provider.memory.ledger.running() {return LOST;}
                    let records=if s.active==client.id {&mut provider.records} else {&mut s.inactive.records};
                    let Some(out) = out.cast::<core::mem::MaybeUninit<Allocation>>().as_mut() else { return INVALID; };
                    let status = allocate_record(provider.memory,&mut provider.next_token,records,&mut provider.align_2m_fallbacks,bytes,pat,out);
                    if status == OK {
                        add_pat_bytes(&mut provider.pat0_bytes, &mut provider.pat1_bytes, &mut provider.pat3_bytes, pat, bytes);
                    }
                    status
                })}
            }

            unsafe extern "C" fn release(context:*mut c_void,token:u64)->i32 {
                let client=unsafe {&*context.cast::<ClientContext>()};
                unsafe {client.with_switch(c"intel-release", |s| {
                    if s.active==client.id {return super::release(s.provider,token);}
                    let provider = &mut *s.provider.cast::<Provider<'_>>();
                    if provider.lost || !provider.memory.ledger.running() {return LOST;}
                    match release_record(&provider.memory.ledger,3-provider.vm,&mut s.inactive.records,token) {
                        Ok((_, _, pat, bytes, reclaimed)) => {
                            if reclaimed {
                                sub_pat_bytes(&mut provider.pat0_bytes, &mut provider.pat1_bytes, &mut provider.pat3_bytes, pat, bytes);
                            }
                            OK
                        }
                        Err(status) => status,
                    }
                })}
            }

            unsafe extern "C" fn unbind(context:*mut c_void,token:u64,address:u64,bytes:u64)->i32 {
                let client=unsafe {&*context.cast::<ClientContext>()};
                unsafe {client.with_switch(c"intel-unbind", |s| {
                    if s.active==client.id {return super::unbind(s.provider,token,address,bytes);}
                    let provider=&mut *s.provider.cast::<Provider<'_>>();
                    if provider.lost || !provider.memory.ledger.running() {return LOST;}
                    // exchange_space retired this client and invalidated its
                    // translations before exposing its records as inactive.
                    // Mark the parked tree dirty so the next switch rebuilds it
                    // without retaining stale PTEs for this unbound range.
                    match bound_index(&s.inactive.records,token,address,bytes) {
                        Ok(i)=>{
                            if !s.inactive.records[i].unbound(){
                                return provider.fail(HostError::Denied.into());
                            }
                            s.inactive.tree.invalidate();
                            OK
                        },
                        Err(status)=>status,
                    }
                })}
            }
            unsafe extern "C" fn enqueue(context:*mut c_void,address:u64,bytes:u64,seq:u64)->i32 {
                let client=unsafe {&*context.cast::<ClientContext>()};
                unsafe {client.with_provider(c"intel-render-enqueue", |p|execute_engine(p,address,bytes,seq,core::ptr::null_mut(),false,true))}
            }
            // Cross-client retirement is observed on the same serialized device home.
            unsafe extern "C" fn poll(context:*mut c_void,seq:u64,out:*mut Completion)->i32 {
                let client=unsafe{&*context.cast::<ClientContext>()};
                unsafe{super::poll_for(client.dispatch,Some(client),seq,out)}
            }
            unsafe extern "C" fn retire(context:*mut c_void,seq:u64,out:*mut Completion)->i32 {
                let client=unsafe{&*context.cast::<ClientContext>()};
                unsafe{super::retire_for(client.dispatch,Some(client),seq,out)}
            }
            pub const PIPELINED:Operations=Operations{submit_render:Some(enqueue),poll_render:Some(poll),retire_render:Some(retire),..OPERATIONS};
            pub const OPERATIONS: Operations = Operations {
                $($name),*, allocate, release, unbind, submit_render: None, retire_render: None, poll_render: None,
            };
        }
    };
}
client_operations!(
    bind(token:u64,address:u64,bytes:u64,pat:u8) => c"intel-bind",
    zero_range(address:u64,bytes:u64,install:bool) => c"intel-zero-range",
    execute(address:u64,bytes:u64,sequence:u64,out:*mut Completion) => c"intel-execute",
    execute_video(address:u64,bytes:u64,sequence:u64,out:*mut Completion) => c"intel-execute-video"
);

/// Execute the actual callback ABI on hardware before the C runtime is ready.
/// This is provider qualification, not Vulkan instance/device creation.
pub fn qualify(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<(),Error>{
    let mut provider=Provider::new(memory,device,host)?;
    let context=(&mut provider as *mut Provider<'_>).cast::<c_void>();
    let ops=&OPERATIONS;
    macro_rules! check {($stage:expr,$call:expr,$expected:expr)=>{{
        // SAFETY: this synchronous test owns the live provider exclusively;
        // output pointers and CPU backing remain live until explicit release.
        let status=unsafe{$call};
        if status!=$expected{return Err(provider.error.take().unwrap_or(Error::Owner{stage:$stage,status}));}
    }}}
    const BASE:u64=0x8000000000;const BYTES:u64=8<<30;
    let mut target=Allocation::default();let mut batch=Allocation::default();let mut alternate=Allocation::default();
    check!(1,(ops.zero_range)(context,BASE,BYTES,true),OK);
    check!(2,(ops.allocate)(context,4096,3,&mut target),OK);
    check!(3,(ops.allocate)(context,4096,3,&mut batch),OK);
    check!(4,(ops.allocate)(context,4096,3,&mut alternate),OK);
    check!(26,(ops.bind)(context,target.token,BASE+1,4096,3),INVALID);
    check!(27,(ops.bind)(context,target.token,0,4096,3),INVALID);
    check!(28,(ops.bind)(context,target.token,BASE+4096,4096,2),INVALID);
    check!(5,(ops.bind)(context,target.token,BASE+4096,4096,3),OK);
    check!(6,(ops.bind)(context,batch.token,BASE+8192,4096,3),OK);
    check!(7,(ops.bind)(context,alternate.token,BASE+12288,4096,3),OK);
    check!(8,(ops.release)(context,target.token),BUSY);
    check!(9,(ops.zero_range)(context,BASE,BYTES,false),BUSY);
    let store=crate::intel_lrc::store_batch(BASE+4096,0xa11c0001).map_err(Error::Lrc)?;
    let mut words=Vec::new();words.extend_from_slice(&store[..4]);
    // Intel MI_COPY_MEM_MEM (gen80 inherited by gen125): length 5, opcode 46,
    // source/destination PPGTT, a single dword. Read both ends of the 8-GiB
    // reservation into separate nonzero CPU-initialized words.
    for (destination,source) in [(BASE+12288,BASE),(BASE+12292,BASE+BYTES-4)]{
        words.extend_from_slice(&[(46<<23)|3,destination as u32,(destination>>32) as u32,source as u32,(source>>32) as u32]);
    }
    words.push(0x0a<<23);
    // SAFETY: no GPU submission references these freshly allocated buffers.
    unsafe{
        for (index,word) in words.iter().enumerate(){batch.cpu.cast::<u32>().add(index).write(*word);}
        alternate.cpu.cast::<u32>().write(0xdeadbeef);alternate.cpu.cast::<u32>().add(1).write(0xdeadbeef);
    }
    let mut completion=Completion::default();
    check!(29,(ops.execute)(context,BASE+8196,words.len() as u64*4,1,&mut completion),INVALID);
    check!(30,(ops.execute)(context,BASE+8192,8192,1,&mut completion),INVALID);
    check!(10,(ops.execute)(context,BASE+8192,words.len() as u64*4,1,&mut completion),OK);
    // SAFETY: callback validated GPU fence/IRQ and cache retirement.
    let observed=unsafe{[target.cpu.cast::<u32>().read_volatile(),alternate.cpu.cast::<u32>().read_volatile(),alternate.cpu.cast::<u32>().add(1).read_volatile()]};
    if completion.sequence!=1 || completion.irq_identity!=0x80000001 || observed!=[0xa11c0001,0,0]{return Err(Error::Owner{stage:11,status:LOST});}
    check!(12,(ops.unbind)(context,target.token,BASE+4096,4096),OK);
    let copy=[(46<<23)|3,(BASE+12296) as u32,((BASE+12296)>>32) as u32,
        (BASE+4096) as u32,((BASE+4096)>>32) as u32,0x0a<<23];
    // SAFETY: preceding work retired; CPU and GPU accesses do not overlap.
    unsafe{
        for (index,word) in copy.iter().enumerate(){batch.cpu.cast::<u32>().add(index).write(*word);}
        alternate.cpu.cast::<u32>().add(2).write(0xdeadbeef);
    }
    check!(13,(ops.execute)(context,BASE+8192,24,2,&mut completion),OK);
    // SAFETY: the old target remains owned, but no longer has a GPU mapping.
    let old=unsafe{target.cpu.cast::<u32>().read_volatile()};
    let fallback=unsafe{alternate.cpu.cast::<u32>().add(2).read_volatile()};
    if old!=0xa11c0001 || fallback!=0 || completion.sequence!=2{return Err(Error::Owner{stage:14,status:LOST});}
    check!(15,(ops.release)(context,target.token),OK);
    check!(16,(ops.unbind)(context,alternate.token,BASE+12288,4096),OK);
    check!(17,(ops.bind)(context,alternate.token,BASE+4096,4096,3),OK);
    let store=crate::intel_lrc::store_batch(BASE+4096,0xa11c0002).map_err(Error::Lrc)?;
    // SAFETY: no in-flight work; the command allocation is still retained.
    unsafe{for (index,word) in store.iter().enumerate(){batch.cpu.cast::<u32>().add(index).write(*word);}}
    check!(18,(ops.execute)(context,BASE+8192,20,3,&mut completion),OK);
    let replacement=unsafe{alternate.cpu.cast::<u32>().read_volatile()};
    if replacement!=0xa11c0002 || completion.sequence!=3{return Err(Error::Owner{stage:19,status:LOST});}
    // Use identical target and command VAs in a second client; verify both
    // the write destination and the first client's data after restoring it.
    let mut parked = AddressSpace::default();
    provider.exchange_space(&mut parked).map_err(|status|Error::Owner{stage:31,status})?;
    let mut other_target=Allocation::default();
    let mut other_batch=Allocation::default();
    check!(32,(ops.allocate)(context,4096,3,&mut other_target),OK);
    check!(33,(ops.allocate)(context,4096,3,&mut other_batch),OK);
    check!(34,(ops.bind)(context,other_target.token,BASE+4096,4096,3),OK);
    check!(35,(ops.bind)(context,other_batch.token,BASE+8192,4096,3),OK);
    let store=crate::intel_lrc::store_batch(BASE+4096,0xaca00003).map_err(Error::Lrc)?;
    unsafe {core::ptr::copy_nonoverlapping(store.as_ptr(),other_batch.cpu.cast::<u32>(),store.len());}
    check!(36,(ops.execute)(context,BASE+8192,20,1,&mut completion),OK);
    if unsafe {other_target.cpu.cast::<u32>().read_volatile()}!=0xaca00003 ||
       unsafe {alternate.cpu.cast::<u32>().read_volatile()}!=replacement || completion.sequence!=1 {
        return Err(Error::Owner{stage:37,status:LOST});
    }
    // Sample the first client's rendered word through a read-only binding
    // at a different VA in the second client's GPU page table.
    let imported=provider.import_for_read(&parked,alternate.token)
        .map_err(|status|Error::Owner{stage:43,status})?;
    let source=BASE+16384;
    check!(44,(ops.bind)(context,imported,source,4096,3),OK);
    let destination=BASE+4096;
    let copy=[(46<<23)|3,destination as u32,(destination>>32) as u32,
        source as u32,(source>>32) as u32,0x0a<<23];
    unsafe {core::ptr::copy_nonoverlapping(copy.as_ptr(),other_batch.cpu.cast::<u32>(),copy.len());}
    check!(45,(ops.execute)(context,BASE+8192,24,2,&mut completion),OK);
    if unsafe {other_target.cpu.cast::<u32>().read_volatile()}!=replacement {
        return Err(Error::Owner{stage:46,status:LOST});
    }
    check!(47,(ops.unbind)(context,imported,source,4096),OK);
    check!(48,(ops.release)(context,imported),OK);
    // Park this client and release its buffers while the first client owns
    // RCS. Both clients used the same VAs, so check the owner as well as data.
    let mut switch = unsafe {ClientSwitch::new(context)};
    switch.active = 1;
    switch.inactive = parked;
    unsafe {switch.select(0)}.map_err(|status|Error::Owner{stage:42,status})?;
    let clients = switch.contexts();
    // Both spaces issued receipt 2, only the restored space issued 3.
    // The parked client must never inherit the active hardware prefix.
    let mut result=core::mem::MaybeUninit::uninit();
    if validate_wait(&provider,Some((&clients[1],&switch)),3,&mut result)!=Some(INVALID)
        || validate_wait(&provider,Some((&clients[1],&switch)),2,&mut result)!=Some(OK)
        || validate_wait(&provider,Some((&clients[0],&switch)),3,&mut result).is_some() {
        return Err(Error::Owner{stage:52,status:LOST});
    }
    let other = core::ptr::from_ref(&clients[1]).cast_mut().cast();
    let client_ops = &client::OPERATIONS;
    check!(49,(client_ops.release)(other,other_target.token),BUSY);
    check!(50,(client_ops.unbind)(other,other_target.token,BASE+8192,4096),INVALID);
    check!(38,(client_ops.unbind)(other,other_batch.token,BASE+8192,4096),OK);
    check!(39,(client_ops.unbind)(other,other_target.token,BASE+4096,4096),OK);
    check!(40,(client_ops.release)(other,other_batch.token),OK);
    check!(41,(client_ops.release)(other,other_target.token),OK);
    if switch.active != 0 || !switch.inactive.records.is_empty() {
        return Err(Error::Owner{stage:51,status:LOST});
    }
    check!(20,(ops.execute)(context,BASE+8192,20,3,&mut completion),INVALID);
    check!(21,(ops.unbind)(context,alternate.token,BASE+4096,4096),OK);
    check!(22,(ops.unbind)(context,batch.token,BASE+8192,4096),OK);
    check!(23,(ops.release)(context,alternate.token),OK);
    check!(24,(ops.release)(context,batch.token),OK);
    check!(25,(ops.zero_range)(context,BASE,BYTES,false),OK);
    provider.finish()
}

/// Serialize application workers' physical callbacks on the PCI device home.
/// The C dispatcher parks each caller until its stack-owned request completes.
pub struct Home(*mut c_void);
unsafe extern "C" {
    fn aluminos_nvk_dispatch_create(context:*mut c_void)->*mut c_void;
    fn aluminos_nvk_dispatch_call_named(dispatch:*mut c_void,name:*const core::ffi::c_char,invoke:unsafe extern "C" fn(*mut c_void,*mut c_void)->i32,argument:*mut c_void)->i32;
    fn aluminos_nvk_dispatch_destroy(dispatch:*mut c_void);
    fn aluminos_nvk_dispatch_finish()->bool;
}

impl Home {
    pub fn new(provider:&mut Provider<'_>)->Self {
        let dispatch=unsafe{aluminos_nvk_dispatch_create(core::ptr::from_mut(provider).cast())};
        assert!(!dispatch.is_null(),"Intel GPU home dispatcher");
        Self(dispatch)
    }
    pub fn context(&self)->*mut c_void {self.0}
    pub fn finish(self) {
        unsafe{aluminos_nvk_dispatch_destroy(self.0);}
        assert!(unsafe{aluminos_nvk_dispatch_finish()},"Intel GPU home retirement");
    }
}

type DispatchCall = unsafe extern "C" fn(*mut c_void, *const core::ffi::c_char, unsafe extern "C" fn(*mut c_void,*mut c_void)->i32, *mut c_void)->i32;
pub(crate) unsafe fn on_home<F:FnOnce(*mut c_void)->i32>(dispatch:*mut c_void,call:F)->i32 {
    unsafe { on_home_named(dispatch, c"intel-owner", call) }
}

pub(crate) unsafe fn on_home_named<F:FnOnce(*mut c_void)->i32>(dispatch:*mut c_void,name:&'static core::ffi::CStr,call:F)->i32 {
    unsafe { dispatch_using(aluminos_nvk_dispatch_call_named, dispatch, name, call) }
}

unsafe fn dispatch_using<F:FnOnce(*mut c_void)->i32>(submit:DispatchCall,dispatch:*mut c_void,name:&'static core::ffi::CStr,call:F)->i32 {
    unsafe extern "C" fn invoke<F:FnOnce(*mut c_void)->i32>(provider:*mut c_void,arg:*mut c_void)->i32 {
        // The dispatcher invokes exactly once and joins before returning.
        unsafe{(*arg.cast::<Option<F>>()).take().expect("pending device call")(provider)}
    }
    let mut request=Some(call);
    let result=unsafe{submit(dispatch,name.as_ptr(),invoke::<F>,core::ptr::from_mut(&mut request).cast())};
    if result<0 {LOST} else {result}
}

// Mesa holds its owner lock until this callback returns. The submitting
// thread keeps all allocation bindings alive while the device home is free
// to service display flips. An IRQ wake alone never completes the callback.
unsafe extern "C" fn execute_on_home(dispatch:*mut c_void,address:u64,bytes:u64,sequence:u64,out:*mut Completion)->i32 {
    {
        let mut wait=None;
        let status=unsafe {on_home(dispatch,|context|{
            let p=&*context.cast::<Provider<'_>>();
            if let Some(registration)=&p.interrupts {
                let event=registration.interrupt_event();
                let observed=event.snapshot();
                wait=Some((event,observed,p.host.now_ns().saturating_add(crate::intel_rcs::TIMEOUT_NS)));
            }
            let status=execute_engine(context,address,bytes,sequence,out,false,wait.is_some());
            if status==OK && wait.is_some(){(&mut *context.cast::<Provider<'_>>()).boost_wait(status)}else{status}
        })};
        if status!=OK{return status;}
        if let Some((event,observed,deadline))=wait {
            event.wait(observed,deadline);
            return unsafe {on_home(dispatch,|context|render_packet(&mut *context.cast::<Provider<'_>>(),None,false,out))};
        }
        OK
    }
}

unsafe extern "C" fn submit_render(dispatch:*mut c_void,address:u64,bytes:u64,sequence:u64)->i32 {
    unsafe{on_home(dispatch,|p|execute_engine(p,address,bytes,sequence,core::ptr::null_mut(),false,true))}
}
unsafe extern "C" fn poll_render(dispatch:*mut c_void,receipt:u64,out:*mut Completion)->i32 {
    unsafe{poll_for(dispatch,None,receipt,out)}
}
fn validate_wait(p:&Provider<'_>,client:Option<(&ClientContext,&ClientSwitch)>,target:u64,
    out:&mut core::mem::MaybeUninit<Completion>)->Option<i32>{
    if p.lost || !p.memory.ledger.running(){return Some(LOST);}
    let parked=if let Some((c,switch))=client {
        if c.epoch!=p.memory.ledger.epoch || switch.active+1!=p.vm ||
            !core::ptr::eq(switch.provider.cast_const(),core::ptr::from_ref(p).cast()) {
            return Some(INVALID);
        }
        (switch.active!=c.id).then_some(switch.inactive.render_sequence)
    } else {None};
    use crate::intel_rcs::Wait;
    match crate::intel_rcs::client_wait(target,p.render_sequence,parked) {
        Wait::Retired(sequence)=>{
            out.write(Completion{sequence,irq_identity:0x80000001});
            Some(OK)
        }
        Wait::Invalid=>Some(INVALID),
        Wait::Active=>None,
    }
}

unsafe fn poll_for(dispatch:*mut c_void,client:Option<&ClientContext>,receipt:u64,out:*mut Completion)->i32 {
    if receipt==0 || out.is_null(){return INVALID;}
    unsafe {
        if let Some(c)=client && let Some(reader)=FAST.try_read() && let Some(w)=reader.as_ref()
            && w.epoch==c.epoch && w.vm==c.id+1 && w.ptr!=0 && receipt<=w.submitted-w.base {
            use core::sync::atomic::Ordering::Acquire;
            let hw=(*(w.ptr as *const core::sync::atomic::AtomicU64)).load(Acquire);
            // Only the exact latest publication is cached. Earlier and
            // skipped samples go through the full receipt map on the home.
            if hw==w.submitted {
                crate::arch::dma::acquire();
                let power_pending=IDLE_POWER_DEADLINE_NS.load(Acquire)!=0
                    && (!crate::desktop_window::scanout_exclusive()
                        || crate::arch::fast_now_ns().is_some_and(idle_power_due));
                if !power_pending && bridge::gf_fence_fast_poll(w.epoch,RCS,w.fence,w.fence)==2 {
                    out.write(Completion{sequence:hw-w.base,irq_identity:0});
                    return OK;
                }
            } else if hw<w.submitted && hw.saturating_sub(w.base)<receipt {
                let ack=FAST_ACK_EPOCH.load(Acquire);
                if ack!=u64::MAX && hw==FAST_ACK_HW.load(Acquire)
                    && crate::completion_event::service_epoch()==ack
                    && crate::arch::fast_now_ns().is_some_and(|now|now.saturating_sub(FAST_ACK_NS.load(Acquire))<2_000_000)
                    && bridge::gf_fence_wait(w.epoch,RCS,w.fence,0)==1 {
                    return BUSY;
                }
            }
        }
        on_home_named(dispatch,c"intel-render-poll",|context|{
            let p=&mut *context.cast::<Provider<'_>>();
            if let Some(status)=validate_wait(p,client.map(|c|(c,&*c.switch)),receipt,&mut *out.cast()) {return status;}
            match stream_poll_step(p, receipt, false) {
                Ok((retired, empty)) => {
                    if retired >= receipt {
                        out.write(Completion { sequence: retired, irq_identity: if empty { 0x80000001 } else { 0 } });
                        OK
                    } else {
                        if retired > 0 {
                            out.write(Completion { sequence: retired, irq_identity: 0 });
                        }
                        BUSY
                    }
                }
                Err(e) => p.fail(e),
            }
        })
    }
}
unsafe extern "C" fn retire_render(dispatch:*mut c_void,target:u64,out:*mut Completion)->i32 {
    unsafe{retire_for(dispatch,None,target,out)}
}
unsafe fn retire_for(dispatch:*mut c_void,client:Option<&ClientContext>,target:u64,out:*mut Completion)->i32 {
    if target==0 || out.is_null(){return INVALID;}
    let mut overall_deadline: Option<u64> = None;
    loop {
        let mut wait = None;
        let mut done_waiting = false;
        let status = unsafe { on_home_named(dispatch, c"intel-render-retire", |context| {
            let p = &mut *context.cast::<Provider<'_>>();
            if let Some(status)=validate_wait(p,client.map(|c|(c,&*c.switch)),target,&mut *out.cast()) {return status;}
            let now = p.host.now_ns();
            let deadline = *overall_deadline.get_or_insert_with(|| now.saturating_add(crate::intel_rcs::TIMEOUT_NS));
            if let Some(registration) = &p.interrupts {
                if now < deadline {
                    let event = registration.interrupt_event();
                    let observed = event.snapshot();
                    let slice = now.saturating_add(2_000_000_000).min(deadline);
                    wait = Some((event, observed, slice));
                } else {
                    done_waiting = true;
                }
            } else {
                done_waiting = true;
            }
            match stream_poll_step(p, target, false) {
                Ok((retired, empty)) => {
                    if retired >= target {
                        out.write(Completion { sequence: retired, irq_identity: if empty { 0x80000001 } else { 0 } });
                        OK
                    } else if empty {INVALID} else if wait.is_some() {
                        p.boost_wait(BUSY)
                    } else {
                        BUSY
                    }
                }
                Err(e) => p.fail(e),
            }
        }) };
        if status != BUSY { return status; }
        if let Some((event, observed, slice)) = wait {
            DIAG_STAGE.store(4, core::sync::atomic::Ordering::Relaxed);
            event.wait(observed, slice);
            DIAG_STAGE.store(5, core::sync::atomic::Ordering::Relaxed);
            continue;
        }
        if done_waiting { break; }
    }
    unsafe{on_home_named(dispatch,c"intel-render-retire",|context|{
        let p=&mut *context.cast::<Provider<'_>>();
        if let Some(status)=validate_wait(p,client.map(|c|(c,&*c.switch)),target,&mut *out.cast()) {return status;}
        match stream_poll_step(p, target, true) {
            Ok((retired, _)) if retired<target=>INVALID,
            Ok((retired, empty)) => {
                out.write(Completion { sequence: retired, irq_identity: if empty { 0x80000001 } else { 0 } });
                OK
            }
            Err(e) => p.fail(e),
        }
    })}
}

macro_rules! home_operations {
    ($($name:ident($($arg:ident:$ty:ty),*)),*)=>{
        pub mod home {
            use super::*;
            $(unsafe extern "C" fn $name(dispatch:*mut c_void,$($arg:$ty),*)->i32 {
                unsafe{on_home(dispatch,|p|super::$name(p,$($arg),*))}
            })*
            pub const OPERATIONS:Operations=Operations{execute:execute_on_home,submit_render:Some(submit_render),retire_render:Some(retire_render),poll_render:Some(poll_render),$($name),*};
        }
    };
}
home_operations!(
    allocate(bytes:u64,pat:u8,out:*mut Allocation),release(token:u64),
    bind(token:u64,address:u64,bytes:u64,pat:u8),unbind(token:u64,address:u64,bytes:u64),
    zero_range(address:u64,bytes:u64,install:bool),
    execute_video(address:u64,bytes:u64,sequence:u64,out:*mut Completion)
);
