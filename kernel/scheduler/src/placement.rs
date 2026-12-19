#![forbid(unsafe_code)]
//! Hybrid tier placement (`P > E > LP-E`) and idle work-stealing / misfit pull policy.

use crate::topology::{CpuSnapshot, Topology};
use crate::{
    entity::SchedEntity,
    sc_ffi::{sc_select, sc_victim},
};

/// Tasks with effective utilization below this threshold (~10% of a P-core) and
/// no boost/Critical class prefer LP-E cores so P/E cores can enter deep C10.
pub const LPE_PACKING_THRESHOLD: u16 = 100;

/// True if utilization `u` fits within 80% of `cap` (`u * 1280 < cap * 1024`).
#[inline]
pub const fn fits_capacity(u: u16, cap: u16) -> bool {
    (u as u32) * 1280 < (cap as u32) * 1024
}

/// Select the best target CPU for a waking, spawning, or migrating task.
///
/// Pure function over lock-free snapshots: stale reads are harmless hints.
pub fn select_cpu(
    task: &SchedEntity,
    topo: &Topology,
    snaps: &[CpuSnapshot],
    waker_cpu: usize,
    now_ns: u64,
) -> Option<usize> {
    let n = topo.cpu_count().min(snaps.len());
    let cpu = sc_select(
        (*task).into(),
        topo.descriptor(),
        &topo.cells(snaps)[..n],
        waker_cpu,
        now_ns,
    );
    (cpu < n).then_some(cpu)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StealAction {
    /// Directly `try_lock` and steal a queued migratable task from `victim_cpu`.
    StealQueued {
        victim_cpu: usize,
        prefer_misfit: bool,
    },
    /// Set `pull_req[victim_cpu]` so a running misfit task on a lower-capacity CPU
    /// yields at its 1 ms misfit tick and migrates up to this faster idle CPU.
    RequestUpMigration { victim_cpu: usize },
}

/// Select the highest-value work-stealing or up-migration target for newly idle `thief_cpu`.
pub fn pick_steal_action(
    thief_cpu: usize,
    topo: &Topology,
    snaps: &[CpuSnapshot],
) -> Option<StealAction> {
    let n = topo.cpu_count().min(snaps.len());
    let v = sc_victim(thief_cpu, topo.descriptor(), &topo.cells(snaps)[..n]);
    if v.cpu >= n {
        None
    } else if v.pull {
        Some(StealAction::RequestUpMigration { victim_cpu: v.cpu })
    } else {
        Some(StealAction::StealQueued {
            victim_cpu: v.cpu,
            prefer_misfit: v.prefer_misfit,
        })
    }
}
