use aluminos_memory::{PAGE_SIZE, PhysAddr, PhysRange};
#[path = "../src/frames.rs"]
mod frames;
use frames::{FrameError, NumericFramePool};

fn range(start: u64, pages: u64) -> PhysRange {
    PhysRange::new(PhysAddr::new(start * PAGE_SIZE), pages * PAGE_SIZE).unwrap()
}

#[test]
fn live_leases_alignment_holes_and_reservations() {
    let pool = NumericFramePool::<16>::new(
        &[range(20, 4), range(1, 15)],
        &[range(5, 3), range(7, 2), range(0, 2), range(40, 2)],
    )
    .unwrap();
    let a = pool.allocate(2, 4).unwrap();
    let b = pool.allocate(3, 1).unwrap();
    assert_eq!(a.range(), range(12, 2));
    assert_eq!(b.range(), range(2, 3));
    assert!(!a.range().overlaps(b.range()));
    assert_eq!(pool.allocate(7, 1).err(), Some(FrameError::OutOfMemory));
    drop(a);
    drop(b);
    assert_eq!(pool.allocate(7, 1).unwrap().range(), range(9, 7));
}

#[test]
fn exhaustion_return_and_both_sided_coalescing() {
    let pool = NumericFramePool::<4>::new(&[range(0, 4)], &[]).unwrap();
    let a = pool.allocate(1, 1).unwrap();
    let b = pool.allocate(1, 1).unwrap();
    let c = pool.allocate(2, 1).unwrap();
    assert_eq!(pool.allocate(1, 1).err(), Some(FrameError::OutOfMemory));
    drop(a);
    drop(c);
    drop(b);
    assert_eq!(pool.allocate(4, 1).unwrap().range(), range(0, 4));
}

#[test]
fn metadata_preflight_preserves_state_and_drop_needs_no_slot() {
    let pool = NumericFramePool::<1>::new(&[range(1, 8)], &[]).unwrap();
    assert_eq!(pool.allocate(2, 4).err(), Some(FrameError::Capacity));
    let all = pool.allocate(8, 1).unwrap();
    drop(all);
    assert_eq!(pool.allocate(8, 1).unwrap().range(), range(1, 8));
    let pool = NumericFramePool::<3>::new(&[range(1, 8)], &[]).unwrap();
    let middle = pool.allocate(2, 4).unwrap();
    let left = pool.allocate(3, 1).unwrap();
    let right = pool.allocate(3, 1).unwrap();
    drop(middle);
    drop(left);
    drop(right);
    assert_eq!(pool.allocate(8, 1).unwrap().range(), range(1, 8));
}

#[test]
fn constructor_checks_final_capacity_overlap_and_reservation_union() {
    assert_eq!(
        NumericFramePool::<1>::new(&[range(0, 8)], &[range(2, 2)]).err(),
        Some(FrameError::Capacity)
    );
    assert_eq!(
        NumericFramePool::<4>::new(&[range(0, 8), range(7, 2)], &[]).err(),
        Some(FrameError::Overlap)
    );
    let pool = NumericFramePool::<1>::new(&[range(4, 4), range(0, 4)], &[]).unwrap();
    assert_eq!(pool.allocate(8, 1).unwrap().range(), range(0, 8));
    let pool = NumericFramePool::<0>::new(&[range(0, 8)], &[range(4, 4), range(0, 5)]).unwrap();
    assert_eq!(pool.allocate(1, 1).err(), Some(FrameError::OutOfMemory));
    assert!(NumericFramePool::<0>::new(&[], &[]).is_ok());
}

#[test]
fn invalid_requests_and_overflow_do_not_mutate() {
    let pool = NumericFramePool::<4>::new(&[range(0, 4)], &[]).unwrap();
    for (pages, alignment) in [(0, 1), (1, 0), (1, 3)] {
        assert_eq!(
            pool.allocate(pages, alignment).err(),
            Some(FrameError::InvalidRequest)
        );
    }
    assert_eq!(pool.allocate(u64::MAX, 1).err(), Some(FrameError::Overflow));
    assert_eq!(pool.allocate(1, 1 << 63).err(), Some(FrameError::Overflow));
    assert_eq!(pool.allocate(4, 1).unwrap().range(), range(0, 4));
    let top = u64::MAX / PAGE_SIZE;
    let pool = NumericFramePool::<2>::new(&[range(top - 1, 1)], &[]).unwrap();
    assert_eq!(pool.allocate(1, 4).err(), Some(FrameError::OutOfMemory));
    assert_eq!(pool.allocate(1, 1).unwrap().range(), range(top - 1, 1));
}

#[test]
fn retained_lease_is_never_reissued_and_scan_skips_metadata_expensive_fit() {
    let pool = NumericFramePool::<2>::new(&[range(0, 4), range(8, 1)], &[]).unwrap();
    let retained = pool.allocate(1, 1).unwrap().retain();
    assert_eq!(retained, range(8, 1));
    assert_eq!(pool.allocate(1, 1).err(), Some(FrameError::Capacity));
    let rest = pool.allocate(4, 1).unwrap();
    drop(rest);
    assert_eq!(pool.allocate(4, 1).unwrap().range(), range(0, 4));
}

#[test]
fn every_drop_order_at_full_metadata_capacity_recovers_the_whole_run() {
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                for d in 0..4 {
                    let order = [a, b, c, d];
                    if (0..4).any(|i| order[..i].contains(&order[i])) {
                        continue;
                    }
                    let pool = NumericFramePool::<4>::new(&[range(0, 4)], &[]).unwrap();
                    let mut leases =
                        core::array::from_fn::<_, 4, _>(|_| Some(pool.allocate(1, 1).unwrap()));
                    for index in order {
                        drop(leases[index].take());
                    }
                    assert_eq!(pool.allocate(4, 1).unwrap().range(), range(0, 4));
                }
            }
        }
    }
}

#[test]
fn memory_backed_metadata_preserves_live_indices_beyond_former_extent_limit() {
    let pool=NumericFramePool::<0>::memory_backed(&[range(1,4096)],&[range(3000,2)]).unwrap();
    let baseline=pool.availability();
    pool.reserve_extent_slots(128).unwrap();
    assert_eq!(pool.availability(),baseline);
    let mut leases=(0..1500).map(|_|Some(pool.allocate(1,1).unwrap())).collect::<Vec<_>>();
    for (index,lease) in leases.iter().enumerate() {assert_eq!(lease.as_ref().unwrap().range(),range(index as u64+1,1));}
    // Punch separated holes; old leases remain authentic across repeated growth.
    for index in (0..1500).step_by(2) {drop(leases[index].take());}
    let replacements=(0..750).map(|_|pool.allocate(1,1).unwrap()).collect::<Vec<_>>();
    for (index,lease) in replacements.iter().enumerate() {assert_eq!(lease.range(),range(index as u64*2+1,1));}
    assert_eq!(pool.allocate(u64::MAX,1).err(),Some(FrameError::Overflow));
    for index in (1..1500).step_by(2) {assert_eq!(leases[index].as_ref().unwrap().range(),range(index as u64+1,1));}
    drop(leases);drop(replacements);
    assert_eq!(pool.availability(),(2,4094,2999));
    assert_eq!(pool.allocate(2999,1).unwrap().range(),range(1,2999));
    assert_eq!(pool.allocate(4095,1).err(),Some(FrameError::OutOfMemory));
}

#[test]
fn memory_backed_boot_islands_and_retained_leases_stay_excluded() {
    let islands=(0..700).map(|i|range(2*i+1,1)).collect::<Vec<_>>();
    let pool=NumericFramePool::<0>::memory_backed(&islands,&[range(5,1)]).unwrap();
    let retained=pool.allocate(1,1).unwrap().retain();assert_eq!(retained,range(1,1));
    let leases=(0..698).map(|_|pool.allocate(1,1).unwrap()).collect::<Vec<_>>();
    assert!(leases.iter().all(|lease|!lease.range().overlaps(retained)&&!lease.range().overlaps(range(5,1))));
    assert_eq!(pool.allocate(1,1).err(),Some(FrameError::OutOfMemory));
    drop(leases);
    assert_eq!(pool.availability(),(699,698,1));
}

#[test]
fn budget_excludes_reservations_and_tracks_owned_leases() {
    let pool = NumericFramePool::<16>::new(&[range(1, 15), range(32, 8)], &[range(4, 3)]).unwrap();
    assert_eq!(pool.memory_budget(), (20 * PAGE_SIZE, 20 * PAGE_SIZE));
    let a = pool.allocate(4, 4).unwrap();
    let b = pool.allocate(2, 1).unwrap();
    assert_eq!(pool.memory_budget(), (20 * PAGE_SIZE, 14 * PAGE_SIZE));
    assert_eq!(pool.allocate(100, 1).err(), Some(FrameError::OutOfMemory));
    assert_eq!(pool.memory_budget(), (20 * PAGE_SIZE, 14 * PAGE_SIZE));
    drop(a);
    assert_eq!(pool.memory_budget(), (20 * PAGE_SIZE, 18 * PAGE_SIZE));
    drop(b);
    assert_eq!(pool.memory_budget(), (20 * PAGE_SIZE, 20 * PAGE_SIZE));
}

#[test]
fn split_leases_reclaim_only_the_released_subrange() {
    for order in [[0,1,2],[2,1,0],[1,0,2],[1,2,0]] {
        let pool=NumericFramePool::<8>::new(&[range(1,16)],&[]).unwrap();
        let mut prefix=pool.allocate(16,1).unwrap();
        let mut middle=prefix.split_off(4).unwrap();
        let suffix=middle.split_off(6).unwrap();
        assert_eq!(prefix.range(),range(1,4));
        assert_eq!(middle.range(),range(5,6));
        assert_eq!(suffix.range(),range(11,6));
        assert_eq!(pool.availability().1,0);
        let mut parts=[Some(prefix),Some(middle),Some(suffix)];
        let mut free=0;
        for index in order {
            let part=parts[index].take().unwrap();
            let expected=part.range();free+=expected.page_count();drop(part);
            assert_eq!(pool.availability().1,free);
            let temporary=pool.allocate(expected.page_count(),1).unwrap();
            for live in parts.iter().flatten() { assert!(!temporary.range().overlaps(live.range())); }
            drop(temporary);
        }
        assert_eq!(pool.availability(),(1,16,16));
    }
}
#[test]
fn failed_split_preserves_the_original_lease() {
    let pool=NumericFramePool::<1>::new(&[range(0,8)],&[]).unwrap();
    let mut owner=pool.allocate(8,1).unwrap();
    for at in [0,8,u64::MAX] { assert_eq!(owner.split_off(at).err(),Some(FrameError::InvalidRequest)); }
    assert_eq!(owner.split_off(4).err(),Some(FrameError::Capacity));
    assert_eq!(owner.range(),range(0,8));
    assert_eq!(pool.availability().1,0);
    drop(owner);assert_eq!(pool.availability(),(1,8,8));
}
