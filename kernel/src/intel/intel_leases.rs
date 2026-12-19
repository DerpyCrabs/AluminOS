//! One Intel device home owns both engines and the shared display aperture.
//! Retained handles stay in Memory/Record. No MMIO or waiting under the table lock.
#![forbid(unsafe_code)]
use super::{Error, HostError, display_timing, ggtt};
use crate::derpl_bridge as core_gpu;
use core::sync::atomic::{AtomicU64, Ordering};

pub(super) const RCS: usize = 0;
pub(super) const VCS: usize = 1;
static NEXT_TAG: AtomicU64 = AtomicU64::new(1);

static RETAINED_EPOCH: AtomicU64 = AtomicU64::new(0);

pub(crate) struct Ledger {
    pub epoch: u64,
    // These kernel allocations live for the entire device epoch, including
    // the boot qualification batches and every later client.
    shared: [u64; 6],       // PPGTT, PML5, scratch, batch, completion, alternate
    engines: [[u64; 4]; 2], // ring, context, HWSP and fence for each engine
    planes: spin::Mutex<Planes>,
}

#[derive(Default, Clone, Copy)]
struct Head {
    active: u64,
    pending: Option<Flip>,
}
#[derive(Clone, Copy)]
pub(crate) struct Flip {
    epoch: u64,
    head: usize,
    cookie: u64,
    address: u32,
    tag: u64,
}
#[derive(Default)]
struct Planes {
    heads: [Head; 2],
    // Two permanent boot buffers and at most sixteen 16-MiB GGTT slots:
    // (ggtt_address, bo_tag, queued_for_present).
    surfaces: [(u32, u64, bool); 18],
}
impl Planes {
    fn pinned(&self, tag: u64) -> bool {
        // Zero denotes a blank plane, never an attached backing.
        if tag == 0 {
            return false;
        }
        self.heads
            .iter()
            .any(|h| h.active == tag || h.pending.is_some_and(|p| p.tag == tag))
            || self.surfaces.iter().any(|s| s.1 == tag && s.2)
    }
}

fn register(epoch: u64) -> Option<u64> {
    let tag = NEXT_TAG
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
        .ok()?;
    core_gpu::gf_bo_register(epoch, tag).then_some(tag)
}

impl Ledger {
    pub fn open(limit: u64, reset_state: impl FnOnce() -> (bool, bool)) -> Result<Self, Error> {
        // The only re-entry is a fresh FLR claim with bus mastering off.
        // Last-Arc drop joined the prior display and device owners. Context
        // deregistration alone does not establish either reset condition.
        let old = RETAINED_EPOCH.load(Ordering::Acquire);
        if old != 0 {
            let (fenced, blank) = reset_state();
            if !core_gpu::gf_device_drain(old, fenced, blank) {
                return Err(HostError::Denied.into());
            }
            while core_gpu::gf_bo_pop_reclaim(old) != 0 {}
            for vm in 0..=2 {
                if core_gpu::im_va_stop(vm, old, true) {
                    while core_gpu::im_va_drain(vm, old).id != 0 {}
                }
            }
            crate::intel_guc_ct::after_reset();
            RETAINED_EPOCH.store(0, Ordering::Release);
        }
        let epoch = core_gpu::gf_device_open();
        if epoch == 0
            || !core_gpu::im_va_open(0, epoch, limit)
            || !(1..=2).all(|vm| core_gpu::im_va_open(vm, epoch, 1 << 48))
        {
            return Err(Error::Io(HostError::Denied));
        }
        let mut shared = [0; 6];
        let mut engines = [[0; 4]; 2];
        for tag in shared.iter_mut().chain(engines.iter_mut().flatten()) {
            *tag = register(epoch).ok_or(HostError::NoMemory)?;
        }
        let mut planes = Planes::default();
        for (i, address) in [
            display_timing::SCANOUT_GGTT,
            display_timing::SECOND_SCANOUT_GGTT,
        ]
        .into_iter()
        .enumerate()
        {
            planes.surfaces[i] = (address, register(epoch).ok_or(HostError::NoMemory)?, false);
        }
        Ok(Self {
            epoch,
            shared,
            engines,
            planes: spin::Mutex::new(planes),
        })
    }
    pub fn register(&self) -> Option<u64> {
        register(self.epoch)
    }
    // The home closes one final, already unbound Rc at a time. No other BO
    // can be closing. Any mismatch keeps the physical backing quarantined.
    pub fn reclaim(&self, tag: u64) -> bool {
        if core_gpu::gf_bo_retire_request(self.epoch, tag)
            && core_gpu::gf_bo_pop_reclaim(self.epoch) == tag
        {
            return true;
        }
        self.poison();
        false
    }
    pub fn running(&self) -> bool {
        core_gpu::gf_fence_snapshot(self.epoch, RCS).mode == 1
    }
    pub fn poison(&self) {
        core_gpu::gf_device_poison(self.epoch);
        for vm in 0..=2 {
            core_gpu::im_va_stop(vm, self.epoch, false);
        }
    }
    // Called on the device home after unmap and TLB retirement. Each call
    // removes one range in address order. A stopped bank also returns zero,
    // so only accept exhaustion while the epoch is still running. On loss
    // the reset path above owns the remaining leases, including owner zero.
    pub fn drain_owner(&self, vm: usize, owner: u64) -> bool {
        if owner == 0 || vm > 2 || !self.running() {
            return false;
        }
        let mut end = ggtt::PAGE;
        loop {
            let lease = core_gpu::im_va_drain_owner(vm, self.epoch, owner, true);
            if lease.id == 0 {
                return self.running();
            }
            if lease.vm != vm
                || lease.epoch != self.epoch
                || lease.owner != owner
                || lease.base < end
                || lease.bytes == 0
                || lease.base > u64::MAX - lease.bytes
            {
                self.poison();
                return false;
            }
            end = lease.base + lease.bytes;
        }
    }
    pub fn claim(&self, vm: usize, owner: u64, base: u64, bytes: u64) -> Option<core_gpu::ImVa> {
        let lease = core_gpu::im_va_claim(
            vm,
            self.epoch,
            owner,
            base,
            base.checked_add(bytes)?,
            bytes,
            ggtt::PAGE,
            true,
        );
        (lease.id != 0).then_some(lease)
    }
    pub fn scanout(&self, owner: u64, bytes: u64) -> Option<core_gpu::ImVa> {
        const UNIT: u64 = 16 << 20;
        let size = bytes.checked_next_multiple_of(UNIT)?;
        let lease = core_gpu::im_va_claim(
            0,
            self.epoch,
            owner,
            256 << 20,
            512 << 20,
            size,
            2 << 20,
            false,
        );
        (lease.id != 0).then_some(lease)
    }
    pub fn track(&self, address: u32, tag: u64) -> bool {
        let mut planes = self.planes.lock();
        let Some(slot) = planes.surfaces.iter_mut().find(|s| s.0 == 0) else {
            return false;
        };
        *slot = (address, tag, false);
        true
    }
    pub fn queue_present(&self, address: u32) -> bool {
        if address == 0 {
            return false;
        }
        let mut planes = self.planes.lock();
        let Some(slot) = planes.surfaces.iter_mut().find(|s| s.0 == address) else {
            return false;
        };
        if slot.2 {
            return false;
        }
        slot.2 = true;
        true
    }
    pub fn unqueue_present(&self, address: u32) -> bool {
        if address == 0 {
            return false;
        }
        let mut planes = self.planes.lock();
        let Some(slot) = planes.surfaces.iter_mut().find(|s| s.0 == address) else {
            return false;
        };
        if !slot.2 {
            return false;
        }
        slot.2 = false;
        true
    }
    pub fn pinned(&self, tag: u64) -> bool {
        self.planes.lock().pinned(tag)
    }
    pub fn untrack(&self, address: u32, tag: u64) -> bool {
        let mut planes = self.planes.lock();
        if planes.pinned(tag) {
            return false;
        }
        let Some(slot) = planes
            .surfaces
            .iter_mut()
            .find(|s| s.0 == address && s.1 == tag)
        else {
            return false;
        };
        *slot = (0, 0, false);
        true
    }

    pub fn submit(&self, q: usize, tags: impl IntoIterator<Item = u64>) -> Option<u64> {
        let engine = self.engines.get(q)?;
        let ticket = core_gpu::gf_submit_begin(self.epoch, q);
        if ticket == 0 {
            return None;
        }
        let planes = self.planes.lock();
        // ANV provides no list of indirect references. Pin the whole bound
        // space. The presenter excludes current/pending images from rendering
        // until replacement. Those already hold their own display pins.
        let admitted = self
            .shared
            .iter()
            .chain(engine)
            .copied()
            .chain(tags)
            .all(|tag| {
                planes.pinned(tag) || core_gpu::gf_submit_attach_bo(self.epoch, q, ticket, tag)
            });
        if admitted {
            let seq = core_gpu::gf_submit_commit(self.epoch, q, ticket);
            if seq != 0 {
                return Some(seq);
            }
        }
        if !core_gpu::gf_submit_abort(self.epoch, q, ticket) {
            self.poison();
        }
        None
    }
    pub fn advance(&self, q: usize, seq: u64) -> Result<(), Error> {
        crate::arch::dma::acquire();
        if core_gpu::gf_fence_advance(self.epoch, q, seq)
            || core_gpu::gf_fence_wait(self.epoch, q, seq, 0) == 2
        {
            return Ok(());
        }
        self.poison();
        Err(Error::Io(HostError::Denied))
    }

    pub(crate) fn present(&self, head: usize, address: u32) -> Option<Flip> {
        let mut planes = self.planes.lock();
        let tag = if address == 0 {
            0
        } else {
            planes.surfaces.iter().find(|s| s.0 == address)?.1
        };
        let state = planes.heads.get_mut(head)?;
        if state.pending.is_some() {
            return None;
        }
        let cookie = core_gpu::gf_scanout_present(self.epoch, head, tag);
        if cookie == 0 {
            return None;
        }
        let flip = Flip {
            epoch: self.epoch,
            head,
            cookie,
            address,
            tag,
        };
        state.pending = Some(flip);
        Some(flip)
    }
    pub(crate) fn ack(&self, flip: Flip, live: u32) -> bool {
        if flip.epoch != self.epoch {
            return false;
        }
        let mut planes = self.planes.lock();
        let state = &mut planes.heads[flip.head];
        if live != flip.address
            || !state.pending.is_some_and(|p| p.cookie == flip.cookie)
            || !core_gpu::gf_scanout_vblank(flip.epoch, flip.head, flip.cookie)
        {
            self.poison();
            return false;
        }
        state.pending = None;
        state.active = flip.tag;
        if flip.tag != 0 {
            if let Some(slot) = planes.surfaces.iter_mut().find(|s| s.1 == flip.tag) {
                slot.2 = false;
            }
        }
        true
    }
    pub fn pending(&self, head: usize) -> bool {
        self.planes
            .lock()
            .heads
            .get(head)
            .is_some_and(|s| s.pending.is_some())
    }
    pub fn stop_head(&self, head: usize) {
        // Called only after physical plane/transport stop. A pending flip
        // without SURFLIVE remains ambiguous, including at shutdown.
        if self.pending(head) {
            self.poison();
            return;
        }
        if self
            .planes
            .lock()
            .heads
            .get(head)
            .is_some_and(|h| h.active != 0)
        {
            if let Some(flip) = self.present(head, 0) {
                self.ack(flip, 0);
            } else {
                self.poison();
            }
        }
    }
}

impl Drop for Ledger {
    fn drop(&mut self) {
        self.poison();
        RETAINED_EPOCH.store(self.epoch, Ordering::Release);
    }
}

// Run serially against the two generated host archives. The ABI has one
// device registry, so reset, growth and stale events share one test.
#[cfg(test)]
#[test]
fn leases_survive_display_and_cancel_only_after_fenced_reset() {
    let ledger = Ledger::open(1 << 32, || (true, true)).unwrap();
    let page = ledger.claim(1, 1, ggtt::PAGE, ggtt::PAGE).unwrap();
    assert!(ledger.claim(1, 2, ggtt::PAGE, ggtt::PAGE).is_none());
    assert!(ledger.claim(2, 2, ggtt::PAGE, ggtt::PAGE).is_some());
    assert!(!core_gpu::im_va_release(page, false));
    assert!(core_gpu::im_va_release(page, true));
    // A split binding and a scanout can share a token. Draining one bank
    // must preserve other owners and the other client's address space.
    let first = ledger.claim(1, 7, ggtt::PAGE, ggtt::PAGE).unwrap();
    let other = ledger.claim(1, 8, 2 * ggtt::PAGE, ggtt::PAGE).unwrap();
    let last = ledger.claim(1, 7, 3 * ggtt::PAGE, ggtt::PAGE).unwrap();
    let parked = ledger.claim(2, 7, 3 * ggtt::PAGE, ggtt::PAGE).unwrap();
    let surface = ledger.scanout(7, ggtt::PAGE).unwrap();
    assert!(!ledger.drain_owner(0, 0));
    assert!(ledger.drain_owner(1, 7));
    assert!(!core_gpu::im_va_release(first, true));
    assert!(!core_gpu::im_va_release(last, true));
    assert!(core_gpu::im_va_release(other, true));
    assert!(core_gpu::im_va_release(parked, true));
    assert!(ledger.claim(0, 8, surface.base, ggtt::PAGE).is_none());
    assert!(ledger.drain_owner(0, 7));
    assert!(!core_gpu::im_va_release(surface, true));
    assert!(ledger.drain_owner(0, 7));
    let tag = ledger.register().unwrap();
    let scan = ledger.scanout(tag, ggtt::PAGE).unwrap();
    let base = scan.base as u32;
    assert!(ledger.track(base, tag));
    assert!(ledger.submit(RCS, [tag, 0]).is_none());
    let seq = ledger.submit(RCS, [tag, tag]).unwrap();
    // Hand off the rendered surface to the presenter before submitting frame N+1.
    // Frame N+1 must skip `tag`, while frame N still blocks presentation until retired.
    assert!(ledger.queue_present(base));
    assert!(!ledger.queue_present(base));
    assert!(ledger.unqueue_present(base));
    assert!(!ledger.unqueue_present(base));
    assert!(ledger.queue_present(base));
    assert!(!ledger.untrack(base, tag));
    let next_frame = ledger.submit(RCS, [tag]).unwrap();
    assert!(ledger.present(0, base).is_none());
    assert_eq!(
        core_gpu::gf_fence_fast_poll(ledger.epoch, RCS, seq, next_frame + 1),
        0
    );
    ledger.advance(RCS, seq).unwrap();
    // Frame N retired, frame N+1 is STILL in flight, yet `base` flips immediately!
    let flip = ledger.present(0, base).unwrap();
    assert!(!ledger.untrack(base, tag));
    assert!(ledger.ack(flip, base));
    ledger.advance(RCS, next_frame).unwrap();
    let second = ledger.present(1, base).unwrap();
    assert!(ledger.ack(second, base));
    ledger.stop_head(0);
    assert!(!ledger.untrack(base, tag));
    ledger.stop_head(1);
    assert!(ledger.untrack(base, tag));
    assert!(core_gpu::im_va_release(scan, true));
    assert!(ledger.reclaim(tag));
    // Grow the BO registry past its initial 256 slots before reset.
    for _ in 0..256 {
        assert!(ledger.register().is_some());
    }
    ledger.poison();
    assert!(!ledger.drain_owner(2, 2));
    drop(ledger);
    assert!(Ledger::open(1 << 32, || (false, true)).is_err());
    assert!(Ledger::open(1 << 32, || (true, false)).is_err());
    let fresh = Ledger::open(1 << 32, || (true, true)).unwrap();
    assert!(!fresh.ack(flip, base));
    assert!(fresh.running());
    assert!(fresh.claim(2, 1, ggtt::PAGE, ggtt::PAGE).is_some());
}
