// SPDX-License-Identifier: GPL-2.0
//! R615 DRM semaphore contexts for a coherent, RM-owned GA106 surface.
//! Uses hardware nonstall interrupts, monitored fence thresholds and
//! dma-fence callbacks rather than polling workqueue threads.
use super::*;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use kernel::{
    dma_buf::{
        DriverFence, Fence, FenceCallback, FenceCallbackRegistration, FenceContext, FenceContextOps,
    },
    drm::gem::BaseObject,
    fs::file::{flags, FileDescriptorReservation},
    page::PAGE_SIZE,
    sync::{ArcBorrow, SpinLockIrq},
    time::{
        hrtimer::{
            ArcHrTimerHandle, HrTimer, HrTimerCallback, HrTimerCallbackContext, HrTimerPointer,
            HrTimerRestart, RelativeSoftMode,
        },
        Delta, Instant, Monotonic,
    },
};

type Gem = drm::gem::shmem::Object<super::super::NovaObject>;

const BATCH: usize = 16;
const DEFAULT_TIMEOUT_MS: i64 = 5000;
const MAX_TIMEOUT_MS: i64 = 10000;
const MAX_TIMER_SLICE_MS: i64 = 250;

#[derive(Clone, Copy)]
enum SlotOp {
    Read,
    FetchMax(u64),
    SwapThreshold(u64),
}

fn slot_op(pages: &Pages, offset: usize, op: SlotOp) -> Result<u64> {
    let page = pages.pages().get(offset / PAGE_SIZE).ok_or(EINVAL)?;
    const _: () = assert!(
        rm_event::STRIDE % 8 == 0
            && rm_event::THRESHOLD % 8 == 0
            && rm_event::THRESHOLD + 8 <= rm_event::STRIDE
            && PAGE_SIZE % rm_event::STRIDE == 0
    );
    // SAFETY: semaphore_slot validated this STRIDE-aligned slot and the SG pin
    // covers the full page. Only the atomic u64 value leaves the local map.
    unsafe {
        let ptr = b::kmap_local_page(page.as_ptr());
        let base = ptr.cast::<u8>().add(offset % PAGE_SIZE);
        let value = match op {
            SlotOp::Read => AtomicU64::from_ptr(base.cast()).load(Ordering::Acquire),
            SlotOp::FetchMax(v) => AtomicU64::from_ptr(base.cast()).fetch_max(v, Ordering::AcqRel),
            SlotOp::SwapThreshold(v) => {
                // SeqCst (xchg on x86_64) orders the threshold store before the
                // caller's subsequent load of the semaphore value (Dekker pair).
                AtomicU64::from_ptr(base.add(rm_event::THRESHOLD).cast()).swap(v, Ordering::SeqCst)
            }
        };
        b::kunmap_local(ptr);
        Ok(value)
    }
}

struct Timeline;
impl FenceContextOps for Timeline {
    type FenceDataType = ();
}

// Reused per (surface, slot) for monotonic targets so we never allocate a
// FenceContext or run its blocking `rcu_barrier()` Drop per fence export.
// If a caller requests a smaller target out of order, a fresh FenceContext
// is appended to `Hub.timelines` (still dropped only in process context on
// `Hub` teardown, never in hard IRQ or softirq).
struct TimelineEntry {
    offset: usize,
    last_target: u64,
    context: Pin<KBox<FenceContext<Timeline>>>,
}

struct Pending {
    fence: Option<DriverFence<'static, Timeline>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(f) = self.fence.take() {
            f.signal(Err(ECANCELED));
        }
    }
}

impl Pending {
    fn new(hub: &Hub, offset: usize, target: u64) -> Result<Self> {
        let mut timelines = hub.timelines.lock();
        let ctx_ptr: *const FenceContext<Timeline> = if let Some(entry) = timelines
            .iter_mut()
            .find(|e| e.offset == offset && target >= e.last_target)
        {
            entry.last_target = target;
            core::ptr::from_ref(entry.context.as_ref().get_ref())
        } else {
            let context = KBox::pin_init(
                FenceContext::new(1, c"nova", c"R615", Timeline),
                GFP_KERNEL_ACCOUNT,
            )?;
            let ptr = core::ptr::from_ref(context.as_ref().get_ref());
            timelines.push(
                TimelineEntry {
                    offset,
                    last_target: target,
                    context,
                },
                GFP_KERNEL_ACCOUNT,
            )?;
            ptr
        };
        // SAFETY: the pinned FenceContext stays at `ctx_ptr` inside
        // `hub.timelines` until `Hub` drops, and `Hub::shutdown` signals and
        // drops every `Pending` fence before `timelines` is dropped.
        let context = unsafe { &*ctx_ptr };
        let fence = context.new_fence_allocation(())?.new_fence();
        Ok(Self { fence: Some(fence) })
    }

    fn export(&self) -> Result<ARef<File>> {
        let raw = self.fence.as_ref().ok_or(EINVAL)?.as_fence().as_raw();
        // SAFETY: sync_file_create acquires the fence and transfers one
        // reference for the returned file to its caller.
        unsafe {
            let sync = b::sync_file_create(raw).as_ref().ok_or(ENOMEM)?;
            Ok(ARef::from_raw(
                core::ptr::NonNull::new(sync.file).ok_or(EIO)?.cast(),
            ))
        }
    }

    fn complete(mut self, status: Result) {
        if let Some(f) = self.fence.take() {
            f.signal(status);
        }
    }
}

struct WaitOp {
    pages: Arc<SystemPages>,
    hub: Arc<Hub>,
    offset: usize,
    post: u64,
    gate: rm_event::WaitGate,
}

impl WaitOp {
    fn publish(&self, from_fence_cb: bool) -> bool {
        let _ = slot_op(&self.pages, self.offset, SlotOp::FetchMax(self.post));
        if from_fence_cb {
            // Never signal another dma_fence synchronously while holding an
            // upstream fence's lock. Only schedule a worker if host waiters exist.
            if self.hub.pending_count.load(Ordering::Acquire) != 0 {
                let hub = self.hub.clone();
                let _ = kernel::workqueue::system_dfl().try_spawn(GFP_ATOMIC, move || {
                    hub.poll_surface(false);
                });
            }
        }
        true
    }
}

struct FenceCb {
    op: Arc<WaitOp>,
    done: Arc<AtomicBool>,
}

impl FenceCallback for FenceCb {
    fn on_signal(&mut self) {
        self.done.store(true, Ordering::Release);
        if self.op.gate.mark_fence() {
            self.op.hub.fence_callbacks.fetch_add(1, Ordering::Relaxed);
            self.op.publish(true);
        }
    }
}

enum Waiter {
    Fence {
        offset: usize,
        target: u64,
        deadline: Instant<Monotonic>,
        pending: Pending,
    },
    Pre {
        offset: usize,
        target: u64,
        deadline: Instant<Monotonic>,
        op: Arc<WaitOp>,
    },
}

impl Waiter {
    fn offset(&self) -> usize {
        match self {
            Self::Fence { offset, .. } | Self::Pre { offset, .. } => *offset,
        }
    }

    fn target(&self) -> u64 {
        match self {
            Self::Fence { target, .. } | Self::Pre { target, .. } => *target,
        }
    }

    fn deadline(&self) -> Instant<Monotonic> {
        match self {
            Self::Fence { deadline, .. } | Self::Pre { deadline, .. } => *deadline,
        }
    }
}

type CallbackEntry = (
    Arc<AtomicBool>,
    Pin<KBox<FenceCallbackRegistration<FenceCb>>>,
);

struct HubState {
    waiters: KVec<Waiter>,
    callbacks: KVec<CallbackEntry>,
    shutting_down: bool,
    timer_armed: bool,
}

impl HubState {
    fn update_threshold(&self, pages: &Pages, offset: usize) {
        let threshold = rm_event::min_threshold(
            self.waiters
                .iter()
                .filter(|w| w.offset() == offset)
                .map(Waiter::target),
        );
        let _ = slot_op(pages, offset, SlotOp::SwapThreshold(threshold));
    }
}

#[pin_data]
pub(crate) struct Hub {
    pages: Arc<SystemPages>,
    #[pin]
    inner: SpinLockIrq<HubState>,
    #[pin]
    timer: HrTimer<Self>,
    #[pin]
    timer_handle: Mutex<Option<ArcHrTimerHandle<Self>>>,
    #[pin]
    timelines: Mutex<KVec<TimelineEntry>>,
    pending_count: AtomicUsize,
    callbacks_count: AtomicUsize,
    pub(crate) irq_wakes: AtomicU64,
    pub(crate) timer_wakes: AtomicU64,
    pub(crate) fence_callbacks: AtomicU64,
}

kernel::impl_has_hr_timer! {
    impl HasHrTimer<Self> for Hub {
        mode: RelativeSoftMode<Monotonic>,
        field: self.timer,
    }
}

impl HrTimerCallback for Hub {
    type Pointer<'a> = Arc<Self>;

    fn run(this: ArcBorrow<'_, Self>, mut ctx: HrTimerCallbackContext<'_, Self>) -> HrTimerRestart {
        if let Some(delay) = this.poll_surface(true) {
            ctx.forward_now(delay);
            HrTimerRestart::Restart
        } else {
            HrTimerRestart::NoRestart
        }
    }
}

impl Hub {
    pub(crate) fn new(pages: Arc<SystemPages>) -> Result<Arc<Self>> {
        let waiters = KVec::with_capacity(8, GFP_KERNEL_ACCOUNT)?;
        let callbacks = KVec::with_capacity(8, GFP_KERNEL_ACCOUNT)?;
        Arc::pin_init(
            pin_init!(Self {
                pages,
                inner <- kernel::new_spinlock_irq!(
                    HubState {
                        waiters,
                        callbacks,
                        shutting_down: false,
                        timer_armed: false,
                    },
                    "nova_semsurf_hub"
                ),
                timer <- HrTimer::new(),
                timer_handle <- kernel::new_mutex!(None, "nova_semsurf_timer"),
                timelines <- kernel::new_mutex!(KVec::new(), "nova_semsurf_timelines"),
                pending_count: AtomicUsize::new(0),
                callbacks_count: AtomicUsize::new(0),
                irq_wakes: AtomicU64::new(0),
                timer_wakes: AtomicU64::new(0),
                fence_callbacks: AtomicU64::new(0),
            }),
            GFP_KERNEL_ACCOUNT,
        )
    }

    fn arm_timer(self: &Arc<Self>, ms: i64) {
        let delay = Delta::from_millis(ms.clamp(10, MAX_TIMER_SLICE_MS));
        let mut handle = self.timer_handle.lock();
        {
            let state = self.inner.lock();
            if state.shutting_down || state.waiters.is_empty() || state.timer_armed {
                return;
            }
        }
        // Drop any previous completed handle *before* starting the new timer,
        // without holding `self.inner`; replacing `*handle` directly would
        // evaluate `start()` first and then cancel the new timer on drop.
        drop(handle.take());
        let mut state = self.inner.lock();
        if state.shutting_down || state.waiters.is_empty() || state.timer_armed {
            return;
        }
        state.timer_armed = true;
        drop(state);
        *handle = Some(self.clone().start(delay));
    }

    fn drain_done_callbacks(&self) {
        if self.callbacks_count.load(Ordering::Acquire) == 0 {
            return;
        }
        loop {
            let mut batch: [Option<CallbackEntry>; 8] = [const { None }; 8];
            let mut count = 0;
            {
                let mut state = self.inner.lock();
                let mut i = 0;
                while i < state.callbacks.len() && count < batch.len() {
                    if state.callbacks[i].0.load(Ordering::Acquire) {
                        if let Ok(entry) = state.callbacks.remove(i) {
                            batch[count] = Some(entry);
                            count += 1;
                        }
                    } else {
                        i += 1;
                    }
                }
                self.callbacks_count
                    .store(state.callbacks.len(), Ordering::Release);
            }
            if count == 0 {
                break;
            }
            drop(batch);
        }
    }

    /// Re-check all pending waiters on this surface against GPU memory.
    /// Safe from hard IRQ (`SurfaceWake::post`), hrtimer softirq,
    /// workqueue, and ioctl contexts. Never signals fences while holding locks.
    pub(crate) fn poll_surface(&self, from_timer: bool) -> Option<Delta> {
        if !from_timer && self.pending_count.load(Ordering::Acquire) == 0 {
            return None;
        }
        let mut next_delay = None;
        loop {
            let now = Instant::<Monotonic>::now();
            let mut ready: [Option<Waiter>; BATCH] = [const { None }; BATCH];
            let mut ready_n = 0;
            let mut timed_out: [Option<Waiter>; BATCH] = [const { None }; BATCH];
            let mut timed_n = 0;
            let mut touched: [usize; BATCH] = [0; BATCH];
            let mut touched_n = 0;
            let mut full = false;

            {
                let mut state = self.inner.lock();
                let mut i = 0;
                while i < state.waiters.len() {
                    let offset = state.waiters[i].offset();
                    let target = state.waiters[i].target();
                    let cur = slot_op(&self.pages, offset, SlotOp::Read).unwrap_or(0);
                    if cur >= target {
                        if ready_n == BATCH {
                            full = true;
                            break;
                        }
                        if !touched[..touched_n].contains(&offset) && touched_n < BATCH {
                            touched[touched_n] = offset;
                            touched_n += 1;
                        }
                        if let Ok(w) = state.waiters.remove(i) {
                            ready[ready_n] = Some(w);
                            ready_n += 1;
                        }
                    } else if (state.waiters[i].deadline() - now).as_nanos() <= 0 {
                        if timed_n == BATCH {
                            full = true;
                            break;
                        }
                        if !touched[..touched_n].contains(&offset) && touched_n < BATCH {
                            touched[touched_n] = offset;
                            touched_n += 1;
                        }
                        if let Ok(w) = state.waiters.remove(i) {
                            timed_out[timed_n] = Some(w);
                            timed_n += 1;
                        }
                    } else {
                        i += 1;
                    }
                }
                for &offset in &touched[..touched_n] {
                    state.update_threshold(&self.pages, offset);
                }
                self.pending_count
                    .store(state.waiters.len(), Ordering::Release);
                if from_timer && !full {
                    if state.shutting_down || state.waiters.is_empty() {
                        state.timer_armed = false;
                        next_delay = None;
                    } else {
                        let rem_ms = state
                            .waiters
                            .iter()
                            .map(|w| (w.deadline() - now).as_millis())
                            .min()
                            .unwrap_or(MAX_TIMER_SLICE_MS)
                            .clamp(10, MAX_TIMER_SLICE_MS);
                        next_delay = Some(Delta::from_millis(rem_ms));
                    }
                }
            }

            let mut published = false;
            if ready_n != 0 {
                if from_timer {
                    self.timer_wakes
                        .fetch_add(ready_n as u64, Ordering::Relaxed);
                } else {
                    self.irq_wakes.fetch_add(ready_n as u64, Ordering::Relaxed);
                }
                for waiter in ready[..ready_n].iter_mut().filter_map(Option::take) {
                    match waiter {
                        Waiter::Fence { pending, .. } => pending.complete(Ok(())),
                        Waiter::Pre { op, .. } => {
                            if op.gate.mark_pre() {
                                published |= op.publish(false);
                            }
                        }
                    }
                }
            }
            for waiter in timed_out[..timed_n].iter_mut().filter_map(Option::take) {
                match waiter {
                    Waiter::Fence {
                        offset,
                        target,
                        pending,
                        ..
                    } => {
                        pr_warn!(
                            "GA106 R615 semsurf fence timeout slot={} target={}\n",
                            offset / rm_event::STRIDE,
                            target
                        );
                        pending.complete(Err(ETIMEDOUT));
                    }
                    Waiter::Pre { offset, target, .. } => {
                        pr_warn!(
                            "GA106 R615 semsurf pre-wait timeout slot={} target={}\n",
                            offset / rm_event::STRIDE,
                            target
                        );
                    }
                }
            }
            if !full && !published {
                break;
            }
        }
        next_delay
    }

    /// Synchronously stop the timeout hrtimer and cancel any remaining waiters
    /// and fence callbacks when the backing surface is destroyed.
    pub(crate) fn shutdown(&self) {
        {
            let mut state = self.inner.lock();
            state.shutting_down = true;
            state.timer_armed = false;
        }
        {
            let mut handle = self.timer_handle.lock();
            let old = handle.take();
            drop(handle);
            drop(old);
        }
        loop {
            let mut waiters: [Option<Waiter>; BATCH] = [const { None }; BATCH];
            let mut w_n = 0;
            let mut cbs: [Option<CallbackEntry>; 8] = [const { None }; 8];
            let mut c_n = 0;
            {
                let mut state = self.inner.lock();
                while w_n < BATCH {
                    if let Some(w) = state.waiters.pop() {
                        let off = w.offset();
                        waiters[w_n] = Some(w);
                        w_n += 1;
                        let _ = slot_op(
                            &self.pages,
                            off,
                            SlotOp::SwapThreshold(rm_event::INITIAL_THRESHOLD),
                        );
                    } else {
                        break;
                    }
                }
                while c_n < cbs.len() {
                    if let Some(c) = state.callbacks.pop() {
                        cbs[c_n] = Some(c);
                        c_n += 1;
                    } else {
                        break;
                    }
                }
                self.pending_count
                    .store(state.waiters.len(), Ordering::Release);
                self.callbacks_count
                    .store(state.callbacks.len(), Ordering::Release);
            }
            if w_n == 0 && c_n == 0 {
                break;
            }
            for waiter in waiters[..w_n].iter_mut().filter_map(Option::take) {
                if let Waiter::Fence { pending, .. } = waiter {
                    pending.complete(Err(ECANCELED));
                }
            }
            drop(cbs);
        }
    }
}

pub(crate) struct Semaphore {
    memory: Arc<dyn client::MemoryObject>,
    offset: usize,
    file: u64,
    waits: AtomicU64,
    immediate: AtomicU64,
}

impl Drop for Semaphore {
    fn drop(&mut self) {
        let waits = *self.waits.get_mut();
        let immediate = *self.immediate.get_mut();
        if waits != 0 || immediate != 0 {
            let (irqs, irq_wakes, timer_wakes, cbs) = self.memory.backing().map_or((0, 0, 0, 0), |h| {
                let (iw, tw, fc) = h.hub.as_ref().map_or((0, 0, 0), |hub| {
                    (
                        hub.irq_wakes.load(Ordering::Relaxed),
                        hub.timer_wakes.load(Ordering::Relaxed),
                        hub.fence_callbacks.load(Ordering::Relaxed),
                    )
                });
                (h.notifications.load(Ordering::Relaxed), iw, tw, fc)
            });
            pr_info!(
                "GA106 R615 semaphore file={} slot={} waits={} immediate={} surface_irq={} irq_wakes={} timer_wakes={} fence_cb={}\n",
                self.file,
                self.offset / rm_event::STRIDE,
                waits,
                immediate,
                irqs,
                irq_wakes,
                timer_wakes,
                cbs
            );
        }
    }
}

impl Semaphore {
    fn pages_and_hub(&self) -> Result<(&Arc<SystemPages>, &Arc<Hub>)> {
        let backing = self.memory.backing().ok_or(EINVAL)?;
        let Storage::System(sg) = &backing.storage else {
            return Err(EINVAL);
        };
        let hub = backing.hub.as_ref().ok_or(EINVAL)?;
        Ok((sg, hub))
    }

    fn access(&self, signal: Option<u64>) -> Result<u64> {
        let (sg, _) = self.pages_and_hub()?;
        slot_op(
            sg,
            self.offset,
            match signal {
                None => SlotOp::Read,
                Some(v) => SlotOp::FetchMax(v),
            },
        )
    }
}

pub(super) unsafe extern "C" fn context(
    raw: *mut b::drm_device,
    data: *mut core::ffi::c_void,
    file: *mut b::drm_file,
) -> i32 {
    // SAFETY: DRM holds the open device/file and an exclusive 32-byte
    // kernel buffer for this registered command.
    let (dev, file, id, p) = unsafe {
        (
            NovaDevice::<drm::Ioctl>::from_raw(raw),
            drm::File::from_raw(file),
            (*file).client_id,
            &mut *data.cast::<[u64; 4]>(),
        )
    };
    let result = (|| -> Result {
        let guard = dev.registration_guard().ok_or(ENODEV)?;
        if p[1] == 0 || p[2] != 16 {
            return Err(EINVAL);
        }
        let mut reader = UserSlice::new(UserPtr::from_addr(p[1] as usize), 16).reader();
        let root = reader.read::<u32>()?;
        let surface = reader.read::<u32>()?;
        let size = reader.read::<u64>()?;
        let gpu = chr::adapter(raw)?;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        let (memory, offset) = {
            let reg = gpu.registry.lock();
            reg.files
                .iter()
                .filter(|e| e.control && e.opener.as_raw() == mm)
                .find_map(|e| reg.clients.semaphore_slot(e.key, root, surface, size, p[0]))
                .ok_or(ENOENT)?
        };
        let sem = Semaphore {
            memory,
            offset,
            file: id,
            waits: AtomicU64::new(0),
            immediate: AtomicU64::new(0),
        };
        sem.access(None)?;
        let obj = Gem::new(
            &guard,
            PAGE_SIZE,
            Default::default(),
            (false, None, Some(sem)),
        )?;
        // SAFETY: this new GEM object has no published handle or mappings.
        unsafe { super::import::restrict_gem(&obj) };
        p[3] = u64::from(obj.create_handle(file)?);
        Ok(())
    })();
    pr_info!(
        "GA106 R615 semaphore context index={} size={} result={:?}\n",
        p[0],
        p[2],
        result
    );
    result.map_or_else(|e| e.to_errno(), |_| 0)
}

/// # Safety
/// Caller holds a valid DRM file of this driver through handle lookup.
unsafe fn lookup(file: *mut b::drm_file, handle: u32) -> Result<(ARef<Gem>, ARef<File>)> {
    // SAFETY: called only inside the two DRM callbacks below. The DRM file
    // and its VFS owner are live and pinned until the callback returns.
    let (drm, id, owner) = unsafe {
        (
            drm::File::from_raw(file),
            (*file).client_id,
            ARef::from(File::from_raw_file((*file).filp)),
        )
    };
    let obj = super::super::NovaObject::lookup_handle(drm, handle)?;
    if obj.semaphore.as_ref().is_none_or(|s| s.file != id) {
        return Err(EINVAL);
    }
    Ok((obj, owner))
}

pub(super) unsafe extern "C" fn create(
    _raw: *mut b::drm_device,
    data: *mut core::ffi::c_void,
    file: *mut b::drm_file,
) -> i32 {
    // SAFETY: DRM passes the descriptor's exclusive 24-byte kernel copy.
    let p = unsafe { &mut *data.cast::<[u64; 3]>() };
    let result = (|| -> Result {
        // SAFETY: DRM holds this device's file throughout the ioctl.
        let (obj, _owner) = unsafe { lookup(file, p[0] as u32)? };
        let ms = (p[0] >> 32) as u32;
        let timeout_ms = if ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            i64::from(ms).min(MAX_TIMEOUT_MS)
        };
        let target = p[1];
        let slot = FileDescriptorReservation::get_unused_fd_flags(flags::O_CLOEXEC)?;
        let sem = obj.semaphore.as_ref().ok_or(EINVAL)?;
        let (sg, hub) = sem.pages_and_hub()?;
        hub.drain_done_callbacks();
        let pending = Pending::new(hub, sem.offset, target)?;
        let output = pending.export()?;
        if slot_op(sg, sem.offset, SlotOp::Read)? >= target {
            pending.complete(Ok(()));
        } else {
            sem.waits.fetch_add(1, Ordering::Relaxed);
            let deadline = Instant::<Monotonic>::now() + Delta::from_millis(timeout_ms);
            let waiter = Waiter::Fence {
                offset: sem.offset,
                target,
                deadline,
                pending,
            };
            let mut immediate_done = None;
            let mut need_timer = false;
            let mut oom_waiter = None;
            {
                let mut state = hub.inner.lock();
                if state.shutting_down {
                    immediate_done = Some((waiter, Err(ECANCELED)));
                } else if state.waiters.reserve(1, GFP_ATOMIC).is_err() {
                    oom_waiter = Some(waiter);
                } else {
                    let _ = state.waiters.push(waiter, GFP_ATOMIC);
                    // Publish pending_count before the Dekker read so a
                    // concurrent hard-IRQ poll_surface cannot skip the lock.
                    hub.pending_count
                        .store(state.waiters.len(), Ordering::SeqCst);
                    state.update_threshold(sg, sem.offset);
                    if slot_op(sg, sem.offset, SlotOp::Read)? >= target {
                        let popped = state.waiters.pop();
                        state.update_threshold(sg, sem.offset);
                        hub.pending_count
                            .store(state.waiters.len(), Ordering::Release);
                        if let Some(w) = popped {
                            immediate_done = Some((w, Ok(())));
                        }
                    } else {
                        need_timer = !state.timer_armed;
                    }
                }
            }
            if oom_waiter.is_some() {
                drop(oom_waiter);
                return Err(ENOMEM);
            }
            if let Some((Waiter::Fence { pending, .. }, status)) = immediate_done {
                pending.complete(status);
            } else if need_timer {
                hub.arm_timer(timeout_ms);
            }
        }
        p[2] = slot.reserved_fd() as u64;
        slot.fd_install(output);
        Ok(())
    })();
    result.map_or_else(|e| e.to_errno(), |_| 0)
}

pub(super) unsafe extern "C" fn wait(
    _raw: *mut b::drm_device,
    data: *mut core::ffi::c_void,
    file: *mut b::drm_file,
) -> i32 {
    // SAFETY: DRM passes the descriptor's exclusive 24-byte kernel copy.
    let [ids, pre, post] = unsafe { *data.cast::<[u64; 3]>() };
    let result = (|| -> Result {
        if pre >= post {
            return Err(EINVAL);
        }
        // SAFETY: DRM holds this device's file throughout the ioctl.
        let (obj, _owner) = unsafe { lookup(file, ids as u32)? };
        // SAFETY: sync_file_get_fence returns one owned fence reference.
        // Fence is the transparent Rust wrapper over dma_fence.
        let fence: ARef<Fence> = unsafe {
            let f = b::sync_file_get_fence((ids >> 32) as i32);
            ARef::from_raw(core::ptr::NonNull::new(f).ok_or(EINVAL)?.cast())
        };
        let sem = obj.semaphore.as_ref().ok_or(EINVAL)?;
        let (sg, hub) = sem.pages_and_hub()?;
        hub.drain_done_callbacks();
        let cur = slot_op(sg, sem.offset, SlotOp::Read)?;
        // R615 completes already-signaled sync files without registering callbacks.
        if let Some(value) = rm_event::Surface::ready_post(cur, pre, post, fence.is_signaled()) {
            slot_op(sg, sem.offset, SlotOp::FetchMax(value))?;
            sem.immediate.fetch_add(1, Ordering::Relaxed);
            hub.poll_surface(false);
            return Ok(());
        }

        let op = Arc::new(
            WaitOp {
                pages: sg.clone(),
                hub: hub.clone(),
                offset: sem.offset,
                post,
                gate: rm_event::WaitGate::new(),
            },
            GFP_KERNEL_ACCOUNT,
        )?;

        // Register GPU pre-value wait first (or mark ready immediately).
        if cur >= pre {
            let _ = op.gate.mark_pre();
        } else {
            sem.waits.fetch_add(1, Ordering::Relaxed);
            let deadline = Instant::<Monotonic>::now() + Delta::from_millis(DEFAULT_TIMEOUT_MS);
            let waiter = Waiter::Pre {
                offset: sem.offset,
                target: pre,
                deadline,
                op: op.clone(),
            };
            let mut pre_ready = false;
            let mut need_timer = false;
            let mut fail: Option<(Result, Waiter)> = None;
            {
                let mut state = hub.inner.lock();
                if state.shutting_down {
                    fail = Some((Err(ENODEV), waiter));
                } else if state.waiters.reserve(1, GFP_ATOMIC).is_err() {
                    fail = Some((Err(ENOMEM), waiter));
                } else {
                    let _ = state.waiters.push(waiter, GFP_ATOMIC);
                    hub.pending_count
                        .store(state.waiters.len(), Ordering::SeqCst);
                    state.update_threshold(sg, sem.offset);
                    if slot_op(sg, sem.offset, SlotOp::Read)? >= pre {
                        let _ = state.waiters.pop();
                        state.update_threshold(sg, sem.offset);
                        hub.pending_count
                            .store(state.waiters.len(), Ordering::Release);
                        pre_ready = true;
                    } else {
                        need_timer = !state.timer_armed;
                    }
                }
            }
            if let Some((err, w)) = fail {
                drop(w);
                return err;
            }
            if pre_ready {
                let _ = op.gate.mark_pre();
            } else if need_timer {
                hub.arm_timer(DEFAULT_TIMEOUT_MS);
            }
        }

        // Register dma_fence callback (or complete immediately if already signaled).
        let done = Arc::new(AtomicBool::new(false), GFP_KERNEL_ACCOUNT)?;
        let cb = FenceCb {
            op: op.clone(),
            done: done.clone(),
        };
        match KBox::pin_init(FenceCallbackRegistration::new(&fence, cb), GFP_KERNEL_ACCOUNT) {
            Ok(reg) => {
                let mut dropped = None;
                let mut oom = false;
                {
                    let mut state = hub.inner.lock();
                    if state.shutting_down || done.load(Ordering::Acquire) {
                        dropped = Some(reg);
                    } else if state.callbacks.reserve(1, GFP_ATOMIC).is_err() {
                        dropped = Some(reg);
                        oom = true;
                    } else {
                        let _ = state.callbacks.push((done, reg), GFP_ATOMIC);
                        hub.callbacks_count
                            .store(state.callbacks.len(), Ordering::Release);
                    }
                }
                drop(dropped);
                if oom {
                    return Err(ENOMEM);
                }
            }
            Err(e) if e == ENOENT => {
                if op.gate.mark_fence() {
                    op.publish(false);
                    hub.poll_surface(false);
                }
            }
            Err(e) => return Err(e),
        }
        Ok(())
    })();
    result.map_or_else(|e| e.to_errno(), |_| 0)
}
