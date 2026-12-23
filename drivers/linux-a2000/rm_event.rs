// SPDX-License-Identifier: GPL-2.0
//! GA106 semaphore surfaces and Linux OS events. R615 cl00da.h, ctrl00da.h, cl2080_notification.h,
//! mem_mgr_ctrl.c, sem_surf.c, cl00fe.h, mem_mapper.c and g_mem_mgr_nvoc.c.
//! Sources: cl0005.h, nvos.h, osapi.c, os.c and kernel-open/nvidia/nv.c.
#![forbid(unsafe_code)]

use core::sync::atomic::{AtomicU8, Ordering};
#[cfg(not(test))]
use kernel::{
    fs::File,
    prelude::KBox,
    sync::{
        poll::{PollCondVarBox, PollTable},
        Arc, SpinLockIrq,
    },
};
#[cfg(test)]
use std::sync::{Arc, Mutex};

pub(crate) const ALLOC_OS_EVENT: u8 = 0xce;
pub(crate) const FREE_OS_EVENT: u8 = 0xcf;
pub(crate) const GET_EVENT_DATA: u8 = 0x52;
pub(crate) const EVENT: u32 = 5;
pub(crate) const EVENT_OS: u32 = 0x79;
pub(crate) const SET_NOTIFICATION: u32 = 0x20800301;
pub(crate) const TRIGGER_FIFO: u32 = 0x20800308;
pub(crate) const FIFO_EVENT_MTHD: u32 = 35;
const DISABLE: u8 = 0;
const SINGLE: u8 = 1;
const REPEAT: u8 = 2;
// Engine nonstall subscriptions operate immediately. The first explicit
// SET_NOTIFICATION can replace this default without a prior DISABLE.
const IMPLICIT: u8 = 3;

pub(crate) const BIND: u32 = 0xda0002;
pub(crate) const UNBIND: u32 = 0xda0006;
pub(crate) const MAX_INDICES: usize = 8;
pub(crate) const STRIDE: usize = 32;
pub(crate) const THRESHOLD: usize = 16;
pub(crate) const INITIAL_THRESHOLD: u64 = u64::MAX;

const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const NOT_SUPPORTED: u32 = 0x56;

fn nonstall_source(index: u32) -> bool {
    // GR0, NVDEC0, CE0..3, FIFO_EVENT_MTHD, NVENC0, OFA0. The backend checks
    // that the selected source can actually deliver interrupts.
    matches!(index, 12 | 14 | 23..=26 | FIFO_EVENT_MTHD | 38 | 153)
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Set(u32, u8),
    Trigger(u32),
}

impl Action {
    pub(crate) fn parse(cmd: u32, p: &[u8]) -> Result<Self, u32> {
        match cmd {
            SET_NOTIFICATION if p.len() == 20 => {
                let index = word(p, 0);
                let action = word(p, 4);
                if index >= 202 || action > u32::from(REPEAT) {
                    return Err(INVALID_ARGUMENT);
                }
                // R615 initial-state notifications are source specific.
                // No such state exists on the host's nonstall interrupt.
                if !nonstall_source(index) || p[8] != 0 {
                    return Err(NOT_SUPPORTED);
                }
                Ok(Self::Set(index, action as u8))
            }
            TRIGGER_FIFO if p.len() == 4 => Ok(Self::Trigger(word(p, 0))),
            TRIGGER_FIFO | SET_NOTIFICATION => Err(INVALID_PARAM_STRUCT),
            _ => Err(NOT_SUPPORTED),
        }
    }
}

fn word(data: &[u8], at: usize) -> u32 {
    let mut bytes = [0; 4];
    bytes.copy_from_slice(&data[at..at + 4]);
    u32::from_le_bytes(bytes)
}

// R615 Linux osapi.c, os.c and kernel-open/nvidia/nv.c. Bound memory per
// open file and do not allocate in the interrupt path. Full queues reject
// new posts without overwriting prior notifications.
const SLOTS: usize = 32;
const NO_RESOURCES: u32 = 0x1a;
const NO_EVENT: u32 = 0x59; // NV_ERR_OPERATING_SYSTEM from get_os_event_data

#[derive(Default)]
struct Pending {
    generation: u64,
    active: bool,
    dataless: bool,
    first: usize,
    len: usize,
    records: [[u8; 16]; SLOTS],
}

pub(crate) struct Queue {
    #[cfg(not(test))]
    wait: PollCondVarBox,
    #[cfg(not(test))]
    state: core::pin::Pin<KBox<SpinLockIrq<Pending>>>,
    #[cfg(test)]
    state: Mutex<Pending>,
}

impl Queue {
    pub(crate) fn new() -> Result<Arc<Self>, u32> {
        #[cfg(test)]
        return Ok(Arc::new(Self {
            state: Mutex::new(Pending::default()),
        }));
        #[cfg(not(test))]
        {
            use kernel::prelude::*;
            let state = KBox::pin_init(
                kernel::new_spinlock_irq!(Pending::default(), "nova_rm_events"),
                GFP_KERNEL_ACCOUNT,
            )
            .map_err(|_| NO_RESOURCES)?;
            let wait = PollCondVarBox::new(c"nova_rm_event_wait", kernel::static_lock_class!())
                .map_err(|_| NO_RESOURCES)?;
            Arc::new(Self { wait, state }, GFP_KERNEL_ACCOUNT).map_err(|_| NO_RESOURCES)
        }
    }

    fn lock(&self) -> impl core::ops::DerefMut<Target = Pending> + '_ {
        #[cfg(test)]
        return self.state.lock().unwrap();
        #[cfg(not(test))]
        self.state.lock()
    }

    fn mask(&self) -> u32 {
        let mut p = self.lock();
        let ready = p.dataless || p.len != 0;
        p.dataless = false;
        if ready {
            3
        } else {
            0
        } // POLLIN | POLLPRI
    }

    #[cfg(not(test))]
    pub(crate) fn poll(&self, file: &File, table: &PollTable<'_>) -> u32 {
        table.register_wait(file, &self.wait);
        self.mask()
    }

    /// NVOS41. Return a fully initialized NvUnixEvent for uaccess only
    /// after releasing the queue lock. Empty queues have an RM status.
    pub(crate) fn get_event(&self, data: &mut [u8]) -> Result<Option<(u64, [u8; 16])>, u32> {
        if data.len() != 16 {
            return Err(INVALID_PARAM_STRUCT);
        }
        let ptr = u64::from_le_bytes(data[..8].try_into().unwrap());
        data[8..].fill(0);
        if ptr == 0 || ptr.checked_add(16).is_none() {
            data[12..].copy_from_slice(&0x3du32.to_le_bytes());
            return Ok(None);
        }
        let mut p = self.lock();
        if p.len == 0 {
            data[12..].copy_from_slice(&NO_EVENT.to_le_bytes());
            return Ok(None);
        }
        let result = p.records[p.first];
        p.first = (p.first + 1) % SLOTS;
        p.len -= 1;
        data[8] = u8::from(p.len != 0);
        Ok(Some((ptr, result)))
    }
}

/// One NV_ESC_ALLOC_OS_EVENT lease. On fd reuse a pending producer from
/// the old lease must never post to the replacement, even on the same file.
pub(crate) struct Endpoint {
    queue: Arc<Queue>,
    generation: u64,
}

/// NV0005_ALLOC_PARAMETERS. An OS fd is the only supported data value.
/// Never accept the kernel-callback, cross-client or client-RM variants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Event {
    pub(crate) fd: u32,
    pub(crate) index: u32,
    pub(crate) nonstall: bool,
    dataless: bool,
}

impl Event {
    // R615 CUDA registers four object events on AMPERE_COMPUTE_B.
    // These are GSP POST_EVENT notifications, not GR0 nonstall IRQs.
    pub(crate) fn compute(&self) -> bool {
        !self.nonstall && matches!(self.index, 1..=4)
    }

    pub(crate) fn parse(class: u32, root: u32, parent: u32, p: &[u8]) -> Result<Self, u32> {
        if p.len() != 24 {
            return Err(INVALID_PARAM_STRUCT);
        }
        let notify = word(p, 12);
        let fd = word(p, 16);
        if (word(p, 0) != 0 && word(p, 0) != root)
            || (word(p, 4) != 0 && word(p, 4) != parent)
            || word(p, 20) != 0
            || fd > i32::MAX as u32
        {
            return Err(INVALID_ARGUMENT);
        }
        if !matches!(
            (class, word(p, 8)),
            (EVENT, EVENT_OS) | (EVENT_OS, 0 | EVENT_OS)
        ) {
            return Err(NOT_SUPPORTED);
        }
        const SUBDEVICE: u32 = 0x20000000;
        const WITHOUT_DATA: u32 = 0x10000000;
        const NONSTALL: u32 = 0x08000000;
        if notify & !(SUBDEVICE | WITHOUT_DATA | NONSTALL | 0xffff) != 0
            || (notify & NONSTALL != 0 && !nonstall_source(notify & 0xffff))
        {
            return Err(NOT_SUPPORTED);
        }
        Ok(Self {
            fd,
            index: notify & 0xffff,
            nonstall: notify & NONSTALL != 0,
            dataless: notify & WITHOUT_DATA != 0,
        })
    }
}

impl Endpoint {
    pub(crate) fn new(queue: &Arc<Queue>) -> Result<Self, u32> {
        let mut p = queue.lock();
        if p.active {
            return Err(NO_RESOURCES);
        }
        p.generation = p.generation.checked_add(1).ok_or(NO_RESOURCES)?;
        p.active = true;
        Ok(Self {
            queue: queue.clone(),
            generation: p.generation,
        })
    }

    pub(crate) fn signal(&self, event: u32, args: Event) -> Signal {
        Signal {
            queue: self.queue.clone(),
            generation: self.generation,
            event,
            index: args.index,
            dataless: args.dataless,
            action: None,
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let mut state = self.queue.lock();
        state.active = false;
        state.dataless = false;
        state.len = 0;
        state.first = 0;
    }
}

/// Passed to a real notifier. Subscription teardown must stop the
/// event producer and synchronize any in-flight use of this capability.
#[derive(Clone)]
pub(crate) struct Signal {
    queue: Arc<Queue>,
    generation: u64,
    event: u32,
    index: u32,
    dataless: bool,
    action: Option<Arc<AtomicU8>>,
}
impl Signal {
    /// Keep a second capability for local control. No object lookup is
    /// needed from the threaded IRQ or from an asynchronous GSP delivery.
    pub(crate) fn nonstall(&mut self, inherit: Option<&Self>) -> Result<Self, u32> {
        let initial = inherit
            .and_then(|s| s.action.as_ref())
            .map_or(IMPLICIT, |a| a.load(Ordering::Acquire));
        #[cfg(test)]
        let action = Arc::new(AtomicU8::new(initial));
        #[cfg(not(test))]
        let action = Arc::new(AtomicU8::new(initial), kernel::prelude::GFP_KERNEL_ACCOUNT)
            .map_err(|_| NO_RESOURCES)?;
        self.action = Some(action);
        Ok(self.clone())
    }

    pub(crate) fn matches(&self, index: u32) -> bool {
        if self.index != index || self.action.is_none() {
            return false;
        }
        let p = self.queue.lock();
        p.active && p.generation == self.generation
    }

    pub(crate) fn armed(&self) -> bool {
        self.action
            .as_ref()
            .is_some_and(|a| matches!(a.load(Ordering::Acquire), SINGLE | REPEAT))
    }

    pub(crate) fn set_action(&self, action: u8) {
        if let Some(a) = &self.action {
            // Serialize with the one-shot transition and queue insertion.
            let _guard = self.queue.lock();
            a.store(action, Ordering::Release);
        }
    }

    pub(crate) fn post(&self, info32: u32, info16: u16) -> bool {
        if let Some(action) = &self.action {
            if action.load(Ordering::Acquire) == DISABLE {
                return false;
            }
        }
        let mut p = self.queue.lock();
        if !p.active || p.generation != self.generation {
            return false;
        }
        if let Some(action) = &self.action {
            if action.load(Ordering::Acquire) == DISABLE {
                return false;
            }
        }
        let mut wake = true;
        if self.dataless {
            if p.dataless {
                wake = false;
            } else {
                p.dataless = true;
            }
        } else {
            if p.len == SLOTS {
                return false;
            }
            let slot = (p.first + p.len) % SLOTS;
            let record = &mut p.records[slot];
            record[..4].copy_from_slice(&self.event.to_le_bytes());
            record[4..8].copy_from_slice(&self.index.to_le_bytes());
            record[8..12].copy_from_slice(&info32.to_le_bytes());
            record[12..14].copy_from_slice(&info16.to_le_bytes());
            p.len += 1;
        }
        if let Some(action) = &self.action {
            if action.load(Ordering::Relaxed) == SINGLE {
                action.store(DISABLE, Ordering::Release);
            }
        }
        drop(p);
        #[cfg(not(test))]
        if wake {
            self.queue.wait.notify_all();
        }
        true
    }
}

/// A live driver event registration. Dropping its final Arc
/// must unregister it and synchronize outstanding callbacks. Never
/// re-enter the client registry during teardown.
pub(crate) trait Subscription: Send + Sync {}

/// NV_MEMORY_MAPPER_ALLOCATION_PARAMS. The last member has native
/// 8-byte alignment. Bytes 12..16 are compiler padding, not flags.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Mapper {
    pub(crate) surface: u32,
    pub(crate) capacity: usize,
    pub(crate) notification: u32,
    pub(crate) offset: u64,
}

impl Mapper {
    pub(crate) const BYTES: u32 = 24;
    pub(crate) const STATUS_BYTES: u64 = 4;

    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() != Self::BYTES as usize {
            return Err(INVALID_PARAM_STRUCT);
        }
        let surface = word(data, 0);
        let capacity = word(data, 4) as usize;
        let notification = word(data, 8);
        let offset = u64::from(word(data, 16)) | (u64::from(word(data, 20)) << 32);
        if surface == 0 || notification == 0 || capacity == 0 || offset & 3 != 0 {
            return Err(INVALID_ARGUMENT);
        }
        // Local per-object budget for charged, nonpageable queue storage.
        // One NV00FE_CTRL_OPERATION occupies 56 bytes, 4096 per submit.
        if capacity > 16 * 4096 {
            return Err(NO_RESOURCES);
        }
        Ok(Self {
            surface,
            capacity,
            notification,
            offset,
        })
    }

    pub(crate) fn fits(&self, size: u64) -> bool {
        self.offset
            .checked_add(Self::STATUS_BYTES)
            .is_some_and(|end| end <= size)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Surface {
    pub(crate) semaphore: u32,
    pub(crate) max_submitted: u32,
}

impl Surface {
    /// An imported sync file and the previous GPU release are independent.
    /// Only publish the next value inline when both have already retired.
    pub(crate) fn ready_post(slot: u64, pre: u64, post: u64, signaled: bool) -> Option<u64> {
        (signaled && pre < post && slot >= pre).then_some(post)
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() != 16 {
            return Err(INVALID_PARAM_STRUCT);
        }
        if word(data, 0) == 0 || data[8..].iter().any(|&v| v != 0) {
            return Err(INVALID_ARGUMENT);
        }
        Ok(Self {
            semaphore: word(data, 0),
            max_submitted: word(data, 4),
        })
    }
}

/// Lock-free two-input gate for `SEMSURF_WAIT_FENCE`: publishes `post`
/// exactly once when both the GPU pre-value and the imported dma-fence
/// have retired, regardless of completion order or concurrent CPUs.
pub(crate) struct WaitGate(AtomicU8);

impl WaitGate {
    const PRE: u8 = 1;
    const FENCE: u8 = 2;
    const BOTH: u8 = Self::PRE | Self::FENCE;
    const DONE: u8 = 4;

    pub(crate) const fn new() -> Self {
        Self(AtomicU8::new(0))
    }

    fn mark(&self, bit: u8) -> bool {
        let mut cur = self.0.load(Ordering::Acquire);
        loop {
            if cur & Self::DONE != 0 {
                return false;
            }
            let combined = cur | bit;
            let next = if combined == Self::BOTH {
                Self::BOTH | Self::DONE
            } else {
                combined
            };
            match self
                .0
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return next & Self::DONE != 0,
                Err(observed) => cur = observed,
            }
        }
    }

    pub(crate) fn mark_pre(&self) -> bool {
        self.mark(Self::PRE)
    }

    pub(crate) fn mark_fence(&self) -> bool {
        self.mark(Self::FENCE)
    }
}

/// Minimum pending target for a semaphore slot, or `INITIAL_THRESHOLD` when
/// no host waiters remain on that offset (matches R615 `sem_surf.c`).
pub(crate) fn min_threshold(targets: impl IntoIterator<Item = u64>) -> u64 {
    targets.into_iter().min().unwrap_or(INITIAL_THRESHOLD)
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Control {
    pub(crate) channel: u32,
    indices: [u32; MAX_INDICES],
    count: usize,
}

impl Control {
    pub(crate) fn parse(cmd: u32, data: &[u8]) -> Result<Self, u32> {
        if !matches!(cmd, BIND | UNBIND) {
            return Err(NOT_SUPPORTED);
        }
        if data.len() != 40 {
            return Err(INVALID_PARAM_STRUCT);
        }
        let count = word(data, 4) as usize;
        if count > MAX_INDICES {
            return Err(INVALID_ARGUMENT);
        }
        let mut indices = [0; MAX_INDICES];
        // UNBIND looks up the original channel and its saved notifier
        // list. A replacement list from the caller is never authoritative.
        if cmd == BIND {
            for (i, index) in indices[..count].iter_mut().enumerate() {
                let value = word(data, 8 + i * 4);
                if !nonstall_source(value) {
                    return Err(NOT_SUPPORTED);
                }
                *index = value;
            }
        }
        Ok(Self {
            channel: word(data, 0),
            indices,
            count,
        })
    }

    pub(crate) fn indices(&self) -> &[u32] {
        &self.indices[..self.count]
    }
}

/// NvKmsVblankSemControlDataOneHead. Request counters belong to the
/// client, while elapsed blanking intervals come only from the GPU.
#[derive(Default)]
pub(crate) struct Vblank {
    last: Option<u32>,
    count: u64,
    request: u32,
    released: u64,
}

/// NVC37E_GET_LINE[15] denotes blanking. Its low bits are then
/// unspecified. Count one transition back into active scan, or a
/// decreasing active line if the short blank fell between samples.
pub(crate) fn vblank_crossed(previous: Option<u16>, line: u16) -> bool {
    line & 0x8000 == 0 && previous.is_some_and(|prev| prev > line)
}

#[test]
fn raster_wrap_does_not_count_blank_lines_as_frames() {
    let mut last = None;
    let mut crossings = Vec::new();
    for line in [50, 900, 0x8abc, 0x8123, 0x8000, 291, 911, 1241, 25, 25] {
        if vblank_crossed(last, line) {
            crossings.push(line);
        }
        last = Some(line);
    }
    assert_eq!(crossings, [291, 25]);
}

impl Vblank {
    pub(crate) fn update(&mut self, raw: u32, request: u32, flags: u32) -> Option<(u64, bool)> {
        let delta = self.last.map_or(1, |old| raw.wrapping_sub(old));
        if delta == 0 || delta > i32::MAX as u32 {
            return None;
        }
        self.last = Some(raw);
        self.count += u64::from(delta);
        if self.request == request {
            return Some((self.count, false));
        }
        if self.count - self.released < u64::from(flags & 0xffff) {
            return None;
        }
        self.released = self.count;
        self.request = request;
        Some((self.count, true))
    }
}

#[test]
fn vblank_respects_interval_wrap_and_request_identity() {
    let mut v = Vblank::default();
    assert_eq!(v.update(u32::MAX - 1, 0, 0), Some((1, false)));
    assert_eq!(v.update(u32::MAX, 1, 1), Some((2, true)));
    assert_eq!(v.update(u32::MAX, 2, 0), None);
    assert_eq!(v.update(0, 2, 0x10002), None);
    assert_eq!(v.update(1, 2, 0x10002), Some((4, true)));
    assert_eq!(v.update(0, 3, 0), None);
    assert_eq!(v.update(3, 2, 0), Some((6, false)));
}

#[cfg(test)]
mod tests {
    #[test]
    fn sync_file_needs_both_releases_and_increasing_values() {
        use super::Surface;
        let pre = u64::from(u32::MAX) + 1;
        assert_eq!(Surface::ready_post(pre, pre, pre + 1, false), None);
        assert_eq!(Surface::ready_post(pre - 1, pre, pre + 1, true), None);
        assert_eq!(Surface::ready_post(pre, pre, pre, true), None);
        assert_eq!(Surface::ready_post(pre, pre, pre + 1, true), Some(pre + 1));
        assert_eq!(Surface::ready_post(pre + 2, pre, pre + 1, true), Some(pre + 1));
    }

    #[test]
    fn wait_gate_fires_once_in_either_order_and_min_threshold_matches_r615() {
        use super::{min_threshold, WaitGate, INITIAL_THRESHOLD};
        let a = WaitGate::new();
        assert!(!a.mark_pre());
        assert!(!a.mark_pre());
        assert!(a.mark_fence());
        assert!(!a.mark_fence());
        assert!(!a.mark_pre());

        let b = WaitGate::new();
        assert!(!b.mark_fence());
        assert!(b.mark_pre());
        assert!(!b.mark_pre());
        assert!(!b.mark_fence());

        assert_eq!(min_threshold([]), INITIAL_THRESHOLD);
        assert_eq!(min_threshold([42, 7, 19]), 7);
        assert_eq!(min_threshold([u64::MAX, 1]), 1);
    }

    use super::*;

    #[test]
    fn notification_commands_check_the_whole_wire_contract() {
        let mut p = [0; 20];
        p[0] = 35;
        p[4] = 2;
        assert_eq!(Action::parse(SET_NOTIFICATION, &p), Ok(Action::Set(35, 2)));
        assert_eq!(
            Action::parse(SET_NOTIFICATION, &p[..8]),
            Err(INVALID_PARAM_STRUCT)
        );
        assert_eq!(Action::parse(TRIGGER_FIFO, &p), Err(INVALID_PARAM_STRUCT));
        assert_eq!(
            Action::parse(TRIGGER_FIFO, &p[..4]),
            Ok(Action::Trigger(35))
        );
        p[8] = 1;
        assert_eq!(Action::parse(SET_NOTIFICATION, &p), Err(NOT_SUPPORTED));
        p[8] = 0;
        p[4] = 3;
        assert_eq!(Action::parse(SET_NOTIFICATION, &p), Err(INVALID_ARGUMENT));
    }

    #[test]
    fn mapper_checks_aligned_u64_status_window_and_charged_capacity() {
        let mut p = [0; 24];
        p[0] = 0x1e;
        p[4..8].copy_from_slice(&4096u32.to_le_bytes());
        p[8] = 0x1c;
        p[12..16].fill(0xff);
        p[16..].copy_from_slice(&0x1_0000_0ffcu64.to_le_bytes());
        let args = Mapper::parse(&p).unwrap();
        assert_eq!(
            (args.surface, args.notification, args.capacity),
            (0x1e, 0x1c, 4096)
        );
        assert!(args.fits(0x1_0000_1000));
        assert!(!args.fits(0x1000));
        assert!(!args.fits(0x1_0000_0fff));
        assert_eq!(Mapper::parse(&p[..23]), Err(INVALID_PARAM_STRUCT));
        for i in [0, 4, 8] {
            let mut bad = p;
            bad[i..i + 4].fill(0);
            assert_eq!(Mapper::parse(&bad), Err(INVALID_ARGUMENT));
        }
        p[16..].copy_from_slice(&(u64::MAX - 3).to_le_bytes());
        assert!(!Mapper::parse(&p).unwrap().fits(u64::MAX));
        p[16] = 3;
        assert_eq!(Mapper::parse(&p), Err(INVALID_ARGUMENT));
        p[16] = 0;
        p[4..8].fill(0xff);
        assert_eq!(Mapper::parse(&p), Err(NO_RESOURCES));
    }

    #[test]
    fn only_os_fd_with_local_source_and_safe_flags() {
        let mut p = [0; 24];
        p[8] = EVENT_OS as u8;
        p[12] = 9;
        p[16] = 17;
        assert_eq!(Event::parse(EVENT, 11, 2, &p).unwrap().fd, 17);
        assert_eq!(
            Event::parse(EVENT_OS, 11, 2, &p[..23]),
            Err(INVALID_PARAM_STRUCT)
        );
        for (off, value) in [
            (0, 12),
            (4, 3),
            (8, 0x78),
            (8, 0x7e),
            (15, 0x04),
            (15, 0x80),
            (14, 1),
            (20, 1),
            (19, 0x80),
        ] {
            let mut bad = p;
            bad[off] = value;
            assert!(Event::parse(EVENT_OS, 11, 2, &bad).is_err());
        }
        p[8] = 0;
        assert!(Event::parse(EVENT, 11, 2, &p).is_err());
        p[0] = 11;
        p[4] = 2;
        p[15] = 0x38;
        assert_eq!(Event::parse(EVENT_OS, 11, 2, &p), Err(NOT_SUPPORTED));
        p[12] = 26;
        let event = Event::parse(EVENT_OS, 11, 2, &p).unwrap();
        assert!(event.dataless && event.nonstall);
        assert_eq!(event.index, 26);
    }

    #[test]
    fn cuda_object_events_wake_poll_without_queueing_payloads() {
        let queue = Queue::new().unwrap();
        let endpoint = Endpoint::new(&queue).unwrap();
        let mut p = [0; 24];
        p[..4].copy_from_slice(&0xc1d00001u32.to_le_bytes());
        p[8..12].copy_from_slice(&EVENT_OS.to_le_bytes());
        p[16..20].copy_from_slice(&23u32.to_le_bytes());
        for i in 1..=4 {
            p[12..16].copy_from_slice(&(0x30000000u32 | i).to_le_bytes());
            let args = Event::parse(EVENT_OS, 0xc1d00001, 0x5c00001b, &p).unwrap();
            assert!(args.compute() && args.dataless);
            assert_eq!(args.index, i);
            assert!(endpoint.signal(0x5c000079 + i, args).post(0x1234, 5));
            assert_eq!(queue.mask(), 3);
            assert_eq!(queue.mask(), 0);
        }
    }

    #[test]
    fn level_events_and_dataless_notifications_have_distinct_poll_semantics() {
        let queue = Queue::new().unwrap();
        let reg = Endpoint::new(&queue).unwrap();
        assert!(Endpoint::new(&queue).is_err());
        let e = Event {
            fd: 17,
            index: 9,
            nonstall: false,
            dataless: false,
        };
        let data = reg.signal(0xbeef0400, e);
        let wake = reg.signal(
            0xbeef0401,
            Event {
                dataless: true,
                ..e
            },
        );
        assert_eq!(queue.mask(), 0);
        assert!(wake.post(0, 0));
        assert!(wake.post(0, 0));
        assert_eq!(queue.mask(), 3);
        assert_eq!(queue.mask(), 0);
        let mut io = [0; 16];
        io[1] = 0x10;
        assert_eq!(GET_EVENT_DATA, 0x52);
        assert_eq!(queue.get_event(&mut io).unwrap(), None);
        assert_eq!(word(&io, 12), NO_EVENT);
        for n in 0..SLOTS {
            assert!(data.post(n as u32, 0xcafe));
        }
        assert!(!data.post(0xf00d, 0));
        assert_eq!(queue.get_event(&mut [0xff; 16]), Ok(None));
        assert_eq!(queue.get_event(&mut [0; 8]), Err(INVALID_PARAM_STRUCT));
        for n in 0..SLOTS {
            assert_eq!(queue.mask(), 3);
            assert_eq!(queue.mask(), 3);
            let (ptr, record) = queue.get_event(&mut io).unwrap().unwrap();
            assert_eq!(ptr, 4096);
            assert_eq!(word(&record, 0), 0xbeef0400);
            assert_eq!(word(&record, 4), 9);
            assert_eq!(word(&record, 8), n as u32);
            assert_eq!(word(&record, 12), 0xcafe);
            assert_eq!(word(&io, 8), u32::from(n + 1 < SLOTS));
            assert_eq!(word(&io, 12), 0);
        }
        assert_eq!(queue.mask(), 0);
        assert!(data.post(7, 8));
        drop(reg);
        let _replacement = Endpoint::new(&queue).unwrap();
        assert!(!wake.post(0, 0));
        assert!(!data.post(0, 0));
        assert_eq!(queue.mask(), 0);
    }

    #[test]
    fn validates_both_halves_of_alloc_flags() {
        let mut p = [0; 16];
        assert_eq!(Surface::parse(&p), Err(INVALID_ARGUMENT));
        p[0] = 8;
        p[4] = 9;
        assert_eq!(
            Surface::parse(&p),
            Ok(Surface {
                semaphore: 8,
                max_submitted: 9
            })
        );
        for i in [8, 15] {
            p[i] = 1;
            assert_eq!(Surface::parse(&p), Err(INVALID_ARGUMENT));
            p[i] = 0;
        }
        assert_eq!(Surface::parse(&p[..15]), Err(INVALID_PARAM_STRUCT));
    }

    #[test]
    fn channel_notify_count_and_unbind() {
        let mut p = [0xff; 40];
        p[..8].fill(0);
        p[0] = 17;
        assert!(Control::parse(BIND, &p).unwrap().indices().is_empty());
        p[4] = 2;
        p[8..12].copy_from_slice(&12u32.to_le_bytes());
        p[12..16].copy_from_slice(&35u32.to_le_bytes());
        assert_eq!(Control::parse(BIND, &p).unwrap().indices(), &[12, 35]);
        p[12] = 26;
        assert_eq!(Control::parse(BIND, &p).unwrap().indices(), &[12, 26]);
        p[4] = 3;
        assert_eq!(Control::parse(BIND, &p), Err(NOT_SUPPORTED));
        assert_eq!(Control::parse(UNBIND, &p).unwrap().channel, 17);
        p[4] = 9;
        assert_eq!(Control::parse(UNBIND, &p), Err(INVALID_ARGUMENT));
        assert_eq!(Control::parse(BIND, &p[..39]), Err(INVALID_PARAM_STRUCT));
        assert_eq!(Control::parse(0xda0003, &p), Err(NOT_SUPPORTED));
    }
}
