use aluminos_block::{
    cache::Cache,
    sched::{Policy, Scheduler},
    BlockDevice, Completion, Error, Geometry, IoClass, SECTOR_BYTES,
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OpKind {
    Read,
    Write,
    WriteFua,
    Flush,
}

#[derive(Clone, Debug)]
struct Flight {
    kind: OpKind,
    sector: u64,
    sectors: u32,
    class: IoClass,
    ready_at_ns: u64,
    completion: Completion,
}

struct SimState {
    now_ns: u64,
    depth: usize,
    max_transfer: u32,
    read_latency_ns: u64,
    write_latency_ns: u64,
    flush_latency_ns: u64,
    reverse_completion: bool,
    volatile: Vec<u8>,
    stable: Vec<u8>,
    in_flight: VecDeque<Flight>,
    in_flight_classes: [usize; 4],
    peak_in_flight_classes: [usize; 4],
    peak_total_in_flight: usize,
    submitted_ops: Vec<(OpKind, IoClass, u64, u32)>,
    fua_writes: usize,
    flushes: usize,
    read_during_flush: usize,
    fail: Option<Error>,
}

impl SimState {
    fn new(sectors: usize, depth: usize) -> Rc<RefCell<Self>> {
        let bytes = vec![0u8; sectors * SECTOR_BYTES];
        Rc::new(RefCell::new(Self {
            now_ns: 0,
            depth,
            max_transfer: 64,
            read_latency_ns: 100_000,
            write_latency_ns: 200_000,
            flush_latency_ns: 300_000,
            reverse_completion: false,
            volatile: bytes.clone(),
            stable: bytes,
            in_flight: VecDeque::new(),
            in_flight_classes: [0; 4],
            peak_in_flight_classes: [0; 4],
            peak_total_in_flight: 0,
            submitted_ops: Vec::new(),
            fua_writes: 0,
            flushes: 0,
            read_during_flush: 0,
            fail: None,
        }))
    }
}

struct SimDevice {
    state: Rc<RefCell<SimState>>,
    class: IoClass,
}

impl SimDevice {
    fn new(state: Rc<RefCell<SimState>>) -> Self {
        Self {
            state,
            class: IoClass::Demand,
        }
    }

    fn overlap(a_start: u64, a_n: u32, b_start: u64, b_n: u32) -> bool {
        a_start < b_start + u64::from(b_n) && b_start < a_start + u64::from(a_n)
    }
}

impl BlockDevice for SimDevice {
    fn geometry(&self) -> Geometry {
        Geometry {
            sectors: (self.state.borrow().volatile.len() / SECTOR_BYTES) as u64,
            read_only: false,
        }
    }
    fn queue_depth(&self) -> usize {
        self.state.borrow().depth
    }
    fn max_transfer_sectors(&self) -> u32 {
        self.state.borrow().max_transfer
    }
    fn supports_flush(&self) -> bool {
        true
    }
    fn supports_fua(&self) -> bool {
        true
    }
    fn set_io_class(&mut self, class: IoClass) {
        self.class = class;
    }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error> {
        let mut s = self.state.borrow_mut();
        if let Some(err) = s.fail {
            return Err(err);
        }
        assert!(s.in_flight.len() < s.depth, "transport depth exceeded");
        let mut saw_flush = false;
        for f in &s.in_flight {
            if f.kind != OpKind::Flush {
                assert!(
                    !Self::overlap(sector, sectors, f.sector, f.sectors),
                    "RAW/overlap violation at transport: read {:?} vs {:?}",
                    (sector, sectors),
                    (f.kind, f.sector, f.sectors)
                );
            } else {
                saw_flush = true;
            }
        }
        if saw_flush {
            s.read_during_flush += 1;
        }
        let off = sector as usize * SECTOR_BYTES;
        let len = sectors as usize * SECTOR_BYTES;
        let data = s.volatile[off..off + len].to_vec();
        let ready_at = s.now_ns + s.read_latency_ns;
        let class = self.class;
        s.in_flight.push_back(Flight {
            kind: OpKind::Read,
            sector,
            sectors,
            class,
            ready_at_ns: ready_at,
            completion: Completion::Read {
                sector,
                data: data.into(),
            },
        });
        s.in_flight_classes[class as usize] += 1;
        s.peak_in_flight_classes[class as usize] =
            s.peak_in_flight_classes[class as usize].max(s.in_flight_classes[class as usize]);
        s.peak_total_in_flight = s.peak_total_in_flight.max(s.in_flight.len());
        s.submitted_ops.push((OpKind::Read, class, sector, sectors));
        Ok(())
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.submit_write(sector, data, false)
    }
    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.submit_write(sector, data, true)
    }
    fn try_flush(&mut self) -> Result<(), Error> {
        let mut s = self.state.borrow_mut();
        if let Some(err) = s.fail {
            return Err(err);
        }
        assert!(s.in_flight.len() < s.depth);
        for f in &s.in_flight {
            assert!(
                f.kind == OpKind::Read,
                "C1 violation: flush submitted while {:?} in flight",
                f.kind
            );
        }
        s.stable = s.volatile.clone();
        s.flushes += 1;
        let ready_at = s.now_ns + s.flush_latency_ns;
        let class = self.class;
        s.in_flight.push_back(Flight {
            kind: OpKind::Flush,
            sector: 0,
            sectors: 0,
            class,
            ready_at_ns: ready_at,
            completion: Completion::Flush,
        });
        s.in_flight_classes[class as usize] += 1;
        s.peak_in_flight_classes[class as usize] =
            s.peak_in_flight_classes[class as usize].max(s.in_flight_classes[class as usize]);
        s.peak_total_in_flight = s.peak_total_in_flight.max(s.in_flight.len());
        s.submitted_ops.push((OpKind::Flush, class, 0, 0));
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<Completion>, Error> {
        let mut s = self.state.borrow_mut();
        if let Some(err) = s.fail {
            return Err(err);
        }
        let now = s.now_ns;
        let pos = if s.reverse_completion {
            s.in_flight.iter().rposition(|f| f.ready_at_ns <= now)
        } else {
            s.in_flight.iter().position(|f| f.ready_at_ns <= now)
        };
        let Some(idx) = pos else {
            return Ok(None);
        };
        let f = s.in_flight.remove(idx).unwrap();
        s.in_flight_classes[f.class as usize] -= 1;
        Ok(Some(f.completion))
    }
    fn prepare_wait(&mut self) -> Result<bool, Error> {
        let s = self.state.borrow();
        if let Some(err) = s.fail {
            return Err(err);
        }
        Ok(s.in_flight.iter().any(|f| f.ready_at_ns <= s.now_ns))
    }
}

impl SimDevice {
    fn submit_write(&mut self, sector: u64, data: &[u8], fua: bool) -> Result<(), Error> {
        let mut s = self.state.borrow_mut();
        if let Some(err) = s.fail {
            return Err(err);
        }
        let sectors = (data.len() / SECTOR_BYTES) as u32;
        assert!(s.in_flight.len() < s.depth, "transport depth exceeded");
        for f in &s.in_flight {
            assert!(f.kind != OpKind::Flush, "write submitted during pending flush");
            assert!(
                !Self::overlap(sector, sectors, f.sector, f.sectors),
                "WAR/WAW violation at transport: write {:?} vs {:?}",
                (sector, sectors),
                (f.kind, f.sector, f.sectors)
            );
        }
        let off = sector as usize * SECTOR_BYTES;
        s.volatile[off..off + data.len()].copy_from_slice(data);
        if fua {
            s.stable[off..off + data.len()].copy_from_slice(data);
            s.fua_writes += 1;
        }
        let ready_at = s.now_ns + s.write_latency_ns;
        let class = self.class;
        let kind = if fua { OpKind::WriteFua } else { OpKind::Write };
        s.in_flight.push_back(Flight {
            kind,
            sector,
            sectors,
            class,
            ready_at_ns: ready_at,
            completion: Completion::Write { sector, sectors },
        });
        s.in_flight_classes[class as usize] += 1;
        s.peak_in_flight_classes[class as usize] =
            s.peak_in_flight_classes[class as usize].max(s.in_flight_classes[class as usize]);
        s.peak_total_in_flight = s.peak_total_in_flight.max(s.in_flight.len());
        s.submitted_ops.push((kind, class, sector, sectors));
        Ok(())
    }
}

fn make_sched(sectors: usize, depth: usize) -> (Scheduler<SimDevice>, Rc<RefCell<SimState>>) {
    let state = SimState::new(sectors, depth);
    let clock_state = state.clone();
    let sched = Scheduler::with_clock(SimDevice::new(state.clone()), move || {
        clock_state.borrow().now_ns
    });
    (sched, state)
}

#[test]
fn p1_flush_covers_every_prior_write_across_all_classes_while_reads_run_concurrently() {
    let (mut sched, state) = make_sched(256, 64);
    // Queue writes across Async and Sync, then a Sync FLUSH, then a Demand Read
    // on an unrelated sector and a post-flush write.
    sched.set_io_class(IoClass::Async);
    for i in 0..4u64 {
        sched.try_write(i * 4, &vec![i as u8 + 1; 4 * SECTOR_BYTES]).unwrap();
    }
    sched.set_io_class(IoClass::Sync);
    sched.try_write(32, &vec![99; 4 * SECTOR_BYTES]).unwrap();
    sched.try_flush().unwrap();
    // Post-flush write must NOT be submitted before flush completes.
    sched.try_write(64, &vec![77; 4 * SECTOR_BYTES]).unwrap();
    // Demand read on unrelated sector proceeds concurrently!
    sched.set_io_class(IoClass::Demand);
    sched.try_read(128, 4).unwrap();

    // Advance time until everything completes.
    let mut completions = Vec::new();
    for _ in 0..20 {
        state.borrow_mut().now_ns += 100_000;
        while let Some(c) = sched.poll().unwrap() {
            completions.push(c);
        }
    }
    assert!(completions.iter().any(|c| matches!(c, Completion::Flush)));
    assert!(completions.iter().any(|c| matches!(c, Completion::Read { sector: 128, .. })));
    // Verify the post-flush write was submitted AFTER the flush in transport order.
    let ops = &state.borrow().submitted_ops;
    let flush_pos = ops.iter().position(|(k, _, _, _)| *k == OpKind::Flush).unwrap();
    let post_write_pos = ops.iter().position(|(k, _, s, _)| *k == OpKind::Write && *s == 64).unwrap();
    assert!(post_write_pos > flush_pos);
    // All pre-flush writes are durable in `stable`.
    for i in 0..4usize {
        assert_eq!(state.borrow().stable[i * 4 * SECTOR_BYTES], i as u8 + 1);
    }
    assert_eq!(state.borrow().stable[32 * SECTOR_BYTES], 99);
    assert!(sched.into_inner().is_ok());
}

#[test]
fn p2_no_raw_war_or_waw_violation_under_mixed_classes_and_reordering() {
    let (mut sched, state) = make_sched(128, 32);
    state.borrow_mut().reverse_completion = true;
    // WAW + RAW + WAR on sector 10 across different priority classes:
    // 1. Async write sector 10 = 1
    sched.set_io_class(IoClass::Async);
    sched.try_write(10, &vec![1; SECTOR_BYTES]).unwrap();
    // 2. Demand read sector 10 (RAW: must wait for write 1, must observe 1)
    sched.set_io_class(IoClass::Demand);
    sched.try_read(10, 1).unwrap();
    // 3. Sync write sector 10 = 2 (WAR: must wait for read 2!)
    sched.set_io_class(IoClass::Sync);
    sched.try_write(10, &vec![2; SECTOR_BYTES]).unwrap();
    // 4. Demand read sector 10 (RAW: must observe 2)
    sched.set_io_class(IoClass::Demand);
    sched.try_read(10, 1).unwrap();

    let mut read_values = Vec::new();
    for _ in 0..30 {
        state.borrow_mut().now_ns += 100_000;
        while let Some(c) = sched.poll().unwrap() {
            if let Completion::Read { sector: 10, data } = c {
                read_values.push(data[0]);
            }
        }
    }
    // SimDevice asserts no overlapping op ever enters transport concurrently;
    // furthermore, the exact observed sequence proves RAW -> WAR -> RAW order!
    assert_eq!(read_values, vec![1, 2]);
    assert!(sched.into_inner().is_ok());
}

#[test]
fn p3_per_class_token_caps_and_demand_reserved_tags_are_never_exceeded() {
    // Small policy: total_tags = 10, demand_reserve = 2, sync_cap = 8, async_max = 4, spec_max = 2.
    let state = SimState::new(512, 10);
    let clock_state = state.clone();
    let policy = Policy {
        total_tags: 10,
        demand_reserve: 2,
        sync_cap: 8,
        async_min: 1,
        async_max: 4,
        spec_min: 0,
        spec_max: 2,
        demand_target_ns: 1_000_000,
    };
    let mut sched = Scheduler::with_policy(SimDevice::new(state.clone()), policy, move || {
        clock_state.borrow().now_ns
    });
    // Flood Async (10 writes), Speculative (6 reads), Sync (10 writes).
    sched.set_io_class(IoClass::Async);
    for i in 0..10u64 {
        sched.try_write(i * 2, &vec![1; SECTOR_BYTES]).unwrap();
    }
    sched.set_io_class(IoClass::Speculative);
    for i in 0..6u64 {
        sched.try_read(100 + i * 2, 1).unwrap();
    }
    sched.set_io_class(IoClass::Sync);
    for i in 0..10u64 {
        sched.try_write(200 + i * 2, &vec![2; SECTOR_BYTES]).unwrap();
    }
    // Non-demand total in-flight must never exceed total_tags - demand_reserve = 8!
    assert!(state.borrow().in_flight.len() <= 8);
    assert!(state.borrow().peak_in_flight_classes[IoClass::Async as usize] <= 4);
    assert!(state.borrow().peak_in_flight_classes[IoClass::Speculative as usize] <= 2);
    assert!(state.borrow().peak_in_flight_classes[IoClass::Sync as usize] <= 8);

    // The 2 reserved Demand tags are STILL immediately available!
    sched.set_io_class(IoClass::Demand);
    sched.try_read(300, 1).unwrap();
    sched.try_read(302, 1).unwrap();
    assert_eq!(state.borrow().in_flight.len(), 10);
    assert_eq!(state.borrow().in_flight_classes[IoClass::Demand as usize], 2);
}

#[test]
fn p4_aging_bounds_async_starvation_and_adaptive_caps_react_to_demand_p99() {
    let (mut sched, state) = make_sched(1024, 64);
    let initial_async_cap = sched.stats().async_cap;
    let initial_spec_cap = sched.stats().spec_cap;
    assert_eq!(initial_async_cap, 8);
    assert_eq!(initial_spec_cap, 4);

    // 1. High Demand latency (2 ms > 1 ms target) reduces Async/Spec caps after 100 ms window.
    state.borrow_mut().read_latency_ns = 2_000_000;
    sched.set_io_class(IoClass::Demand);
    for step in 0..50u64 {
        sched.try_read(step * 2, 1).unwrap();
        state.borrow_mut().now_ns += 2_000_000;
        while sched.poll().unwrap().is_some() {}
    }
    let after_slow = sched.stats();
    assert!(after_slow.async_cap < initial_async_cap, "async cap should halve on high p99: {:?}", after_slow);
    assert!(after_slow.spec_cap < initial_spec_cap, "spec cap should halve on high p99: {:?}", after_slow);
    assert!(after_slow.cap_reductions >= 1);

    // 2. Fast Demand latency (100 us < 500 us) increases caps additively after a clean 100 ms window.
    state.borrow_mut().read_latency_ns = 100_000;
    for step in 0..25u64 {
        sched.try_read(200 + step * 2, 1).unwrap();
        state.borrow_mut().now_ns += 100_000;
        while sched.poll().unwrap().is_some() {}
        state.borrow_mut().now_ns += 5_900_000;
    }
    let after_fast = sched.stats();
    assert!(after_fast.async_cap > after_slow.async_cap);
    assert!(after_fast.cap_increases >= 1);

    // 3. Aging: saturate Async cap, queue an extra Async write, advance clock > 250 ms,
    // verify the queued Async write promotes to Sync and dispatches!
    state.borrow_mut().write_latency_ns = 1_000_000_000; // hold in-flight writes
    let cap = sched.stats().async_cap;
    sched.set_io_class(IoClass::Async);
    for i in 0..(cap + 1) as u64 {
        sched.try_write(400 + i * 2, &vec![5; SECTOR_BYTES]).unwrap();
    }
    assert_eq!(sched.in_flight_len(), cap);
    assert_eq!(sched.queued_len(), 1);
    // Advance 260 ms -> the waiting Async write ages to Sync and dispatches immediately!
    state.borrow_mut().now_ns += 260_000_000;
    let _ = sched.poll().unwrap();
    assert_eq!(sched.in_flight_len(), cap + 1);
    assert_eq!(sched.queued_len(), 0);
    assert!(sched.stats().aging_promotions >= 1);
}

#[test]
fn p5_and_p6_cache_over_scheduler_merges_writes_and_returns_newest_data() {
    let (sched, state) = make_sched(256, 64);
    let mut cache = Cache::with_limits(sched, 64 * 1024, 64 * 1024).ok().unwrap();
    // Write 8 contiguous sectors (Sync) -> should merge into ONE device write on flush!
    cache.set_io_class(IoClass::Sync);
    for s in 0..8u64 {
        cache.try_write(s, &vec![s as u8 + 10; SECTOR_BYTES]).unwrap();
        assert_eq!(
            cache.poll().unwrap(),
            Some(Completion::Write { sector: s, sectors: 1 })
        );
    }
    // P6: read returns newest dirty data directly before flush.
    cache.set_io_class(IoClass::Demand);
    cache.try_read(2, 3).unwrap();
    let Some(Completion::Read { sector: 2, data }) = cache.poll().unwrap() else {
        panic!("expected dirty RAW hit");
    };
    assert_eq!(&data[0..512], &[12; 512]);
    assert_eq!(&data[512..1024], &[13; 512]);
    assert_eq!(&data[1024..1536], &[14; 512]);
    assert_eq!(state.borrow().submitted_ops.len(), 0);

    // Flush merges all 8 contiguous sectors into ONE 8-sector write + 1 FLUSH.
    cache.try_flush().unwrap();
    loop {
        state.borrow_mut().now_ns += 200_000;
        if let Some(Completion::Flush) = cache.poll().unwrap() {
            break;
        }
    }
    assert_eq!(cache.stats().device_writes, 1);
    assert_eq!(cache.stats().merged_writes, 7);
    assert_eq!(cache.dirty_bytes(), 0);
    for s in 0..8usize {
        assert_eq!(&state.borrow().stable[s * 512..(s + 1) * 512], &[s as u8 + 10; 512]);
    }
    // Clean read after flush returns newest data from storage.
    cache.try_read(0, 8).unwrap();
    let read_done = loop {
        state.borrow_mut().now_ns += 100_000;
        if let Some(done) = cache.poll().unwrap() {
            break done;
        }
    };
    let Completion::Read { sector: 0, data } = read_done else { panic!() };
    for s in 0..8usize {
        assert_eq!(&data[s * 512..(s + 1) * 512], &[s as u8 + 10; 512]);
    }
    // FUA write passes straight through Cache -> Scheduler -> Device.
    cache.set_io_class(IoClass::Sync);
    cache.try_write_fua(20, &vec![0xab; SECTOR_BYTES]).unwrap();
    loop {
        state.borrow_mut().now_ns += 200_000;
        if let Some(Completion::Write { sector: 20, sectors: 1 }) = cache.poll().unwrap() {
            break;
        }
    }
    assert_eq!(state.borrow().fua_writes, 1);
    assert_eq!(&state.borrow().stable[20 * 512..21 * 512], &[0xab; 512]);
    assert!(cache.into_inner().is_ok());
}
