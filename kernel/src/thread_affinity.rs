//! Caller-selected eligible homes over the discovered logical CPU topology.
#![forbid(unsafe_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placement { homes: [u8; 64], count: usize }
impl Placement {
    #[cfg(test)]
    /// Default policy: share the owner on one CPU, otherwise exclude it.
    pub(crate) fn new(cpus: usize, owner: usize) -> Option<Self> {
        Self::excluding(cpus, &[owner], owner)
    }
    #[cfg(test)]
    /// Caller policy, independent of service names or fixed CPU roles. When all
    /// homes are reserved, cooperative execution may share the explicit fallback.
    /// The 64-bit ceiling matches WaitDomain; it is not the actual CPU count.
    pub(crate) fn excluding(cpus: usize, reserved: &[usize], fallback: usize) -> Option<Self> {
        Self::excluding_ranked(cpus, reserved, fallback, |_| 2u16 << 8)
    }
    /// Rank-aware worker placement (`rank = (tier << 8) | highest_perf`).
    /// Prefers higher architectural performance tiers (P-cores before E-cores)
    /// and Intel ITMT Favored Cores (higher `highest_perf` within the same tier),
    /// and excludes no-L3 low-power cores (tier <= 1) when L3-backed cores exist.
    pub(crate) fn excluding_ranked(
        cpus: usize,
        reserved: &[usize],
        fallback: usize,
        rank_of: impl Fn(usize) -> u16,
    ) -> Option<Self> {
        if cpus == 0 || cpus > 64 || fallback >= cpus || reserved.iter().any(|id| *id >= cpus) {return None;}
        let mut eligible = u64::MAX >> (64 - cpus);
        for id in reserved {eligible &= !(1u64 << id);}
        if eligible == 0 {eligible = 1u64 << fallback;}
        let mut max_tier = 0u8;
        let mut scan = eligible;
        while scan != 0 {
            let cpu = scan.trailing_zeros() as usize;
            scan &= scan - 1;
            max_tier = max_tier.max((rank_of(cpu) >> 8) as u8);
        }
        if max_tier >= 2 {
            let mut filtered = 0u64;
            let mut bits = eligible;
            while bits != 0 {
                let cpu = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if (rank_of(cpu) >> 8) as u8 >= 2 {
                    filtered |= 1u64 << cpu;
                }
            }
            if filtered != 0 {
                eligible = filtered;
            }
        }
        let mut homes = [0u8; 64];
        let mut count = 0usize;
        let mut bits = eligible;
        while bits != 0 {
            let cpu = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            homes[count] = cpu as u8;
            count += 1;
        }
        // Stable sort descending by composite rank `(tier << 8) | highest_perf`,
        // tie-breaking by ascending CPU index.
        homes[..count].sort_by(|&a, &b| {
            let ra = rank_of(usize::from(a));
            let rb = rank_of(usize::from(b));
            rb.cmp(&ra).then_with(|| a.cmp(&b))
        });
        Some(Self { homes, count })
    }
    pub(crate) fn worker(self, sequence: usize) -> usize {
        usize::from(self.homes[sequence % self.count])
    }
}
/// Count L3-backed performance/efficiency CPUs (tier >= 2), falling back to
/// the total discovered CPU count when no tier differentiation exists.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn performance_cpu_count(cpus: usize, tier_of: impl Fn(usize) -> u8) -> usize {
    let count = (0..cpus).filter(|&cpu| tier_of(cpu) >= 2).count();
    if count > 0 { count } else { cpus }
}

/// Pick a dedicated low-power / background service CPU (NVMe/ext4, Wi-Fi/net,
/// input IRQs) so background OS traffic runs on non-L3 LP-E cores when present,
/// leaving all L3-backed P/E cores free of IRQ jitter for foreground workloads.
/// Falls back to `2.min(cpus - 1)` on homogeneous topologies.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn background_service_home(
    cpus: usize,
    owner: usize,
    slot: usize,
    rank_of: impl Fn(usize) -> u16,
) -> usize {
    let mut lpe = [0u8; 64];
    let mut count = 0usize;
    for cpu in 0..cpus.min(64) {
        if cpu != owner && (rank_of(cpu) >> 8) as u8 == 1 {
            lpe[count] = cpu as u8;
            count += 1;
        }
    }
    if count > 0 {
        usize::from(lpe[slot % count])
    } else if cpus <= 1 {
        owner
    } else if cpus == 2 {
        usize::from(owner == 0)
    } else if owner != 2 {
        2
    } else {
        1
    }
}

/// Pick a dedicated high-tier L3-backed CPU for storage/NVMe IRQ service,
/// distinct from `owner` (CPU 0 compositor) and from no-L3 LP-E cores (tier 1,
/// used for background services). Selects the lowest-ranked core of
/// the highest performance tier (e.g. non-favored P-core CPU 5 on 16-core
/// Mind), leaving favored P-cores free for foreground compute while avoiding
/// slow E-core/LP-E IRQ wakeup latency, falling back to `2` (or `1` if
/// `owner == 2`) on homogeneous topologies like 4-core `spark-3`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn io_service_home(
    cpus: usize,
    owner: usize,
    rank_of: impl Fn(usize) -> u16,
) -> usize {
    let mut max_tier = 0u8;
    for cpu in 0..cpus.min(64) {
        if cpu != owner {
            max_tier = max_tier.max((rank_of(cpu) >> 8) as u8);
        }
    }
    let mut best: Option<(u16, usize)> = None;
    for cpu in 0..cpus.min(64) {
        if cpu == owner {
            continue;
        }
        let rank = rank_of(cpu);
        let tier = (rank >> 8) as u8;
        if tier == max_tier && tier >= 2 {
            // Prefer the lowest-ranked core of the top tier (highest CPU index
            // on tie) so ITMT-favored P-cores stay free for foreground compute
            // while NVMe/storage IRQs get full P-core wake latency.
            let better = match best {
                None => true,
                Some((best_rank, best_cpu)) => {
                    rank < best_rank || (rank == best_rank && cpu > best_cpu)
                }
            };
            if better {
                best = Some((rank, cpu));
            }
        }
    }
    if let Some((_, cpu)) = best {
        // On homogeneous topologies (all CPUs share the same tier/rank), keep
        // the established `2` (or `1` if `owner == 2`) service home when valid.
        let mut has_tier_diff = false;
        let first_rank = rank_of(0);
        for c in 1..cpus.min(64) {
            if rank_of(c) != first_rank {
                has_tier_diff = true;
                break;
            }
        }
        if has_tier_diff {
            return cpu;
        }
    }
    if cpus <= 1 {
        owner
    } else if cpus == 2 {
        usize::from(owner == 0)
    } else if owner != 2 {
        2
    } else {
        1
    }
}

/// Per-parent creation policy. Changing it never migrates a running task and
/// does not change another parent's policy. New children start with no override.
#[derive(Clone,Copy,Default)]
pub(crate) struct Creation {
    home: Option<usize>,
    migratable: Option<(u64, u32)>,
    promote: Option<(usize, u64)>,
}
impl Creation {
    pub(crate) fn home(self)->Option<usize>{self.home}
    pub(crate) fn migratable(self)->Option<(u64, u32)>{self.migratable}
    pub(crate) fn exchange(&mut self,home:Option<usize>,cpus:usize)->Result<Option<usize>,()> {
        if cpus==0 || home.is_some_and(|h|h>=cpus){return Err(())}
        if self.promote.is_some_and(|(armed, _)| home != Some(armed)) {
            self.promote = None;
        }
        Ok(core::mem::replace(&mut self.home,home))
    }
    pub(crate) fn exchange_migratable(&mut self, cfg: Option<(u64, u32)>) -> Option<(u64, u32)> {
        core::mem::replace(&mut self.migratable, cfg)
    }
    #[cfg(test)]
    pub(crate) fn arm_promote(&mut self, home: usize, wide_allowed: u64) {
        self.promote = (wide_allowed != 0).then_some((home, wide_allowed));
    }
    pub(crate) fn take_promote_for(&mut self, home: usize) -> Option<u64> {
        match self.promote {
            Some((armed, wide)) if armed == home => {
                self.promote = None;
                Some(wide)
            }
            _ => None,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::Placement;
    #[test]
    fn default_workers_cycle_over_non_owner_homes() {
        let p = Placement::new(4, 0).unwrap();
        assert_eq!((0..7).map(|n| p.worker(n)).collect::<Vec<_>>(), [1,2,3,1,2,3,1]);
        assert!((1..4).contains(&p.worker(usize::MAX)));
    }
    #[test]
    fn placement_accepts_discovered_counts_and_arbitrary_owner() {
        for cpus in [1, 2, 3, 4, 8, 16, 64] {
            for owner in 0..cpus {
                let p = Placement::new(cpus, owner).expect("valid discovered topology");
                let mut seen = std::collections::BTreeSet::new();
                for sequence in 0..cpus * 2 {
                    let home = p.worker(sequence);
                    assert!(home < cpus);
                    if cpus > 1 { assert_ne!(home, owner); }
                    seen.insert(home);
                }
                assert_eq!(seen.len(), if cpus == 1 { 1 } else { cpus - 1 });
            }
        }
    }
    #[test]
    fn caller_reservations_and_shared_home_fallback_are_explicit() {
        let p=Placement::excluding(4, &[0,1], 1).unwrap();
        assert_eq!((0..4).map(|i|p.worker(i)).collect::<Vec<_>>(), [2,3,2,3]);
        assert_eq!(Placement::excluding(2, &[0,1], 1).unwrap().worker(9), 1);
        assert_eq!(Placement::excluding(8, &[0,3,7], 3).unwrap().worker(usize::MAX) < 8, true);
        assert!(Placement::excluding(2, &[2], 0).is_none());
    }
    #[test]
    fn invalid_topology_is_rejected() {
        for (cpus, owner) in [(0,0),(1,1),(2,2),(65,0)] {
            assert_eq!(Placement::new(cpus, owner), None);
        }
    }
    #[test]
    fn hybrid_topology_prefers_favored_p_cores_and_excludes_no_l3_lpe_cores() {
        // 6 P-cores (0..6, tier 3; cpu 2 & 3 are ITMT favored with highest_perf=84 vs 80),
        // 8 E-cores (6..14, tier 2, perf=56), 2 LP-E (14..16, tier 1, perf=32).
        let rank = |cpu: usize| match cpu {
            2 | 3 => (3u16 << 8) | 84,
            0..=5 => (3u16 << 8) | 80,
            6..=13 => (2u16 << 8) | 56,
            _ => (1u16 << 8) | 32,
        };
        // General worker pool excludes owner (0) and no-L3 LP-E (14, 15).
        let p = Placement::excluding_ranked(16, &[0], 0, rank).unwrap();
        let cycle: Vec<_> = (0..13).map(|n| p.worker(n)).collect();
        // Favored P-cores 2, 3 come first, then P-cores 1, 4, 5, then E-cores 6..13.
        assert_eq!(cycle, [2, 3, 1, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
        for n in 0..32 {
            assert!(p.worker(n) < 14);
        }
        assert_eq!(super::performance_cpu_count(16, |c| (rank(c) >> 8) as u8), 14);
        // Background services land on LP-E cores (14, 15) on hybrid topologies, and CPU 2 on homogeneous ones.
        assert_eq!(super::background_service_home(16, 0, 0, rank), 14);
        assert_eq!(super::background_service_home(16, 0, 1, rank), 15);
        assert_eq!(super::background_service_home(4, 0, 0, |_| 2u16 << 8), 2);
        assert_eq!(super::performance_cpu_count(4, |_| 2), 4);
        // Storage/NVMe IRQ home picks lowest-ranked non-favored P-core (5), separate from favored P-cores (2, 3), and background services (14, 15).
        assert_eq!(super::io_service_home(16, 0, rank), 5);
        assert_eq!(super::io_service_home(4, 0, |_| 2u16 << 8), 2);
        assert_eq!(super::io_service_home(4, 2, |_| 2u16 << 8), 1);
        assert_eq!(super::io_service_home(2, 0, |_| 2u16 << 8), 1);
        assert_eq!(super::io_service_home(1, 0, |_| 2u16 << 8), 0);
    }
}

#[cfg(test)]
mod creation_tests {
    use super::Creation;
    #[test]
    fn scoped_creation_restores_parent_without_affecting_peer_or_child() {
        let mut parent=Creation::default();let peer=Creation::default();
        let old=parent.exchange(Some(0),4).unwrap();
        assert_eq!(parent.home(),Some(0));assert_eq!(peer.home(),None);
        let nested=parent.exchange(Some(2),4).unwrap();
        assert_eq!(parent.exchange(Some(4),4),Err(()));assert_eq!(parent.home(),Some(2));
        parent.exchange(nested,4).unwrap();assert_eq!(parent.home(),Some(0));
        let child=Creation::default();assert_eq!(child.home(),None);
        parent.exchange(old,4).unwrap();assert_eq!(parent.home(),None);
    }
    #[test]
    fn migratable_and_one_shot_promote_stay_scoped_to_parent() {
        let mut parent = Creation::default();
        assert_eq!(parent.exchange_migratable(Some((0b1110, 1))), None);
        assert_eq!(parent.migratable(), Some((0b1110, 1)));
        assert_eq!(parent.exchange_migratable(None), Some((0b1110, 1)));
        assert_eq!(parent.migratable(), None);

        parent.arm_promote(3, 0b1110);
        assert_eq!(parent.take_promote_for(2), None);
        parent.exchange(Some(3), 4).unwrap();
        assert_eq!(parent.take_promote_for(3), Some(0b1110));
        assert_eq!(parent.take_promote_for(3), None);

        // Restoring creation_home away from the armed home clears a stale promotion.
        parent.arm_promote(3, 0b1110);
        parent.exchange(None, 4).unwrap();
        assert_eq!(parent.take_promote_for(3), None);
    }
}
