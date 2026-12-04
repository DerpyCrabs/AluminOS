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
        Self::excluding_ranked(cpus, reserved, fallback, |_| 2)
    }
    /// Tier-aware worker placement. Prefers higher architectural performance
    /// tiers (P-cores before E-cores) and excludes no-L3 low-power cores
    /// (tier <= 1) from the general worker pool when L3-backed cores exist.
    pub(crate) fn excluding_ranked(
        cpus: usize,
        reserved: &[usize],
        fallback: usize,
        tier_of: impl Fn(usize) -> u8,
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
            max_tier = max_tier.max(tier_of(cpu));
        }
        if max_tier >= 2 {
            let mut filtered = 0u64;
            let mut bits = eligible;
            while bits != 0 {
                let cpu = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if tier_of(cpu) >= 2 {
                    filtered |= 1u64 << cpu;
                }
            }
            if filtered != 0 {
                eligible = filtered;
            }
        }
        let mut homes = [0u8; 64];
        let mut count = 0usize;
        for target_tier in (0..=max_tier).rev() {
            let mut bits = eligible;
            while bits != 0 {
                let cpu = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if tier_of(cpu) == target_tier {
                    homes[count] = cpu as u8;
                    count += 1;
                }
            }
        }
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
    web_content_home_ranked(cpus, owner, |_| 2)
}
/// Tier-aware renderer home: pick the last eligible CPU in the highest
/// available performance tier so foreground rendering gets a fast L3-backed
/// core while leaving the first fast cores free for IO and application tasks.
pub(crate) fn web_content_home_ranked(
    cpus: usize,
    owner: usize,
    tier_of: impl Fn(usize) -> u8,
) -> Option<usize> {
    let placement = Placement::excluding_ranked(cpus, &[owner], owner, &tier_of)?;
    let max_tier = tier_of(placement.worker(0));
    let mut chosen = placement.worker(0);
    for i in 0..placement.count {
        let cpu = placement.worker(i);
        if tier_of(cpu) == max_tier {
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

/// Pick the least-loaded eligible CPU for a Win64 worker thread.
/// Prefers lower live worker load first, then higher architectural tier
/// (P-core > E-core > LP-E), then non-owner before owner, then lower CPU index.
/// The main thread's home carries a +1 base load so it stays dedicated until
/// all other eligible CPUs have a worker. When `allow_owner` is true (normal
/// desktop / CPU compute mode), the owner CPU (e.g., 6th P-core) is eligible
/// after non-owner cores of the same tier; during exclusive fullscreen scanout
/// `allow_owner` is false so CPU 0 stays free for display/GPU/input interrupts.
/// When `allow_lpe` is false, no-L3 LP-E cores (tier <= 1) are excluded
/// whenever L3-backed eligible cores exist.
pub(crate) fn pick_least_loaded_worker(
    cpus: usize,
    owner: usize,
    main_home: usize,
    allow_owner: bool,
    allow_lpe: bool,
    tier_of: impl Fn(usize) -> u8,
    load_of: impl Fn(usize) -> u32,
) -> Option<usize> {
    if cpus == 0 || cpus > 64 {
        return None;
    }
    let has_l3 = (0..cpus).any(|c| (cpus == 1 || allow_owner || c != owner) && tier_of(c) >= 2);
    let mut best: Option<(u32, u8, bool, usize)> = None;
    for cpu in 0..cpus {
        if cpus > 1 && !allow_owner && cpu == owner {
            continue;
        }
        let tier = tier_of(cpu);
        if !allow_lpe && has_l3 && tier < 2 {
            continue;
        }
        let is_owner = cpu == owner;
        let eff_load = load_of(cpu).saturating_add(u32::from(cpu == main_home));
        let better = match best {
            None => true,
            Some((best_load, best_tier, best_owner, best_cpu)) => {
                eff_load < best_load
                    || (eff_load == best_load
                        && (tier > best_tier
                            || (tier == best_tier
                                && ((!is_owner && best_owner)
                                    || (is_owner == best_owner && cpu < best_cpu)))))
            }
        };
        if better {
            best = Some((eff_load, tier, is_owner, cpu));
        }
    }
    best.map(|(_, _, _, cpu)| cpu)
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
    fn hybrid_topology_prefers_p_cores_and_excludes_no_l3_lpe_cores() {
        // 6 P-cores (0..6, tier 3), 8 E-cores (6..14, tier 2), 2 LP-E (14..16, tier 1)
        let tier = |cpu: usize| if cpu < 6 { 3 } else if cpu < 14 { 2 } else { 1 };
        // WebContent must land on last P-core (cpu 5), never LP-E cpu 15.
        let web = super::web_content_home_ranked(16, 0, tier).unwrap();
        assert_eq!(web, 5);
        // General worker pool excludes owner (0), web (5), and no-L3 LP-E (14, 15).
        let p = Placement::excluding_ranked(16, &[0, web], 0, tier).unwrap();
        let cycle: Vec<_> = (0..12).map(|n| p.worker(n)).collect();
        assert_eq!(cycle, [1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13]);
        // First 4 workers are P-cores, and LP-E cores never appear.
        for n in 0..32 {
            assert!(p.worker(n) < 14);
        }
        assert_eq!(super::performance_cpu_count(16, tier), 14);
        // Homogeneous systems preserve exact existing behavior.
        assert_eq!(super::web_content_home_ranked(4, 0, |_| 2), Some(3));
        assert_eq!(super::performance_cpu_count(4, |_| 2), 4);
    }
    #[test]
    fn least_loaded_win64_placement_uses_l3_tiers_without_collisions() {
        let tier = |cpu: usize| if cpu < 6 { 3 } else if cpu < 14 { 2 } else { 1 };
        let mut loads = [0u32; 16];
        let mut assigned = Vec::new();
        // Normal CPU mode (allow_owner=true, allow_lpe=false): main thread runs on CPU 1;
        // 13 workers fill non-owner P-cores 2..5, then owner P-core 0, then E-cores 6..13.
        for _ in 0..13 {
            let cpu = super::pick_least_loaded_worker(16, 0, 1, true, false, tier, |c| loads[c]).unwrap();
            loads[cpu] += 1;
            assigned.push(cpu);
        }
        assert_eq!(assigned, [2, 3, 4, 5, 0, 6, 7, 8, 9, 10, 11, 12, 13]);
        // When a P-core worker exits (cpu 3), the next spawned worker reclaims cpu 3 immediately.
        loads[3] -= 1;
        assert_eq!(super::pick_least_loaded_worker(16, 0, 1, true, false, tier, |c| loads[c]), Some(3));
        loads[3] += 1;
        // 14th worker picks main_home P-core 1, never LP-E when allow_lpe=false.
        assert_eq!(super::pick_least_loaded_worker(16, 0, 1, true, false, tier, |c| loads[c]), Some(1));
        // Exclusive fullscreen GPU mode (allow_owner=false, allow_lpe=false) keeps CPU 0 free.
        let mut gpu_loads = [0u32; 16];
        let mut gpu_assigned = Vec::new();
        for _ in 0..12 {
            let cpu = super::pick_least_loaded_worker(16, 0, 1, false, false, tier, |c| gpu_loads[c]).unwrap();
            gpu_loads[cpu] += 1;
            gpu_assigned.push(cpu);
        }
        assert_eq!(gpu_assigned, [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
        assert_eq!(super::pick_least_loaded_worker(16, 0, 1, false, false, tier, |c| gpu_loads[c]), Some(1));
        // With allow_lpe=true, LP-E cores 14..15 are used before oversubscribing.
        assert_eq!(super::pick_least_loaded_worker(16, 0, 1, true, true, tier, |c| loads[c]), Some(14));
        loads[14] += 1;
        assert_eq!(super::pick_least_loaded_worker(16, 0, 1, true, true, tier, |c| loads[c]), Some(15));
        loads[15] += 1;
        assert_eq!(super::pick_least_loaded_worker(16, 0, 1, true, true, tier, |c| loads[c]), Some(1));
        assert_eq!(super::pick_least_loaded_worker(1, 0, 0, false, true, |_| 2, |_| 0), Some(0));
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
