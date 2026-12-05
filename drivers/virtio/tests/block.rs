mod support;
use aluminos_block::{BlockDevice, Completion, Error as BlockError};
use aluminos_virtio::{Error, Transport, Width, block::Driver};
use std::{cell::RefCell, rc::Rc};
use support::*;
struct State {
    config_reads: usize,
    disk: Vec<u8>,
    capacity: u64,
    flush: bool,
    stable: Vec<u8>,
    read_only: bool,
    hold: bool,
    used_len: Option<u32>,
    used_id: u32,
    status: u8,
    write_status: bool,
    operations: Vec<(u32, u64)>,
}
struct BlockBackend {
    base: Backend,
    state: Rc<RefCell<State>>,
}
// SAFETY: this single-threaded model delegates the retained in-memory queue and
// transport owners to support::Backend; overrides expose only bounded scalars
// and modeled completion. It never accesses physical DMA or another requester.
unsafe impl Transport for BlockBackend {
    type Memory = Memory;
    fn config_read(&mut self, o: usize, w: Width) -> Result<u64, Error> {
        self.base.config_read(o, w)
    }
    fn bar_len(&self, b: u8) -> Option<u64> {
        self.base.bar_len(b)
    }
    fn bar_read(&mut self, b: u8, o: u64, w: Width) -> Result<u64, Error> {
        self.state.borrow_mut().config_reads+=1;
        if b == 0 && o == 4 && read(&self.base.0.borrow().common, 0, Width::U32) == 0 {
            return Ok((if self.state.borrow().read_only {
                1 << 5
            } else {
                0
            }) | if self.state.borrow().flush { 1 << 9 } else { 0 });
        }
        if b == 0 && o == 0x300 {
            return Ok(self.state.borrow().capacity as u32 as u64);
        }
        if b == 0 && o == 0x304 {
            return Ok(self.state.borrow().capacity >> 32);
        }
        self.base.bar_read(b, o, w)
    }
    fn bar_write(&mut self, b: u8, o: u64, w: Width, v: u64) -> Result<(), Error> {
        if b == 0 && o == 0x100 {
            if !self.state.borrow().hold {
                complete(&self.base.0, &self.state);
            }
            return Ok(());
        }
        self.base.bar_write(b, o, w, v)
    }
    fn allocate(&mut self, l: aluminos_virtio::queue::Layout) -> Result<Memory, Error> {
        self.base.allocate(l)
    }
    fn enable_dma(&mut self) -> Result<(), Error> {
        self.base.enable_dma()
    }
}
fn setup() -> (BlockBackend, Rc<RefCell<Model>>, Rc<RefCell<State>>) {
    let (base, m) = model();
    {
        let mut b = m.borrow_mut();
        write(&mut b.cfg, 2, Width::U16, 0x1042);
        write(&mut b.cfg, 0x88 + 12, Width::U32, 8);
        b.queues.truncate(1);
    }
    let disk: Vec<u8> = (0..8 * 512).map(|i| (i % 251) as u8).collect();
    let state = Rc::new(RefCell::new(State {
        config_reads: 0,
        stable: disk.clone(),
        disk,
        flush: true,
        capacity: 8,
        read_only: false,
        hold: false,
        used_len: None,
        used_id: 0,
        status: 0,
        write_status: true,
        operations: vec![],
    }));
    (
        BlockBackend {
            base,
            state: state.clone(),
        },
        m,
        state,
    )
}
fn complete(model: &Rc<RefCell<Model>>, state: &Rc<RefCell<State>>) {
    let mut m = model.borrow_mut();
    let mut state = state.borrow_mut();
    let (layout, storage) = &m.regions[0];
    let layout = *layout;
    let storage = storage.clone();
    let mut storage = storage.borrow_mut();
    let bytes = &mut storage.bytes;
    let available = read(bytes, layout.available + 2, Width::U16) as u16;
    if available == m.queues[0].consumed {
        return;
    }
    let avail_slot = layout.available + 4 + usize::from(m.queues[0].consumed % layout.size) * 2;
    let id = read(bytes, avail_slot, Width::U16) as usize;
    let desc = id * 16;
    assert_eq!(read(bytes, desc + 12, Width::U16), 1);
    assert_eq!(read(bytes, desc + 14, Width::U16), (id + 1) as u64);
    assert_eq!(read(bytes, desc + 28, Width::U16), 2);
    let head = layout.slot_offset(id as u16);
    let op = read(bytes, head, Width::U32) as u32;
    assert_eq!(read(bytes, head + 4, Width::U32), 0);
    let sector = read(bytes, head + 8, Width::U32)
        | (read(bytes, head + 12, Width::U32) << 32);
    let tail = layout.slot_offset((id + 1) as u16);
    let offset = sector as usize * 512;
    state.operations.push((op, sector));
    let (used, status_offset) = match op {
        0 => {
            assert_eq!(read(bytes, desc + 8, Width::U32), 16);
            let len = read(bytes, desc + 24, Width::U32) as usize - 1;
            assert_eq!(len % 512, 0);
            bytes[tail..tail + len].copy_from_slice(&state.disk[offset..offset + len]);
            ((len + 1) as u32, tail + len)
        }
        1 => {
            let len = read(bytes, desc + 8, Width::U32) as usize - 16;
            assert_eq!(len % 512, 0);
            assert_eq!(read(bytes, desc + 24, Width::U32), 1);
            state.disk[offset..offset + len].copy_from_slice(&bytes[head + 16..head + 16 + len]);
            (1, tail)
        }
        4 => {
            assert!(state.flush);
            assert_eq!(sector, 0);
            assert_eq!(read(bytes, desc + 8, Width::U32), 16);
            assert_eq!(read(bytes, desc + 24, Width::U32), 1);
            if state.status == 0 { state.stable = state.disk.clone(); }
            (1, tail)
        }
        _ => panic!("unsupported command"),
    };
    if state.write_status {
        bytes[status_offset] = state.status;
    }
    let index = m.queues[0].used;
    let slot = layout.used + 4 + usize::from(index % layout.size) * 8;
    write(bytes, slot, Width::U32, (id as u64) + u64::from(state.used_id));
    write(
        bytes,
        slot + 4,
        Width::U32,
        u64::from(state.used_len.unwrap_or(used)),
    );
    m.queues[0].used = index.wrapping_add(1);
    m.queues[0].consumed = m.queues[0].consumed.wrapping_add(1);
    write(
        bytes,
        layout.used + 2,
        Width::U16,
        u64::from(m.queues[0].used),
    );
}
#[test]
fn native_read_write_completion_reread_and_owned_bytes() {
    let (b, m, s) = setup();
    let mut d = Driver::initialize(b, 8).unwrap();
    assert_eq!(d.geometry().sectors, 8);
    d.try_read(7, 1).unwrap();
    let first = d.wait_completion(8).unwrap();
    assert!(matches!(&first,Completion::Read{sector:7,data} if data[..]==s.borrow().disk[7*512..]));
    let original = first.clone();
    let mut input = [0x6d; 512];
    d.try_write(7, &input).unwrap();
    input.fill(0x11);
    assert_eq!(
        d.wait_completion(8).unwrap(),
        Completion::Write { sector: 7, sectors: 1 }
    );
    d.try_read(7, 1).unwrap();
    assert_eq!(
        d.wait_completion(8).unwrap(),
        Completion::Read {
            sector: 7,
            data: vec![0x6d; 512].into()
        }
    );
    assert_eq!(first, original);
    drop(d);
    assert!(!m.borrow().backend_dropped);
    assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
}
#[test]
fn bounds_read_only_and_busy_do_not_mutate_requests() {
    let (b, m, s) = setup();
    s.borrow_mut().read_only = true;
    let mut d = Driver::initialize(b, 8).unwrap();
    assert!(d.geometry().read_only);
    assert_eq!(d.try_write(0, &[3; 512]), Err(BlockError::ReadOnly));
    assert!(s.borrow().operations.is_empty());
    assert_eq!(d.try_read(8, 1), Err(BlockError::Bounds));
    assert_eq!(d.try_read(u64::MAX, 1), Err(BlockError::Bounds));
    s.borrow_mut().hold = true;
    d.try_read(7, 1).unwrap();
    assert_eq!(d.poll().unwrap(), None);
    assert_eq!(d.try_read(7, 1), Err(BlockError::Busy));
    complete(&m, &s);
    assert!(matches!(
        d.poll().unwrap(),
        Some(Completion::Read { sector: 7, .. })
    ));
    assert_eq!(s.borrow().operations, vec![(0, 7)]);
}
#[test]
fn malformed_and_timeout_completions_quarantine_dma() {
    for fault in 0..6 {
        let (b, m, s) = setup();
        let mut d = Driver::initialize(b, 8).unwrap();
        {
            let mut s = s.borrow_mut();
            match fault {
                0 => s.used_len = Some(512),
                1 => s.used_len = Some(514),
                2 => s.used_id = 1,
                3 => s.status = 1,
                4 => s.write_status = false,
                _ => s.hold = true,
            }
        }
        d.try_read(0, 1).unwrap();
        assert!(d.wait_completion(2).is_err());
        assert_eq!(d.try_read(1, 1), Err(BlockError::Device));
        drop(d);
        assert!(!m.borrow().backend_dropped);
        assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
    }
}
#[test]
fn capacity_must_be_nonzero_stable_and_64bit() {
    for unstable in [false, true] {
        let (b, m, s) = setup();
        if unstable {
            m.borrow_mut().generation_unstable = true;
        } else {
            s.borrow_mut().capacity = 0;
        }
        assert!(Driver::initialize(b, 8).is_err());
        assert!(!m.borrow().backend_dropped);
    }
    let (b, _, s) = setup();
    s.borrow_mut().capacity = (1 << 32) + 7;
    let d = Driver::initialize(b, 8).unwrap();
    assert_eq!(d.geometry().sectors, (1 << 32) + 7);
}
#[test]
fn deferred_write_copies_bytes_and_busy_preserves_dma_until_acquisition() {
    let (b, m, s) = setup();
    let mut d = Driver::initialize(b, 8).unwrap();
    s.borrow_mut().hold = true;
    let before = s.borrow().disk.clone();
    let mut data = [0x39; 512];
    d.try_write(6, &data).unwrap();
    data.fill(0x71);
    assert_eq!(d.try_write(6, &data), Err(BlockError::Busy));
    assert_eq!(d.try_read(6, 1), Err(BlockError::Busy));
    assert_eq!(d.wait_completion(0), Err(BlockError::Bounds));
    assert_eq!(s.borrow().disk, before);
    assert_eq!(d.poll().unwrap(), None);
    complete(&m, &s);
    let mark = m.borrow().log.borrow().len();
    assert_eq!(d.poll().unwrap(), Some(Completion::Write { sector: 6, sectors: 1 }));
    let log = m.borrow().log.clone();
    assert_eq!(&log.borrow()[mark..mark + 2], &["read", "acquire"]);
    let after = &s.borrow().disk;
    assert_eq!(&after[6 * 512..7 * 512], &[0x39; 512]);
    assert_eq!(&after[..6 * 512], &before[..6 * 512]);
    assert_eq!(&after[7 * 512..], &before[7 * 512..]);
}
#[test]
fn write_short_length_and_unknown_status_never_release_driver_for_reuse() {
    for fault in 0..4 {
        let (b, m, s) = setup();
        let mut d = Driver::initialize(b, 8).unwrap();
        {
            let mut s = s.borrow_mut();
            match fault {
                0 => s.used_len = Some(0),
                1 => s.used_len = Some(2),
                2 => s.status = 2,
                _ => s.status = 0x7f,
            }
        }
        d.try_write(0, &[2; 512]).unwrap();
        assert!(d.wait_completion(8).is_err());
        assert_eq!(d.poll(), Err(BlockError::Device));
        drop(d);
        assert!(!m.borrow().backend_dropped);
        assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
    }
}
#[test]
fn changed_generation_fails_closed_without_device_request() {
    let (b, m, s) = setup();
    let mut d = Driver::initialize(b, 8).unwrap();
    m.borrow_mut().generation = 1;
    assert_eq!(d.try_read(0, 1), Err(BlockError::Device));
    assert!(s.borrow().operations.is_empty());
    drop(d);
    assert!(!m.borrow().backend_dropped);
}
#[test]
fn sector_header_preserves_high_32_bits_without_narrowing() {
    let (b, m, s) = setup();
    {
        let mut s = s.borrow_mut();
        s.capacity = (1u64 << 40) + 8;
        s.hold = true;
    }
    let mut d = Driver::initialize(b, 8).unwrap();
    d.try_read((1u64 << 32) + 3, 1).unwrap();
    let m = m.borrow();
    let (layout, storage) = &m.regions[0];
    let storage = storage.borrow();
    assert_eq!(read(&storage.bytes, layout.buffers + 8, Width::U32), 3);
    assert_eq!(read(&storage.bytes, layout.buffers + 12, Width::U32), 1);
}

#[test]
fn flush_persists_completed_writes_and_later_unflushed_writes_are_lost() {
    let (b, m, s) = setup();
    let before = s.borrow().stable.clone();
    let mut d = Driver::initialize(b, 8).unwrap();
    assert!(d.supports_flush());
    d.try_write(1, &[42; 512]).unwrap();
    assert_eq!(d.try_flush(), Err(BlockError::Busy));
    assert_eq!(d.wait_completion(8).unwrap(), Completion::Write { sector: 1, sectors: 1 });
    assert_eq!(s.borrow().stable, before);
    s.borrow_mut().hold = true;
    d.try_flush().unwrap();
    assert_eq!(d.poll().unwrap(), None);
    assert_eq!(d.try_write(2, &[43; 512]), Err(BlockError::Busy));
    complete(&m, &s);
    assert_eq!(d.poll().unwrap(), Some(Completion::Flush));
    s.borrow_mut().hold = false;
    d.try_write(2, &[43; 512]).unwrap();
    d.wait_completion(8).unwrap();
    let mut state = s.borrow_mut();
    state.disk = state.stable.clone(); // power loss drops volatile cache
    assert_eq!(&state.disk[512..1024], &[42; 512]);
    assert_eq!(&state.disk[1024..1536], &before[1024..1536]);
    assert_eq!(state.operations, vec![(1,1), (4,0), (1,2)]);
}
#[test]
fn absent_flush_is_rejected_without_submission() {
    let (b, _, s) = setup();
    s.borrow_mut().flush = false;
    let mut d = Driver::initialize(b, 8).unwrap();
    assert!(!d.supports_flush());
    assert_eq!(d.try_flush(), Err(BlockError::Unsupported));
    assert!(s.borrow().operations.is_empty());
    d.try_read(0, 1).unwrap();
    assert!(matches!(d.wait_completion(8), Ok(Completion::Read { .. })));
}
#[test]
fn failed_or_malformed_flush_never_reports_durability() {
    for fault in 0..6 {
        let (b, m, s) = setup();
        let mut d = Driver::initialize(b, 8).unwrap();
        {
            let mut state = s.borrow_mut();
            match fault {
                0 => state.status = 1,
                1 => state.status = 2,
                2 => state.used_len = Some(0),
                3 => state.used_id = 1,
                4 => state.write_status = false,
                _ => state.hold = true,
            }
        }
        d.try_flush().unwrap();
        assert!(d.wait_completion(2).is_err());
        assert_eq!(d.try_flush(), Err(BlockError::Device));
        drop(d);
        assert!(!m.borrow().backend_dropped);
        assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
    }
}

#[test]
fn range_io_checks_entire_extent_and_preserves_neighbors() {
    let (b, _, s) = setup();
    let before = s.borrow().disk.clone();
    let mut d = Driver::initialize(b, 8).unwrap();
    for (sector, count) in [(0,0), (7,2), (u64::MAX,2), (0,129)] {
        assert_eq!(d.try_read(sector,count), Err(BlockError::Bounds));
    }
    for data in [&[][..], &[0;511][..], &[0;513][..]] {
        assert_eq!(d.try_write(0,data), Err(BlockError::Bounds));
    }
    assert!(s.borrow().operations.is_empty());
    let payload: Vec<u8> = (0..6*512).map(|i| (i*19) as u8).collect();
    d.try_write(1, &payload).unwrap();
    assert_eq!(d.wait_completion(8).unwrap(), Completion::Write { sector:1, sectors:6 });
    d.try_read(1,6).unwrap();
    assert_eq!(d.wait_completion(8).unwrap(), Completion::Read { sector:1, data:payload.into() });
    assert_eq!(&s.borrow().disk[..512], &before[..512]);
    assert_eq!(&s.borrow().disk[7*512..], &before[7*512..]);
}
#[test]
fn maximum_range_and_short_range_completion() {
    for short in [false,true] {
        let (b, _, s) = setup();
        s.borrow_mut().capacity = 2048;
        s.borrow_mut().disk.resize(2048*512, 0x59);
        let mut d = Driver::initialize(b,8).unwrap();
        if short { s.borrow_mut().used_len = Some(513); }
        d.try_read(0,d.max_transfer_sectors()).unwrap();
        let result = d.wait_completion(8);
        if short { assert_eq!(result,Err(BlockError::Device)); }
        else { assert!(matches!(result,Ok(Completion::Read{data,..}) if data.len()==1048576 && data[1048575]==0x59)); }
    }
}

#[test]
fn queue_backpressure_reverse_completion_and_flush_fence() {
    let (b, m, s) = setup();
    s.borrow_mut().hold = true;
    let mut d = Driver::initialize(b,8).unwrap();
    assert_eq!(d.queue_depth(),4);
    for sector in 0..4 { d.try_write(sector,&[sector as u8 + 70;512]).unwrap(); }
    assert_eq!(d.try_write(4,&[1;512]),Err(BlockError::Busy));
    assert_eq!(d.try_flush(),Err(BlockError::Busy));
    // Model a device that fetches all available heads, then executes in reverse.
    {
        let model = m.borrow();
        let (l, storage) = &model.regions[0];
        let mut storage = storage.borrow_mut();
        for i in 0..4 { write(&mut storage.bytes,l.available+4+i*2,Width::U16,((3-i)*2) as u64); }
    }
    for sector in (0..4).rev() {
        complete(&m,&s);
        assert_eq!(d.try_flush(),Err(BlockError::Busy));
        assert_eq!(d.poll().unwrap(),Some(Completion::Write {sector,sectors:1}));
    }
    d.try_flush().unwrap();
    // Writes and additional flushes remain blocked while a flush is pending,
    // whereas independent reads may proceed concurrently.
    assert_eq!(d.try_write(7, &[9; 512]), Err(BlockError::Busy));
    assert_eq!(d.try_flush(), Err(BlockError::Busy));
    d.try_read(7, 1).unwrap();
    complete(&m,&s);
    assert_eq!(d.poll().unwrap(),Some(Completion::Flush));
    complete(&m,&s);
    assert!(matches!(d.poll().unwrap(), Some(Completion::Read { sector: 7, .. })));
    for sector in 0..4 { assert_eq!(&s.borrow().stable[sector*512..(sector+1)*512],&[sector as u8+70;512]); }
    // Reuse descriptors repeatedly, including ring-slot wrap, with independent buffers.
    for _ in 0..12 {
        for sector in 0..4 { d.try_read(sector,1).unwrap(); }
        for sector in 0..4 {
            complete(&m,&s);
            assert_eq!(d.poll().unwrap(),Some(Completion::Read {sector,data:vec![sector as u8+70;512].into()}));
        }
    }
}

#[test]
fn qd32_size_class_slots_and_demand_large_reservation() {
    let (b, m, s) = setup();
    {
        let mut bm = m.borrow_mut();
        bm.queues[0].size = 64;
        let mut st = s.borrow_mut();
        st.capacity = 4096;
        st.disk = (0..4096 * 512).map(|i| (i % 251) as u8).collect();
        st.stable = st.disk.clone();
        st.hold = true;
    }
    let mut d = Driver::initialize(b, 8).unwrap();
    assert_eq!(d.queue_depth(), 32);
    // 28 small slots + 4 large slots = 32 concurrent 4 KiB reads.
    for i in 0..32u64 {
        d.try_read(i * 8, 8).unwrap();
    }
    assert_eq!(d.try_read(32 * 8, 8), Err(BlockError::Busy));
    for _ in 0..32 {
        complete(&m, &s);
        assert!(matches!(d.poll().unwrap(), Some(Completion::Read { .. })));
    }
    // Non-demand class leaves 1 large slot reserved for Demand.
    d.set_io_class(aluminos_block::IoClass::Async);
    for i in 0..3u64 {
        d.try_read(i * 256, 256).unwrap();
    }
    assert_eq!(d.try_read(3 * 256, 256), Err(BlockError::Busy));
    d.set_io_class(aluminos_block::IoClass::Demand);
    d.try_read(3 * 256, 256).unwrap();
    for _ in 0..4 {
        complete(&m, &s);
        assert!(matches!(d.poll().unwrap(), Some(Completion::Read { .. })));
    }
}
#[test]
fn overlapping_ranges_remain_busy_until_completion_is_acquired() {
    let (b, _, _) = setup();
    let mut d = Driver::initialize(b,8).unwrap();
    d.try_read(2,3).unwrap();
    for (sector,count) in [(1,2),(2,1),(4,2),(0,8)] {
        assert_eq!(d.try_read(sector,count),Err(BlockError::Busy));
    }
    d.try_read(5,1).unwrap();
    d.wait_completion(8).unwrap();
    d.try_write(2,&[1;512]).unwrap();
}

#[test]
fn pending_reads_observe_memory_ring_and_bound_device_health_checks() {
    let (b,m,s)=setup();
    let mut d=Driver::initialize(b,8).unwrap();
    s.borrow_mut().hold=true;
    d.try_read(0,1).unwrap();
    let before=s.borrow().config_reads;
    for _ in 0..63 {assert_eq!(d.poll(),Ok(None));}
    assert_eq!(s.borrow().config_reads,before);
    m.borrow_mut().generation=1;
    assert_eq!(d.poll(),Err(BlockError::Device));
    assert_eq!(d.try_read(1,1),Err(BlockError::Device));
}
#[test]
fn completion_rechecks_health_without_waiting_for_periodic_poll() {
    let (b,m,s)=setup();let mut d=Driver::initialize(b,8).unwrap();
    s.borrow_mut().hold=true;d.try_read(0,1).unwrap();
    assert_eq!(d.poll(),Ok(None));
    complete(&m,&s);m.borrow_mut().generation=1;
    assert_eq!(d.poll(),Err(BlockError::Device));
}
#[test]
fn read_submission_initializes_status_without_filling_device_output() {
    let (b,m,s)=setup();let mut d=Driver::initialize(b,8).unwrap();
    s.borrow_mut().hold=true;d.try_read(0,1).unwrap();
    {let m=m.borrow();let(layout,storage)=&m.regions[0];let storage=storage.borrow();
     let tail=layout.buffers+layout.stride;
     assert!(storage.bytes[tail..tail+512].iter().all(|&b|b==0));
     assert_eq!(storage.bytes[tail+512],255);}
    complete(&m,&s);
    assert!(matches!(d.poll(),Ok(Some(Completion::Read{data,..})) if data==s.borrow().disk[..512]));
}

impl aluminos_virtio::InterruptSetup for BlockBackend {
    type Route = ();
    fn prepare_interrupts(&mut self, _: &()) -> Result<u16, Error> {
        let mut m=self.base.0.borrow_mut();
        m.cfg[0x89]=0xa0;m.cfg[0xa0]=0x11;
        write(&mut m.cfg,0xa2,Width::U16,0xc000);
        m.vector_writes.clear();m.log.borrow_mut().push("msix-prepare");Ok(0)
    }
    fn activate_interrupts(&mut self)->Result<(),Error>{
        let mut m=self.base.0.borrow_mut();
        assert_eq!(m.vector_writes,[(0,0),(u16::MAX,0)]);
        m.log.borrow_mut().push("msix-activate");
        write(&mut m.cfg,0xa2,Width::U16,0x8000);Ok(())
    }
}
#[test]
fn completion_route_is_single_queue_and_activation_requires_readbacks() {
    for reject in [None,Some(0),Some(u16::MAX)] {
        let (b,m,_)=setup();let mut d=Driver::initialize(b,4).unwrap();
        m.borrow_mut().reject_vector=reject;
        assert_eq!(d.enable_interrupts(&()).is_ok(),reject.is_none());
        assert_eq!(m.borrow().log.borrow().contains(&"msix-activate"),reject.is_none());
        let attempts=m.borrow().log.borrow().iter().filter(|&&s|s=="msix-prepare").count();
        assert!(d.enable_interrupts(&()).is_err());
        assert_eq!(m.borrow().log.borrow().iter().filter(|&&s|s=="msix-prepare").count(),attempts);
    }
}
#[test]
fn block_wait_rechecks_completion_without_consuming_it() {
    let (b,m,s)=setup();let mut d=Driver::initialize(b,4).unwrap();
    assert_eq!(d.prepare_wait(),Err(BlockError::Unsupported));
    d.enable_interrupts(&()).unwrap();s.borrow_mut().hold=true;
    d.try_read(0,1).unwrap();assert!(!d.prepare_wait().unwrap());
    complete(&m,&s);
    assert!(d.prepare_wait().unwrap());assert!(d.prepare_wait().unwrap());
    match d.poll().unwrap().unwrap() {Completion::Read{sector,data}=>{
        assert_eq!(sector,0);assert_eq!(&data[..],&s.borrow().disk[..512]);
    },_=>panic!("expected read")}
    assert!(!d.prepare_wait().unwrap());
    m.borrow_mut().generation=1;
    assert_eq!(d.prepare_wait(),Err(BlockError::Device));
    assert!(d.try_read(0,1).is_err());
}
