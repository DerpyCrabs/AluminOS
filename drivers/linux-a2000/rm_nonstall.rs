// SPDX-License-Identifier: GPL-2.0
//! GA106 FIFO, GR0, OFA0 and CE notification interrupts on the shared PCI MSI.
//! Sources: R615 ctrl2080internal.h, ctrl2080mc.h, engine_idx.h,
//! cl2080_notification.h, intr_ga100.c and intr_nonstall_tu102.c.
#![forbid(unsafe_code)]

// MC engine, NV2080 notifier. Neither value is a GIN vector number.
// FIFO, GR0, CE0..3, NVDEC0 (65->14), NVENC0 (38->38), OFA0 (81->153).
const SOURCES: [(u16, u32); 9] = [
    (4, 35),
    (84, 12),
    (15, 23),
    (16, 24),
    (17, 25),
    (18, 26),
    (65, 14),
    (38, 38),
    (81, 153),
];
// R615 engine_idx.h: MC_ENGINE_IDX_REPLAYABLE_FAULT = 59, _CPU = 166.
const MC_REPLAYABLE_FAULT: u16 = 59;
const MC_REPLAYABLE_FAULT_CPU: u16 = 166;

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
struct Routes {
    nonstall: [u32; SOURCES.len()],
    // Full GIN vector (0..256) for replayable MMU faults, if advertised.
    replayable_vector: Option<u32>,
}

impl Routes {
    /// NV2080_CTRL_CMD_INTERNAL_INTR_GET_KERNEL_TABLE, 0x20800a5c.
    /// Use the nonstall column for engine notifications on leaf 0, and also
    /// capture the replayable MMU fault vector (stall column) for UVM/HMM.
    fn parse(reply: &[u8]) -> Option<Self> {
        if reply.len() != 0x840 {
            return None;
        }
        let count = u32::from_le_bytes(reply[..4].try_into().ok()?) as usize;
        if count > 128 {
            return None;
        }
        // Seven aligned category masks after the 128 physical table rows.
        // Ampere implements eight leaves / four complete subtrees.
        for (i, bytes) in reply[0x808..].chunks_exact(8).enumerate() {
            let mask = u64::from_le_bytes(bytes.try_into().ok()?);
            if mask & !0xf != 0 || (i == 2 && mask & 1 == 0) {
                return None;
            }
        }
        let mut routes = Self::default();
        for row in reply[4..4 + 16 * count].chunks_exact(16) {
            let mc = u16::from_le_bytes(row[..2].try_into().ok()?);
            if mc == MC_REPLAYABLE_FAULT || (mc == MC_REPLAYABLE_FAULT_CPU && routes.replayable_vector.is_none()) {
                let stall = u32::from_le_bytes(row[8..12].try_into().ok()?);
                let nonstall = u32::from_le_bytes(row[12..16].try_into().ok()?);
                let vec = if stall != u32::MAX { stall } else { nonstall };
                if vec < 256 {
                    routes.replayable_vector = Some(vec);
                }
                continue;
            }
            let Some(i) = SOURCES.iter().position(|&(engine, _)| mc == engine) else {
                continue;
            };
            let vector = u32::from_le_bytes(row[12..].try_into().ok()?);
            if vector == u32::MAX {
                continue; // NV_INTR_VECTOR_INVALID
            }
            let bit = 1u32.checked_shl(vector)?;
            if routes.nonstall[i] != 0 && routes.nonstall[i] != bit {
                return None;
            }
            routes.nonstall[i] = bit;
        }
        routes.nonstall.iter().any(|&v| v != 0).then_some(routes)
    }

    // From Turing onward PBDMA reports via its host-driven runlist.
    // R615 intrServiceNotificationRecords also wakes legacy HOST clients.
    fn mask(&self, index: u32) -> Option<u32> {
        if index == 35 {
            let mask = self.nonstall.iter().fold(0, |bits, source| bits | *source);
            return (mask != 0).then_some(mask);
        }
        self.bit(index)
    }

    fn bit(&self, index: u32) -> Option<u32> {
        let i = SOURCES
            .iter()
            .position(|&(_, notifier)| index == notifier)?;
        (self.nonstall[i] != 0).then_some(self.nonstall[i])
    }
}

/// Hard IRQ state. No reference counting, allocation, or calls into DRM.
/// A subscriber snapshots its vector's sequence when it registers, so a
/// delayed IRQ thread cannot deliver an old notification to a new owner.
#[derive(Default)]
struct Pending {
    active: u32,
    sequence: [u64; 32],
    gsp: bool,
    streak: u8,
    // Active replayable fault GIN vector (leaf = vec / 32, bit = 1 << (vec % 32)).
    replayable_vector: Option<u32>,
    replayable_armed: bool,
}

impl Pending {
    // Threaded IRQ wakes coalesce. A nonstall-only interrupt must never
    // overwrite an earlier SWGEN0 before the worker takes its snapshot.
    fn snapshot(&mut self) -> ([u64; 32], bool) {
        (self.sequence, core::mem::take(&mut self.gsp))
    }

    fn capture(&mut self, latched: u32) -> u32 {
        let owned = latched & self.active;
        let mut bits = owned;
        while bits != 0 {
            let seq = &mut self.sequence[bits.trailing_zeros() as usize];
            *seq = seq.wrapping_add(1);
            bits &= bits - 1;
        }
        owned
    }

    // On GA106 single-MSI, `rearm_pci_irq` (NV_XVE_CYA_2) retriggers an MSI
    // whenever any other enabled subtree (such as GSP leaf 4) remains pending.
    // Still check GSP every 64th consecutive nonstall IRQ so continuous engine
    // traffic can never starve firmware events, while cutting leaf-4 MMIO reads
    // by 98.4% during rendering.
    fn should_check_gsp(&mut self, handled_nonstall: bool) -> bool {
        if !handled_nonstall {
            self.streak = 0;
            true
        } else {
            self.streak = self.streak.wrapping_add(1);
            self.streak & 0x3f == 0
        }
    }
}

struct Watch {
    bit: u32,
    seen: u64,
}

impl Watch {
    // All participating counters increase monotonically modulo 2^64.
    // One epoch also covers a HOST subscription spanning several vectors.
    fn epoch(mut bits: u32, sequence: &[u64; 32]) -> u64 {
        let mut current = 0u64;
        while bits != 0 {
            current = current.wrapping_add(sequence[bits.trailing_zeros() as usize]);
            bits &= bits - 1;
        }
        current
    }

    fn new(bit: u32, state: &Pending) -> Self {
        Self {
            bit,
            seen: Self::epoch(bit, &state.sequence),
        }
    }

    // Like the hardware latch, coalesce repeated assertions until serviced.
    fn take(&mut self, sequence: &[u64; 32]) -> bool {
        let current = Self::epoch(self.bit, sequence);
        let ready = self.seen != current;
        self.seen = current;
        ready
    }
}

#[cfg(not(test))]
use super::{
    interrupt_tree::{GinVector, LeafIndex, LeafMask, SubtreeSet, Tree},
    MsiType,
};
#[cfg(not(test))]
use kernel::{
    num::Bounded,
    prelude::*,
    sync::{Arc, SpinLockIrq},
};

/// Only MSI shares the GSP registration. MSI-X requires another Linux IRQ
/// registration before the engine subtree can be enabled at TOP.
#[cfg(not(test))]
pub(super) fn serviced(msi: MsiType, current: SubtreeSet) -> SubtreeSet {
    if msi != MsiType::Msi || !current.contains(super::gsp::GSP_SUBTREE) {
        return current;
    }
    let mask: Bounded<u32, 32> = current.into();
    // Subtree 0: nonstall engine notifications (vecs 0..63).
    // Subtrees 1..=3: stall/replayable MMU faults (e.g. GA106 replayable vec 64 in subtree 1)
    // and GSP (vec 155 in subtree 2). Only leaves explicitly enabled via `enable_leaf` can fire.
    Bounded::<u32, 32>::from(mask.get() | 0x0f).into()
}

#[cfg(not(test))]
struct Registration {
    handle: u32,
    watch: Watch,
    sink: Arc<dyn crate::api::RmNotify>,
}

#[cfg(not(test))]
struct List {
    routes: Routes,
    users: KVec<Registration>,
    replayable_sink: Option<Arc<dyn crate::api::RmNotify>>,
}

#[cfg(not(test))]
pub(super) struct Bank {
    // Hard-IRQ dispatch reads `pending`, drops it, then acquires `list`.
    // Management paths acquire `list` before `pending` and drop removed
    // subscribers only after releasing `list`.
    list: Pin<KBox<SpinLockIrq<List>>>,
    pending: Pin<KBox<SpinLockIrq<Pending>>>,
}

#[cfg(not(test))]
impl Bank {
    pub(super) fn new() -> Result<Self> {
        let users = KVec::with_capacity(32, GFP_KERNEL_ACCOUNT)?;
        Ok(Self {
            list: KBox::pin_init(
                kernel::new_spinlock_irq!(
                    List {
                        routes: Routes::default(),
                        users,
                        replayable_sink: None,
                    },
                    "nova_ns_list"
                ),
                GFP_KERNEL_ACCOUNT,
            )?,
            pending: KBox::pin_init(
                kernel::new_spinlock_irq!(Pending::default(), "nova_ns_pending"),
                GFP_KERNEL_ACCOUNT,
            )?,
        })
    }
}

#[cfg(not(test))]
pub(super) struct Guard<'a>(&'a Tree<'a>);

#[cfg(not(test))]
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.nonstall_revoke();
    }
}

#[cfg(not(test))]
impl<'a> Tree<'a> {
    pub(super) fn nonstall_guard(&'a self) -> Guard<'a> {
        Guard(self)
    }

    pub(crate) fn nonstall_configure(&self, reply: &[u8]) -> Result {
        if self.msi_type != MsiType::Msi {
            return Err(EOPNOTSUPP);
        }
        let mut list = self.nonstall.list.lock();
        if !list.users.is_empty() {
            return Err(EBUSY);
        }
        list.routes = Routes::default();
        list.routes = Routes::parse(reply).ok_or(EPROTO)?;
        pr_info!(
            "GA106 R615 nonstall leaf 0 FIFO, GR0 and CE0..3 masks {:x?} replayable={:?}\n",
            list.routes.nonstall,
            list.routes.replayable_vector
        );
        Ok(())
    }

    pub(crate) fn replayable_set_sink(
        &self,
        sink: Option<Arc<dyn crate::api::RmNotify>>,
    ) -> Result {
        if self.msi_type != MsiType::Msi {
            return Err(EOPNOTSUPP);
        }
        let mut list = self.nonstall.list.lock();
        let vec = list.routes.replayable_vector.ok_or(EOPNOTSUPP)?;
        let leaf = LeafIndex::try_new((vec / 32) as usize).ok_or(EINVAL)?;
        let mask = LeafMask::from_raw(1u32 << (vec % 32));
        let old = {
            let mut state = self.nonstall.pending.lock();
            if sink.is_some() {
                let stale = self.read_pending(leaf);
                stale.clear_vectors(LeafMask::from_raw(stale.vectors().into_raw() & mask.into_raw()));
                state.replayable_vector = Some(vec);
                state.replayable_armed = true;
                self.enable_leaf(leaf, mask);
            } else {
                if state.replayable_armed {
                    self.disable_leaf(leaf, mask);
                }
                state.replayable_vector = None;
                state.replayable_armed = false;
            }
            core::mem::replace(&mut list.replayable_sink, sink)
        };
        drop(list);
        drop(old);
        Ok(())
    }

    pub(crate) fn replayable_reenable(&self) {
        let mut state = self.nonstall.pending.lock();
        let Some(vec) = state.replayable_vector else {
            return;
        };
        if let Some(leaf) = LeafIndex::try_new((vec / 32) as usize) {
            let mask = LeafMask::from_raw(1u32 << (vec % 32));
            // Do NOT clear pending here: `nonstall_irq` already W1C'd the handled
            // edge before masking, so any bit set since then belongs to newly
            // written fault packets that must fire as soon as the leaf re-enables.
            state.replayable_armed = true;
            self.enable_leaf(leaf, mask);
        }
    }

    pub(crate) fn nonstall_add(
        &self,
        handle: u32,
        index: u32,
        sink: Arc<dyn crate::api::RmNotify>,
    ) -> Result {
        let mut list = self.nonstall.list.lock();
        let bit = list.routes.mask(index).ok_or(EOPNOTSUPP)?;
        if handle == 0 || list.users.iter().any(|u| u.handle == handle) {
            return Err(EINVAL);
        }
        // Allocate before taking the IRQ lock. The entry is invisible to
        // the dispatch thread until all state and the leaf are ready.
        let i = list.users.len();
        list.users.push(
            Registration {
                handle,
                watch: Watch { bit, seen: 0 },
                sink,
            },
            GFP_ATOMIC,
        )?;
        let mut state = self.nonstall.pending.lock();
        list.users[i].watch = Watch::new(bit, &state);
        let bit = bit & !state.active;
        if bit != 0 {
            let leaf = GinVector::new::<0>().leaf_index();
            let stale = self.read_pending(leaf);
            stale.clear_vectors(LeafMask::from_raw(stale.vectors().into_raw() & bit));
            state.active |= bit;
            self.enable_leaf(leaf, LeafMask::from_raw(bit));
        }
        Ok(())
    }

    pub(crate) fn nonstall_remove(&self, handle: u32) -> Result {
        let mut list = self.nonstall.list.lock();
        let i = list
            .users
            .iter()
            .position(|u| u.handle == handle)
            .ok_or(ENOENT)?;
        let user = list.users.remove(i).map_err(|_| EINVAL)?;
        let bit = user.watch.bit;
        let bit = list
            .users
            .iter()
            .fold(bit, |unused, u| unused & !u.watch.bit);
        if bit != 0 {
            let mut state = self.nonstall.pending.lock();
            self.disable_leaf(GinVector::new::<0>().leaf_index(), LeafMask::from_raw(bit));
            state.active &= !bit;
        }
        drop(list);
        drop(user);
        Ok(())
    }

    pub(crate) fn nonstall_revoke(&self) {
        let mut list = self.nonstall.list.lock();
        let mut state = self.nonstall.pending.lock();
        if state.active != 0 {
            self.disable_leaf(
                GinVector::new::<0>().leaf_index(),
                LeafMask::from_raw(state.active),
            );
            state.active = 0;
        }
        if let Some(vec) = state.replayable_vector.take() {
            if state.replayable_armed {
                if let Some(leaf) = LeafIndex::try_new((vec / 32) as usize) {
                    self.disable_leaf(leaf, LeafMask::from_raw(1u32 << (vec % 32)));
                }
                state.replayable_armed = false;
            }
        }
        // A late add racing unbind must fail until a fresh DRM probe has
        // acquired and validated the physical table again.
        list.routes = Routes::default();
        let old_replay = list.replayable_sink.take();
        drop(state);
        let old = core::mem::replace(&mut list.users, KVec::new());
        drop(list);
        drop(old_replay);
        drop(old);
    }

    // Called in GspInterrupt::handle before the single common MSI rearm.
    // W1C exactly the asserted, subscribed bits, then dispatch atomic sinks
    // directly in hard IRQ so nonstall-only interrupts never wake the GSP
    // IRQ thread. Returns `(handled_nonstall, check_gsp)`.
    pub(super) fn nonstall_irq(&self) -> (bool, bool) {
        let (snapshot, handled_ns, fired_replay, check_gsp) = {
            let mut state = self.nonstall.pending.lock();
            let mut fired_replay = false;
            if state.replayable_armed {
                if let Some(vec) = state.replayable_vector {
                    if let Some(leaf_idx) = LeafIndex::try_new((vec / 32) as usize) {
                        let bit = 1u32 << (vec % 32);
                        let pending = self.read_pending(leaf_idx);
                        if pending.vectors().into_raw() & bit != 0 {
                            let mask = LeafMask::from_raw(bit);
                            // Mask the level-triggered replayable fault vector until the
                            // sleepable fault worker drains the ring and updates GET.
                            self.disable_leaf(leaf_idx, mask);
                            pending.clear_vectors(mask);
                            state.replayable_armed = false;
                            fired_replay = true;
                        }
                    }
                }
            }
            let owned = if state.active != 0 {
                let leaf = self.read_pending(GinVector::new::<0>().leaf_index());
                let owned = state.capture(leaf.vectors().into_raw());
                if owned != 0 {
                    leaf.clear_vectors(LeafMask::from_raw(owned));
                }
                owned
            } else {
                0
            };
            let any = owned != 0 || fired_replay;
            let check = state.should_check_gsp(any);
            (state.sequence, owned != 0, fired_replay, check)
        };
        if !handled_ns && !fired_replay {
            return (false, check_gsp);
        }
        let mut list = self.nonstall.list.lock();
        if handled_ns {
            for user in list.users.iter_mut() {
                if user.watch.take(&snapshot) {
                    user.sink.post(0, 0);
                }
            }
        }
        if fired_replay {
            if let Some(sink) = list.replayable_sink.as_ref() {
                sink.post(0, 0);
            }
        }
        (true, check_gsp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(entries: &[(u16, u32)]) -> [u8; 0x840] {
        let mut p = [0; 0x840];
        p[..4].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        p[0x818] = 1; // ESCHED_DRIVEN_ENGINE_NOTIFICATION subtree 0
        for (&(engine, vector), row) in entries.iter().zip(p[4..].chunks_exact_mut(16)) {
            row[..2].copy_from_slice(&engine.to_le_bytes());
            row[2..4].fill(0xdd); // padding is not part of engineIdx
            row[4..8].copy_from_slice(&0xff00u32.to_le_bytes());
            row[8..12].copy_from_slice(&196u32.to_le_bytes()); // stall
            row[12..].copy_from_slice(&vector.to_le_bytes());
        }
        p
    }

    #[test]
    fn engine_ids_are_not_vectors_or_notifier_indices() {
        let p = table(&[
            (50, 155),
            (15, 0),
            (16, 29),
            (17, u32::MAX),
            (18, 31),
            (84, 5),
            (81, 9),
        ]);
        let routes = Routes::parse(&p).unwrap();
        assert_eq!(routes.bit(0x3800000c & 0xffff), Some(1 << 5));
        assert_eq!(routes.bit(23), Some(1));
        assert_eq!(routes.bit(24), Some(1 << 29));
        assert_eq!(routes.bit(25), None);
        assert_eq!(routes.bit(26), Some(1 << 31));
        assert_eq!(routes.bit(153), Some(1 << 9));
        assert_eq!(routes.bit(180), None);
        for i in [0, 5, 15, 27, 35, 84, 155, 0x3800000c] {
            assert_eq!(routes.bit(i), None);
        }
    }

    #[test]
    fn fifo_method_notification_uses_the_nonstall_column() {
        let routes = Routes::parse(&table(&[(4, 28), (84, 0)])).unwrap();
        assert_eq!(routes.bit(35), Some(1 << 28));
        assert_eq!(routes.bit(12), Some(1));
        assert_eq!(
            Routes::parse(&table(&[(4, 21)])).unwrap().bit(35),
            Some(1 << 21)
        );
        assert_eq!(
            Routes::parse(&table(&[(4, u32::MAX), (84, 0)]))
                .unwrap()
                .bit(35),
            None
        );
    }

    #[test]
    fn coalesced_nonstall_does_not_consume_or_fabricate_gsp_work() {
        let mut pending = Pending { active: 1, ..Default::default() };
        pending.capture(1);
        assert!(!pending.snapshot().1);
        pending.gsp = true;
        pending.capture(1);
        pending.capture(1);
        let (seq, gsp) = pending.snapshot();
        assert_eq!((seq[0], gsp), (3, true));
        assert!(!pending.snapshot().1);
        pending.gsp = true;
        assert!(pending.snapshot().1);
    }

    #[test]
    fn host_observes_each_admitted_runlist_without_a_dedicated_fifo_vector() {
        let routes =
            Routes::parse(&table(&[(4, u32::MAX), (84, 0), (17, 7), (18, 8), (50, 1)])).unwrap();
        let mask = routes.mask(35).unwrap();
        assert_eq!(mask, 0x181);
        let mut state = Pending {
            active: mask,
            ..Default::default()
        };
        let mut host = Watch::new(mask, &state);
        let mut graphics = Watch::new(routes.mask(12).unwrap(), &state);
        for bit in [0x80, 0x100, 1] {
            state.capture(bit);
            assert!(host.take(&state.sequence));
            assert_eq!(graphics.take(&state.sequence), bit == 1);
            assert!(!host.take(&state.sequence));
        }
    }

    #[test]
    fn invalid_table_cannot_arm_a_stall_or_unrouted_vector() {
        let p = table(&[(84, 5)]);
        assert_eq!(Routes::parse(&p[..0x83f]), None);
        assert_eq!(Routes::parse(&table(&[(84, 32)])), None);
        assert_eq!(Routes::parse(&table(&[(84, 155)])), None);
        assert_eq!(Routes::parse(&table(&[(84, u32::MAX)])), None);
        assert_eq!(Routes::parse(&table(&[(84, 5), (84, 6)])), None);
        for (byte, value) in [(0, 0), (0, 129), (0x818, 2), (0x83f, 1)] {
            let mut invalid = p;
            invalid[byte] = value;
            assert_eq!(Routes::parse(&invalid), None);
        }
    }

    #[test]
    fn acknowledge_only_subscribed_bits_and_fan_out_to_their_observers() {
        let mut state = Pending {
            active: 0b101,
            ..Default::default()
        };
        let mut first = Watch::new(1, &state);
        let mut shared = Watch::new(1, &state);
        let mut other = Watch::new(4, &state);
        assert_eq!(state.capture(0b1010), 0);
        assert_eq!(state.capture(0b1011), 1);
        assert_eq!(state.capture(1), 1);
        let snapshot = state.sequence;
        // A new interrupt during dispatch must survive the old snapshot.
        assert_eq!(state.capture(0b110), 4);
        assert!(first.take(&snapshot));
        assert!(shared.take(&snapshot));
        assert!(!other.take(&snapshot));
        assert!(!first.take(&state.sequence));
        assert!(other.take(&state.sequence));
        assert!(!other.take(&state.sequence));
    }

    #[test]
    fn subscription_reuse_does_not_inherit_pending_work() {
        let mut state = Pending::default();
        state.active = 1 << 31;
        state.sequence[31] = u64::MAX;
        let mut original = Watch::new(state.active, &state);
        assert_eq!(state.capture(u32::MAX), 1 << 31);
        assert!(original.take(&state.sequence));
        let mut replacement = Watch::new(state.active, &state);
        assert!(!replacement.take(&state.sequence));
        state.active = 0;
        assert_eq!(state.capture(u32::MAX), 0);
        state.active = 1 << 31;
        assert_eq!(state.capture(u32::MAX), 1 << 31);
        assert!(replacement.take(&state.sequence));
    }

    #[test]
    fn nonstall_streak_checks_gsp_periodically_and_resets_when_idle() {
        let mut state = Pending::default();
        for i in 1..=63 {
            assert!(!state.should_check_gsp(true), "unexpected check at {i}");
        }
        assert!(state.should_check_gsp(true));
        assert!(!state.should_check_gsp(true));
        assert!(state.should_check_gsp(false));
        assert!(!state.should_check_gsp(true));
    }
}
