//! Caller-selected eligible homes over the discovered logical CPU topology.
#![forbid(unsafe_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placement { eligible: u64, count: usize }
impl Placement {
    /// Default policy: share the owner on one CPU, otherwise exclude it.
    pub(crate) fn new(cpus: usize, owner: usize) -> Option<Self> {
        Self::excluding(cpus, &[owner], owner)
    }
    /// Caller policy, independent of service names or fixed CPU roles. When all
    /// homes are reserved, cooperative execution may share the explicit fallback.
    /// The 64-bit ceiling matches WaitDomain; it is not the actual CPU count.
    pub(crate) fn excluding(cpus: usize, reserved: &[usize], fallback: usize) -> Option<Self> {
        if cpus == 0 || cpus > 64 || fallback >= cpus || reserved.iter().any(|id| *id >= cpus) {return None;}
        let mut eligible = u64::MAX >> (64 - cpus);
        for id in reserved {eligible &= !(1u64 << id);}
        if eligible == 0 {eligible = 1u64 << fallback;}
        Some(Self { eligible, count: eligible.count_ones() as usize })
    }
    pub(crate) fn worker(self, sequence: usize) -> usize {
        let mut bits = self.eligible;
        for _ in 0..sequence % self.count {bits &= bits - 1;}
        bits.trailing_zeros() as usize
    }
}
/// Keep the renderer away from the desktop owner. Prefer the last eligible
/// home so the first worker homes remain available for IO.
pub(crate) fn web_content_home(cpus: usize, owner: usize) -> Option<usize> {
    let placement = Placement::new(cpus, owner)?;
    Some(placement.worker(placement.count - 1))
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
