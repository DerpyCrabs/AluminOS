//! Actual numeric ownership under simultaneous producers and cross-thread drop.
//! These hosted tests supplement, not replace, the four-CPU guest memory gate.
use aluminos_memory::{PhysAddr, PhysRange, PAGE_SIZE, frames::NumericFramePool};
use std::sync::{Barrier, mpsc::sync_channel};

#[test]
fn four_producers_keep_disjoint_leases_and_reclaim_on_another_thread() {
    let pool=NumericFramePool::<256>::new(&[PhysRange::new(PhysAddr::new(PAGE_SIZE),1024*PAGE_SIZE).unwrap()],&[]).unwrap();
    let initial=pool.availability();
    let barrier=Barrier::new(5);
    let (tx,rx)=sync_channel(4);
    std::thread::scope(|scope| {
        for cpu in 0..4 {
            let tx=tx.clone();let pool=&pool;let barrier=&barrier;
            scope.spawn(move || {
                for round in 0..256 {
                    let mut leases=Vec::new();
                    for item in 0..16 {
                        let pages=1+(cpu+round+item)%8;
                        leases.push(pool.allocate(pages,1<<((cpu+item)%4)).unwrap());
                    }
                    // Transfer ownership itself; the consumer drops all leases
                    // from a different host thread than their allocating producer.
                    tx.send(leases).unwrap();
                    barrier.wait();
                    barrier.wait();
                }
            });
        }
        for _ in 0..256 {
            let owners: Vec<_>=(0..4).map(|_|rx.recv().unwrap()).collect();
            let mut ranges: Vec<_>=owners.iter().flatten().map(|lease|lease.range()).collect();
            ranges.sort_by_key(|range|range.start().get());
            assert_eq!(ranges.len(),64);
            for pair in ranges.windows(2) {assert!(!pair[0].overlaps(pair[1]));}
            let live: u64=ranges.iter().map(|range|range.page_count()).sum();
            assert_eq!(pool.availability().1+live,initial.1);
            barrier.wait();
            drop(owners);
            assert_eq!(pool.availability(),initial);
            barrier.wait();
        }
    });
    assert_eq!(pool.availability(),initial);
}

#[test]
fn memory_backed_growth_keeps_concurrent_owners_disjoint() {
    let pool=NumericFramePool::<0>::memory_backed(&[PhysRange::new(PhysAddr::new(PAGE_SIZE),4096*PAGE_SIZE).unwrap()],&[]).unwrap();
    let barrier=Barrier::new(5);let (tx,rx)=sync_channel(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let pool=&pool;let barrier=&barrier;let tx=tx.clone();
            scope.spawn(move || {
                let leases=(0..300).map(|_|pool.allocate(1,1).unwrap()).collect::<Vec<_>>();
                tx.send(leases).unwrap();barrier.wait();barrier.wait();
            });
        }
        let owners=(0..4).map(|_|rx.recv().unwrap()).collect::<Vec<_>>();
        let mut ranges=owners.iter().flatten().map(|lease|lease.range()).collect::<Vec<_>>();ranges.sort_by_key(|range|range.start());
        assert_eq!(ranges.len(),1200);
        for pair in ranges.windows(2) {assert!(!pair[0].overlaps(pair[1]));}
        assert_eq!(pool.availability().1,4096-1200);barrier.wait();
        drop(owners);assert_eq!(pool.availability(),(1,4096,4096));barrier.wait();
    });
}
