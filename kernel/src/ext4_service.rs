#![forbid(unsafe_code)]
//! Fixed-home ext4 service. Device ownership stays here through task shutdown;
//! clients borrow only the channel, never the worker or its mounted session.
use crate::{acpi_host::BootstrapHost, ext4_channel::Channel};
use aluminos_block::BlockDevice;
use aluminos_acpi::host::Host;
use aluminos_ext4::{Error, ProgressState, mailbox::Worker, owner::Owner, service_progress::{Action, ReadyBurst}};
use aluminos_scheduler::{Thread, ThreadId};
use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicU64, Ordering};

static DIAG_EXT4_STAGE: AtomicU64 = AtomicU64::new(0);
static DIAG_EXT4_OPS: AtomicU64 = AtomicU64::new(0);
static DIAG_IO_WAITS: AtomicU64 = AtomicU64::new(0);
static DIAG_IRQ_WAKES: AtomicU64 = AtomicU64::new(0);
static DIAG_SPIN_NS: AtomicU64 = AtomicU64::new(0);
static DIAG_SPIN_HITS: AtomicU64 = AtomicU64::new(0);
static DIAG_YIELDS: AtomicU64 = AtomicU64::new(0);
static DIAG_BUSY_NS: AtomicU64 = AtomicU64::new(0);

/// Bounded hybrid poll before parking on the hardware completion IRQ event.
/// Catches ultra-fast NVMe completions (<10 us) without IRQ/IPI round-trip
/// while avoiding long CPU spins behind slower media I/O.
const HYBRID_SPIN_NS: u64 = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OwnerMetrics {
    pub io_waits: u64,
    pub irq_wakes: u64,
    pub spin_ns: u64,
    pub spin_hits: u64,
    pub yields: u64,
    pub busy_ns: u64,
}

pub(crate) fn diag_ext4() -> (u64, u64) {
    (DIAG_EXT4_STAGE.load(Ordering::Relaxed), DIAG_EXT4_OPS.load(Ordering::Relaxed))
}

pub(crate) fn diag_metrics() -> OwnerMetrics {
    OwnerMetrics {
        io_waits: DIAG_IO_WAITS.load(Ordering::Relaxed),
        irq_wakes: DIAG_IRQ_WAKES.load(Ordering::Relaxed),
        spin_ns: DIAG_SPIN_NS.load(Ordering::Relaxed),
        spin_hits: DIAG_SPIN_HITS.load(Ordering::Relaxed),
        yields: DIAG_YIELDS.load(Ordering::Relaxed),
        busy_ns: DIAG_BUSY_NS.load(Ordering::Relaxed),
    }
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum Phase { Ready, Running, Stopped }

/// Owner-driven asynchronous writeback state machine (no extra kernel threads).
struct WritebackJob {
    plan: crate::file_cache::WritebackPlan,
    file: Option<aluminos_ext4::FileId>,
    disk_size: u64,
    pre_trunc_done: bool,
    run_idx: usize,
    run_off: usize,
    max_end: u64,
    final_trunc_done: bool,
    closing: bool,
    error: Option<aluminos_filesystem::Error>,
    pending: Option<aluminos_ext4::owner::Request>,
}

impl WritebackJob {
    fn new(plan: crate::file_cache::WritebackPlan) -> Self {
        let inode = plan.key.inode;
        Self {
            plan,
            file: None,
            disk_size: 0,
            pre_trunc_done: false,
            run_idx: 0,
            run_off: 0,
            max_end: 0,
            final_trunc_done: false,
            closing: false,
            error: None,
            pending: Some(aluminos_ext4::owner::Request::OpenInode(inode)),
        }
    }

    fn next_request(&mut self, now_ns: u64) -> Option<aluminos_ext4::owner::Request> {
        use aluminos_ext4::owner::Request;
        let file = self.file?;
        let seconds = now_ns / 1_000_000_000;
        let nanos = (now_ns % 1_000_000_000) as u32;
        if self.error.is_none() && !self.pre_trunc_done {
            self.pre_trunc_done = true;
            if let Some(sz) = self.plan.pre_truncate {
                if sz != self.disk_size {
                    self.disk_size = sz;
                    self.max_end = sz;
                    return Some(Request::Truncate { file, size: sz, seconds, nanos });
                }
            }
        }
        if self.error.is_none() && self.run_idx < self.plan.runs.len() {
            let (base, ref buf) = self.plan.runs[self.run_idx];
            let rem = buf.len() - self.run_off;
            let take = rem.min(aluminos_ext4::MAX_WRITE_BYTES);
            let mut chunk = alloc::vec::Vec::new();
            if chunk.try_reserve_exact(take).is_err() {
                self.error = Some(aluminos_filesystem::Error::Io);
            } else {
                chunk.extend_from_slice(&buf[self.run_off..self.run_off + take]);
                let offset = base.saturating_add(self.run_off as u64);
                self.run_off += take;
                if self.run_off >= buf.len() {
                    self.run_idx += 1;
                    self.run_off = 0;
                }
                self.max_end = self.max_end.max(offset.saturating_add(take as u64));
                return Some(Request::Write {
                    file,
                    offset: Some(offset),
                    bytes: chunk,
                    seconds,
                    nanos,
                });
            }
        }
        if self.error.is_none() && !self.final_trunc_done {
            self.final_trunc_done = true;
            if let Some(final_sz) = self.plan.final_size {
                if final_sz > self.max_end {
                    return Some(Request::Truncate { file, size: final_sz, seconds, nanos });
                }
            }
        }
        if !self.closing {
            self.closing = true;
            return Some(Request::Close(file));
        }
        None
    }

    /// Drive submission/reply for this writeback job. Returns `true` when finished.
    fn step<D: BlockDevice>(&mut self, worker: &mut Worker<D>, now_ns: u64) -> bool {
        if let Some(req) = self.pending.take() {
            if let Err((_, returned)) = worker.submit_internal(req) {
                self.pending = Some(returned);
                return false;
            }
        }
        let Some(reply) = worker.take_internal() else {
            return false;
        };
        if self.file.is_none() {
            match reply {
                Ok(aluminos_ext4::SessionEvent::Opened(file, meta)) => {
                    self.file = Some(file);
                    self.disk_size = meta.size;
                    self.max_end = meta.size;
                }
                Err(Error::NotFound) => {
                    // Inode was unlinked before writeback opened it; drop cleanly (W4).
                    crate::file_cache::finish_writeback(self.plan.key, Ok(()));
                    return true;
                }
                _ => {
                    crate::file_cache::finish_writeback(self.plan.key, Err(aluminos_filesystem::Error::Io));
                    return true;
                }
            }
        } else if self.closing {
            let res = match self.error {
                None => Ok(()),
                Some(e) => Err(e),
            };
            crate::file_cache::finish_writeback(self.plan.key, res);
            return true;
        } else if reply.is_err() && self.error.is_none() {
            self.error = Some(aluminos_filesystem::Error::Io);
        }
        if let Some(req) = self.next_request(now_ns) {
            if let Err((_, returned)) = worker.submit_internal(req) {
                self.pending = Some(returned);
            }
            false
        } else {
            let res = match self.error {
                None => Ok(()),
                Some(e) => Err(e),
            };
            crate::file_cache::finish_writeback(self.plan.key, res);
            true
        }
    }
}

/// Retain this owner for the full mount lifetime. It can be stack-owned for a
/// bounded invocation or permanently allocated by the runtime before dispatch.
/// Its borrowing API does not extend lifetimes or permit cross-CPU access.
pub struct Service<'h,D:BlockDevice> {
    channel:Channel<'h>,
    home:ThreadId,
    host:&'h BootstrapHost,
    worker:RefCell<Option<Worker<D>>>,
    phase:Cell<Phase>,
    io_waits:Cell<u64>,
    irq_wakes:Cell<u64>,
    spin_ns:Cell<u64>,
    spin_hits:Cell<u64>,
    yields:Cell<u64>,
    busy_ns:Cell<u64>,
}
impl<'h,D:BlockDevice> Service<'h,D> {
    /// Construction is performed under the caller's allocator mask. A failed
    /// setup returns the original device owner instead of abandoning it.
    pub fn new(host:&'h BootstrapHost,home:ThreadId,owner:Owner<D>)->Result<Self,(Error,Owner<D>)>{
        let channel=match Channel::new(host,home){Ok(channel)=>channel,Err(error)=>return Err((error,owner))};
        let worker=Worker::new(owner).map_err(|owner|(Error::State,owner))?;
        Ok(Self{channel,home,host,worker:RefCell::new(Some(worker)),phase:Cell::new(Phase::Ready),
            io_waits:Cell::new(0),irq_wakes:Cell::new(0),spin_ns:Cell::new(0),
            spin_hits:Cell::new(0),yields:Cell::new(0),busy_ns:Cell::new(0)})
    }
    pub(crate) fn set_completion_event(&mut self,event:alloc::sync::Arc<crate::completion_event::Event>){self.channel.set_completion_event(event);}
    pub(crate) fn metrics(&self)->OwnerMetrics{
        OwnerMetrics {
            io_waits: self.io_waits.get(),
            irq_wakes: self.irq_wakes.get(),
            spin_ns: self.spin_ns.get(),
            spin_hits: self.spin_hits.get(),
            yields: self.yields.get(),
            busy_ns: self.busy_ns.get(),
        }
    }
    pub fn channel(&self)->&Channel<'h>{&self.channel}
    /// Installed only after retained publication. Moving/dropping this owner
    /// while its channel can invoke it is prevented by the borrow lifetime.
    pub(crate) fn enable_local_progress(&'h self) where D:'h {self.channel.set_local_progress(self);}
    pub fn share(&mut self,clients:&'static crate::personality_backend::NativeSchedulerAccess)->Result<(),Error>{
        if self.phase.get()!=Phase::Ready{return Err(Error::State)}
        self.channel.share(clients)
    }
    /// Run on the retained home scheduler without an outer IRQ mask. The caller
    /// asks to stop only after it has stopped publishing new client work. Live
    /// handles, accepted requests and deferred closes still prevent shutdown.
    /// A false predicate runs for the lifetime of a permanent mount.
    pub fn run(&self,thread:&dyn Thread,mut stopping:impl FnMut()->bool)->Result<(),Error>{
        if thread.scheduler_id()!=self.home||self.phase.get()!=Phase::Ready{return Err(Error::State)}
        self.phase.set(Phase::Running);
        let mut blocked_since=None;
        let mut idle_since: Option<u64> = None;
        let mut next_wb_tick: u64 = self.host.now_ns().saturating_add(crate::file_cache::DEFAULT_WRITEBACK_INTERVAL_NS);
        let mut wb_job: Option<WritebackJob> = None;
        let mount_id = self.channel.mount_id();
        let mut burst=ReadyBurst::default();
        loop {
            let observed=self.channel.completion_event().map(|event|event.snapshot());
            // Drive periodic/shutdown file_cache writeback inside the owner task.
            {
                let now = self.host.now_ns();
                let _mask = crate::ext4_channel::Mask::new(self.host);
                let mut wb_borrowed = self.worker.borrow_mut();
                if let Some(worker) = wb_borrowed.as_mut() {
                    if let Some(job) = wb_job.as_mut() {
                        if job.step(worker, now) {
                            wb_job = None;
                        }
                    }
                    if wb_job.is_none() && !worker.failed() && !worker.internal_active() {
                        let force_shutdown = stopping() && self.channel.retirement_status().0 == 0 && self.channel.idle();
                        let tick_due = now >= next_wb_tick;
                        if tick_due {
                            next_wb_tick = now.saturating_add(crate::file_cache::DEFAULT_WRITEBACK_INTERVAL_NS);
                        }
                        if force_shutdown
                            || crate::file_cache::needs_throttle()
                            || (tick_due && crate::file_cache::should_background_writeback(now))
                        {
                            if let Some(plan) = crate::file_cache::take_next_writeback_plan(mount_id, now, force_shutdown) {
                                let mut job = WritebackJob::new(plan);
                                if !job.step(worker, now) {
                                    wb_job = Some(job);
                                }
                            }
                        }
                    }
                }
            }
            // step never switches tasks; no RefCell borrow survives a wait.
            DIAG_EXT4_STAGE.store(1, Ordering::Relaxed);
            let step_start = self.host.now_ns();
            let published=self.channel.step(thread,self.worker.borrow_mut().as_mut().ok_or(Error::State)?);
            let step_elapsed = self.host.now_ns().saturating_sub(step_start);
            self.busy_ns.set(self.busy_ns.get().saturating_add(step_elapsed));
            DIAG_BUSY_NS.fetch_add(step_elapsed, Ordering::Relaxed);
            if published {
                idle_since = None;
                DIAG_EXT4_OPS.fetch_add(1, Ordering::Relaxed);
                // A woken client must get a turn even if more work is ready.
                if burst.after_step(ProgressState::Ready,true)==Action::Yield {
                    blocked_since=None;
                    self.yields.set(self.yields.get().saturating_add(1));
                    DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                    thread.yield_now();continue
                }
            }
            let (background, uncheckpointed) = {
                let worker=self.worker.borrow();
                let worker=worker.as_ref().ok_or(Error::State)?;
                if worker.failed(){return Err(Error::State)}
                (worker.has_background_work() || wb_job.is_some(), worker.has_uncheckpointed_journal())
            };
            if self.channel.idle()&&!background{
                burst.reset();blocked_since=None;
                if stopping()&&self.channel.retirement_status().0==0{
                    // W6: Drain all remaining file_cache dirty inodes before final journal checkpoint.
                    let started_wb = {
                        let _mask = crate::ext4_channel::Mask::new(self.host);
                        if let Some(plan) = crate::file_cache::take_next_writeback_plan(mount_id, self.host.now_ns(), true) {
                            let mut job = WritebackJob::new(plan);
                            let mut wb_borrowed = self.worker.borrow_mut();
                            let worker = wb_borrowed.as_mut().ok_or(Error::State)?;
                            if !job.step(worker, self.host.now_ns()) {
                                wb_job = Some(job);
                            }
                            true
                        } else {
                            false
                        }
                    };
                    if started_wb {
                        idle_since = None;
                        continue;
                    }
                    if uncheckpointed {
                        let started = {
                            let _mask = crate::ext4_channel::Mask::new(self.host);
                            self.worker.borrow_mut().as_mut().ok_or(Error::State)?.begin_checkpoint(true)?
                        };
                        if started {
                            idle_since = None;
                            continue;
                        }
                    }
                    self.channel.seal(thread)?;
                    self.phase.set(Phase::Stopped);return Ok(())
                }
                let now = self.host.now_ns();
                let mut wake_at: Option<u64> = None;
                if crate::file_cache::has_any_dirty() {
                    if now >= next_wb_tick {
                        continue;
                    }
                    wake_at = Some(next_wb_tick);
                }
                if uncheckpointed {
                    let since = *idle_since.get_or_insert(now);
                    let checkpoint_at = since.saturating_add(5_000_000_000);
                    if now >= checkpoint_at {
                        let started = {
                            let _mask = crate::ext4_channel::Mask::new(self.host);
                            self.worker.borrow_mut().as_mut().ok_or(Error::State)?.begin_checkpoint(true)?
                        };
                        idle_since = None;
                        if started {
                            continue;
                        }
                    } else {
                        wake_at = Some(wake_at.map_or(checkpoint_at, |w| w.min(checkpoint_at)));
                    }
                } else {
                    idle_since = None;
                }
                DIAG_EXT4_STAGE.store(0, Ordering::Relaxed);
                self.channel.wait_for_work_until(thread, wake_at, &mut ||stopping()&&self.channel.retirement_status().0==0);
            }else{
                idle_since = None;
                // Without a completion event there is no arming contract.
                // Preserve cooperative polling rather than poisoning a native
                // transport whose notification route was never configured.
                let (Some(event),Some(observed))=(self.channel.completion_event(),observed) else {
                    let spin_start = self.host.now_ns();
                    let spin_until = spin_start.saturating_add(250_000);
                    let mut made_progress = false;
                    while self.host.now_ns() < spin_until {
                        core::hint::spin_loop();
                        if self.channel.step(thread, self.worker.borrow_mut().as_mut().ok_or(Error::State)?) {
                            DIAG_EXT4_OPS.fetch_add(1, Ordering::Relaxed);
                            made_progress = true;
                            break;
                        }
                        let bg = {
                            let worker = self.worker.borrow();
                            let worker = worker.as_ref().ok_or(Error::State)?;
                            if worker.failed() { return Err(Error::State) }
                            worker.has_background_work()
                        };
                        if self.channel.idle() && !bg {
                            made_progress = true;
                            break;
                        }
                    }
                    let spun = self.host.now_ns().saturating_sub(spin_start);
                    self.spin_ns.set(self.spin_ns.get().saturating_add(spun));
                    DIAG_SPIN_NS.fetch_add(spun, Ordering::Relaxed);
                    if made_progress {
                        self.spin_hits.set(self.spin_hits.get().saturating_add(1));
                        DIAG_SPIN_HITS.fetch_add(1, Ordering::Relaxed);
                        if burst.after_step(ProgressState::Ready, true) == Action::Yield {
                            blocked_since = None;
                            self.yields.set(self.yields.get().saturating_add(1));
                            DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                            thread.yield_now();
                        }
                    } else {
                        burst.reset();
                        blocked_since = None;
                        self.yields.set(self.yields.get().saturating_add(1));
                        DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                        thread.yield_now();
                    }
                    continue
                };
                let ready={
                    let _mask=crate::ext4_channel::Mask::new(self.host);
                    self.worker.borrow_mut().as_mut().ok_or(Error::State)?.prepare_progress()
                };
                // A native arming error poisons the transport. Let the next
                // owner poll publish its normal errors to admitted callers;
                // returning here would strand clients on the reply token.
                let progress=match ready{Ok(progress)=>progress,Err(_)=>{
                    burst.reset();blocked_since=None;
                    self.yields.set(self.yields.get().saturating_add(1));
                    DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                    thread.yield_now();continue
                }};
                match burst.after_step(progress,false) {
                    Action::Continue=>{blocked_since=None;continue},
                    Action::Yield=>{
                        blocked_since=None;
                        self.yields.set(self.yields.get().saturating_add(1));
                        DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                        thread.yield_now();continue
                    },
                    Action::Wait=>{},
                }
                // The producer arms/rechecks before parking. Software requests
                // share this event, and queued work is inspected without moving it.
                let deadline=*blocked_since.get_or_insert_with(||self.host.now_ns().saturating_add(5_000_000_000));
                if self.host.now_ns()>=deadline{crate::component_runtime::fatal("ext4 device completion timeout")}
                if !self.channel.queued_work()&&!stopping(){
                    // Bounded <=10 us hybrid poll: catch SLC/RAM-cache hits
                    // before paying a context switch + IRQ/IPI wake cycle.
                    let spin_start = self.host.now_ns();
                    let spin_until = spin_start.saturating_add(HYBRID_SPIN_NS).min(deadline);
                    let mut spin_hit = false;
                    while self.host.now_ns() < spin_until {
                        if event.snapshot() != observed || self.channel.queued_work() || stopping() {
                            break;
                        }
                        core::hint::spin_loop();
                        if self.channel.step(thread, self.worker.borrow_mut().as_mut().ok_or(Error::State)?) {
                            DIAG_EXT4_OPS.fetch_add(1, Ordering::Relaxed);
                            spin_hit = true;
                            break;
                        }
                        let bg = {
                            let worker = self.worker.borrow();
                            let worker = worker.as_ref().ok_or(Error::State)?;
                            if worker.failed() { return Err(Error::State) }
                            worker.has_background_work()
                        };
                        if self.channel.idle() && !bg {
                            spin_hit = true;
                            break;
                        }
                    }
                    let spun = self.host.now_ns().saturating_sub(spin_start);
                    self.spin_ns.set(self.spin_ns.get().saturating_add(spun));
                    DIAG_SPIN_NS.fetch_add(spun, Ordering::Relaxed);
                    if spin_hit {
                        self.spin_hits.set(self.spin_hits.get().saturating_add(1));
                        DIAG_SPIN_HITS.fetch_add(1, Ordering::Relaxed);
                        blocked_since = None;
                        if burst.after_step(ProgressState::Ready, true) == Action::Yield {
                            self.yields.set(self.yields.get().saturating_add(1));
                            DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                            thread.yield_now();
                        }
                        continue;
                    }
                    if self.channel.queued_work() || stopping() {
                        continue;
                    }
                    // Re-snapshot BEFORE re-arming: `channel.step` during the
                    // spin may have consumed an intermediate completion and
                    // issued a follow-up I/O whose IRQ edge we must not miss.
                    let observed = event.snapshot();
                    let ready = {
                        let _mask = crate::ext4_channel::Mask::new(self.host);
                        self.worker.borrow_mut().as_mut().ok_or(Error::State)?.prepare_progress()
                    };
                    if !matches!(ready, Ok(ProgressState::Pending)) || self.channel.queued_work() || stopping() {
                        continue;
                    }
                    DIAG_EXT4_STAGE.store(2, Ordering::Relaxed);
                    self.io_waits.set(self.io_waits.get().saturating_add(1));
                    DIAG_IO_WAITS.fetch_add(1, Ordering::Relaxed);
                    event.wait(observed,deadline);
                    if event.snapshot() != observed {
                        self.irq_wakes.set(self.irq_wakes.get().saturating_add(1));
                        DIAG_IRQ_WAKES.fetch_add(1, Ordering::Relaxed);
                    }
                }else{
                    self.yields.set(self.yields.get().saturating_add(1));
                    DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                    thread.yield_now();
                }
            }
        }
    }
    /// A permanent service allocation may return its device after shutdown;
    /// stale channel references remain sealed. Extraction succeeds only once.
    pub fn take_owner(&self)->Result<Owner<D>,Error>{
        if self.phase.get()!=Phase::Stopped||!self.channel.idle()||self.channel.retirement_status()!=(0,None){return Err(Error::State)}
        let worker=self.worker.borrow_mut().take().ok_or(Error::State)?;
        match worker.into_owner(){Ok(owner)=>Ok(owner),Err(worker)=>{*self.worker.borrow_mut()=Some(worker);Err(Error::State)}}
    }
    /// Call after joining the service task. Borrowed channels/files prevent
    /// moving the service while in use. Incomplete shutdown returns ownership
    /// intact; a failed owner must not be turned into an apparently clean mount.
    pub fn into_owner(self)->Result<Owner<D>,Self>{
        if self.phase.get()!=Phase::Stopped||!self.channel.idle()||self.channel.retirement_status()!=(0,None){return Err(self)}
        let Some(worker)=self.worker.borrow_mut().take()else{return Err(self)};
        match worker.into_owner(){Ok(owner)=>Ok(owner),Err(worker)=>{*self.worker.borrow_mut()=Some(worker);Err(self)}}
    }
}

impl<D:BlockDevice> crate::ext4_channel::LocalProgress for Service<'_,D> {
    fn quiescent(&self,thread:&dyn Thread)->bool {
        if thread.scheduler_id()!=self.home{return false}
        let _mask=crate::ext4_channel::Mask::new(self.host);
        if self.phase.get()!=Phase::Running{return false}
        let Ok(borrowed)=self.worker.try_borrow() else{return false};
        let Some(worker)=borrowed.as_ref() else{return false};
        self.channel.idle()&&worker.quiescent()
    }
    fn ready_step(&self,thread:&dyn Thread)->bool {
        if thread.scheduler_id()!=self.home{return false}
        let _mask=crate::ext4_channel::Mask::new(self.host);
        if self.phase.get()!=Phase::Running{return false}
        let Ok(mut borrowed)=self.worker.try_borrow_mut() else{return false};
        let Some(worker)=borrowed.as_mut() else{return false};
        if worker.failed(){return false}
        self.channel.ready_step(thread,worker)
    }
}
