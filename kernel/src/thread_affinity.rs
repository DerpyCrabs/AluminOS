//! Caller-selected eligible homes over the discovered logical CPU topology.
#![forbid(unsafe_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placement { homes: [u8; 64], count: usize }
impl Placement {
    /// Default policy: share the owner on one CPU, otherwise exclude it.
    pub(crate) fn new(cpus: usize, owner: usize) -> Option<Self> {
        Self::excluding(cpus, &[owner], owner)
    }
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
/// Keep the renderer away from the desktop owner. Prefer the last eligible
/// home so the first worker homes remain available for IO.
#[cfg(test)]
pub(crate) fn web_content_home(cpus: usize, owner: usize) -> Option<usize> {
    web_content_home_ranked(cpus, owner, |_| 2u16 << 8)
}
/// Rank-aware renderer home: on hybrid SoCs with L3-backed efficiency cores
/// (tier 2) alongside P-cores (tier 3), place background browser rendering on
/// the last L3-backed E-core so page JS/layout stays fast (avoiding no-L3 LP-E
/// timeouts) while leaving all non-owner P-cores 100% free for foreground tasks.
/// On homogeneous topologies, pick the last eligible CPU in the highest tier.
pub(crate) fn web_content_home_ranked(
    cpus: usize,
    owner: usize,
    rank_of: impl Fn(usize) -> u16,
) -> Option<usize> {
    let placement = Placement::excluding_ranked(cpus, &[owner], owner, &rank_of)?;
    let max_tier = (rank_of(placement.worker(0)) >> 8) as u8;
    // Prefer the last tier-2 L3 E-core when tier-3 P-cores also exist.
    if max_tier >= 3 {
        let mut e_choice = None;
        for i in 0..placement.count {
            let cpu = placement.worker(i);
            if (rank_of(cpu) >> 8) as u8 == 2 {
                e_choice = Some(cpu);
            }
        }
        if let Some(cpu) = e_choice {
            return Some(cpu);
        }
    }
    let mut chosen = placement.worker(0);
    for i in 0..placement.count {
        let cpu = placement.worker(i);
        if (rank_of(cpu) >> 8) as u8 == max_tier {
            chosen = cpu;
        }
    }
    Some(chosen)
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
    } else if cpus > 2 {
        2
    } else {
        cpus.saturating_sub(1)
    }
}

/// Pick the least-loaded eligible CPU for a Win64 worker thread.
/// Pick the least-loaded eligible worker CPU for a Win64 thread pool.
/// Prefers lower effective live load first (with `main_home` carrying +1 base
/// load so an (N-1)-worker pool + active main thread spans all N L3 cores 1:1),
/// then least-recently-assigned (`seq_of`) among tied loaded cores so an
/// N-worker pool whose main thread parks places worker #N on `main_home`
/// instead of colliding on another core. At zero load, prefers non-owner cores
/// before owner CPU 0, then higher composite rank `(tier << 8) | highest_perf`.
pub(crate) fn pick_least_loaded_worker_lru(
    cpus: usize,
    owner: usize,
    main_home: usize,
    allow_owner: bool,
    allow_lpe: bool,
    rank_of: impl Fn(usize) -> u16,
    load_of: impl Fn(usize) -> u32,
    seq_of: impl Fn(usize) -> u64,
) -> Option<usize> {
    if cpus == 0 || cpus > 64 {
        return None;
    }
    let has_l3 = (0..cpus)
        .any(|c| (cpus == 1 || allow_owner || c != owner) && (rank_of(c) >> 8) as u8 >= 2);
    let mut best: Option<(u32, bool, u64, u16, usize)> = None;
    for cpu in 0..cpus {
        if cpus > 1 && !allow_owner && cpu == owner {
            continue;
        }
        let rank = rank_of(cpu);
        let tier = (rank >> 8) as u8;
        if !allow_lpe && has_l3 && tier < 2 {
            continue;
        }
        let is_owner = cpu == owner;
        let eff_load = load_of(cpu).saturating_add(u32::from(cpu == main_home));
        // Keep owner CPU 0 last among empty cores so small pools don't contend
        // with OS/browser/network work; once all cores are occupied (eff_load > 0),
        // pick the least-recently-assigned core first so new N-worker bursts
        // span all N distinct cores 1:1 regardless of earlier idle helper threads.
        let owner_penalty = eff_load == 0 && is_owner;
        let seq = if eff_load == 0 { 0 } else { seq_of(cpu) };
        let better = match best {
            None => true,
            Some((b_load, b_owner, b_seq, b_rank, b_cpu)) => {
                (eff_load, owner_penalty, seq, core::cmp::Reverse(rank), cpu)
                    < (b_load, b_owner, b_seq, core::cmp::Reverse(b_rank), b_cpu)
            }
        };
        if better {
            best = Some((eff_load, owner_penalty, seq, rank, cpu));
        }
    }
    best.map(|(_, _, _, _, cpu)| cpu)
}

/// Per-parent creation policy. Changing it never migrates a running task and
/// does not change another parent's policy. New children start with no override.
#[derive(Clone,Copy,Default)]
pub(crate) struct Creation { home:Option<usize> }
impl Creation {
    pub(crate) fn home(self)->Option<usize>{self.home}
    pub(crate) fn exchange(&mut self,home:Option<usize>,cpus:usize)->Result<Option<usize>,()> {
        if cpus==0 || home.is_some_and(|h|h>=cpus){return Err(())}
        Ok(core::mem::replace(&mut self.home,home))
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
    fn web_content_uses_a_secondary_home_when_available() {
        assert_eq!(super::web_content_home(1, 0), Some(0));
        assert_eq!(super::web_content_home(2, 0), Some(1));
        assert_eq!(super::web_content_home(4, 0), Some(3));
        assert_eq!(super::web_content_home(4, 3), Some(2));
        assert_eq!(super::web_content_home(0, 0), None);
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
        // On hybrid SoCs with P+E cores, WebContent lands on the last L3 E-core
        // (cpu 13), keeping all 5 non-owner P-cores free while avoiding slow no-L3 LP-E.
        let web = super::web_content_home_ranked(16, 0, rank).unwrap();
        assert_eq!(web, 13);
        // General worker pool excludes owner (0), web (13), and no-L3 LP-E (14, 15).
        let p = Placement::excluding_ranked(16, &[0, web], 0, rank).unwrap();
        let cycle: Vec<_> = (0..12).map(|n| p.worker(n)).collect();
        // Favored P-cores 2, 3 come first, then P-cores 1, 4, 5, then E-cores 6..12.
        assert_eq!(cycle, [2, 3, 1, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        for n in 0..32 {
            assert!(p.worker(n) < 14);
        }
        assert_eq!(super::performance_cpu_count(16, |c| (rank(c) >> 8) as u8), 14);
        // Background services land on LP-E cores (14, 15) on hybrid topologies, and CPU 2 on homogeneous ones.
        assert_eq!(super::background_service_home(16, 0, 0, rank), 14);
        assert_eq!(super::background_service_home(16, 0, 1, rank), 15);
        assert_eq!(super::background_service_home(4, 0, 0, |_| 2u16 << 8), 2);
        // Homogeneous systems preserve exact existing behavior.
        assert_eq!(super::web_content_home_ranked(4, 0, |_| 2u16 << 8), Some(3));
        assert_eq!(super::performance_cpu_count(4, |_| 2), 4);
    }
    #[test]
    fn least_loaded_win64_placement_uses_favored_l3_tiers_and_cpu0_last() {
        let rank = |cpu: usize| match cpu {
            2 | 3 => (3u16 << 8) | 84,
            0..=5 => (3u16 << 8) | 80,
            6..=13 => (2u16 << 8) | 56,
            _ => (1u16 << 8) | 32,
        };
        let mut loads = [0u32; 16];
        let mut seqs = [0u64; 16];
        seqs[2] = 1;
        let mut next_seq = 2u64;
        let mut assigned = Vec::new();
        // Main thread runs on favored P-core 2; 13 workers fill favored P-core 3,
        // sibling P-cores 1, 4, 5, E-cores 6..13, and owner CPU 0 LAST.
        for _ in 0..13 {
            let cpu = super::pick_least_loaded_worker_lru(16, 0, 2, true, false, rank, |c| loads[c], |c| seqs[c]).unwrap();
            loads[cpu] += 1;
            seqs[cpu] = next_seq;
            next_seq += 1;
            assigned.push(cpu);
        }
        assert_eq!(assigned, [3, 1, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 0]);
        // When a favored P-core worker exits (cpu 3), the next spawned worker reclaims cpu 3 immediately.
        loads[3] -= 1;
        assert_eq!(super::pick_least_loaded_worker_lru(16, 0, 2, true, false, rank, |c| loads[c], |c| seqs[c]), Some(3));
        loads[3] += 1;
        // 14th worker picks main_home favored P-core 2 (oldest seq=1), never LP-E when allow_lpe=false.
        assert_eq!(super::pick_least_loaded_worker_lru(16, 0, 2, true, false, rank, |c| loads[c], |c| seqs[c]), Some(2));
        // Even after 16 background helpers are already resident, a new 14-worker compute
        // pool spans ALL 14 L3 cores 1-to-1 (never leaving CPU 0 or main_home idle).
        for _ in 0..3 {
            let cpu = super::pick_least_loaded_worker_lru(16, 0, 2, true, false, rank, |c| loads[c], |c| seqs[c]).unwrap();
            loads[cpu] += 1;
            seqs[cpu] = next_seq;
            next_seq += 1;
        }
        let mut pool14 = Vec::new();
        for _ in 0..14 {
            let cpu = super::pick_least_loaded_worker_lru(16, 0, 2, true, false, rank, |c| loads[c], |c| seqs[c]).unwrap();
            loads[cpu] += 1;
            seqs[cpu] = next_seq;
            next_seq += 1;
            pool14.push(cpu);
        }
        pool14.sort_unstable();
        assert_eq!(pool14, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
        // Exclusive fullscreen GPU mode (allow_owner=false, allow_lpe=false) keeps CPU 0 free.
        let mut gpu_loads = [0u32; 16];
        let mut gpu_seqs = [0u64; 16];
        gpu_seqs[2] = 1;
        let mut gpu_next = 2u64;
        let mut gpu_assigned = Vec::new();
        for _ in 0..12 {
            let cpu = super::pick_least_loaded_worker_lru(16, 0, 2, false, false, rank, |c| gpu_loads[c], |c| gpu_seqs[c]).unwrap();
            gpu_loads[cpu] += 1;
            gpu_seqs[cpu] = gpu_next;
            gpu_next += 1;
            gpu_assigned.push(cpu);
        }
        assert_eq!(gpu_assigned, [3, 1, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
        assert_eq!(super::pick_least_loaded_worker_lru(16, 0, 2, false, false, rank, |c| gpu_loads[c], |c| gpu_seqs[c]), Some(2));
        // With allow_lpe=true, LP-E cores 14..15 are used before oversubscribing.
        let mut lpe_loads = [0u32; 16];
        let mut lpe_seqs = [0u64; 16];
        lpe_seqs[2] = 1;
        for c in 0..14 {
            if c != 2 { lpe_loads[c] = 1; lpe_seqs[c] = 2 + c as u64; }
        }
        assert_eq!(super::pick_least_loaded_worker_lru(16, 0, 2, true, true, rank, |c| lpe_loads[c], |c| lpe_seqs[c]), Some(14));
        lpe_loads[14] += 1;
        lpe_seqs[14] = 20;
        assert_eq!(super::pick_least_loaded_worker_lru(16, 0, 2, true, true, rank, |c| lpe_loads[c], |c| lpe_seqs[c]), Some(15));
        lpe_loads[15] += 1;
        lpe_seqs[15] = 21;
        assert_eq!(super::pick_least_loaded_worker_lru(16, 0, 2, true, true, rank, |c| lpe_loads[c], |c| lpe_seqs[c]), Some(2));
        assert_eq!(super::pick_least_loaded_worker_lru(1, 0, 0, false, true, |_| 2u16 << 8, |_| 0, |_| 0), Some(0));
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
}
