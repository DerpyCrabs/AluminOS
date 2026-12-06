#![forbid(unsafe_code)]
//! Multi-queue NVMe (`blk-mq`) integration tests:
//! - Number of Queues (FID 0x07) negotiation & clamping (controller NSQA/NCQA,
//!   MAX_IO_QUEUES, BAR doorbell bounds).
//! - Concurrent multi-queue submission & out-of-order completion across queues
//!   0..N with independent CIDs, ring offsets, and doorbell offsets.
//! - Direct zero-copy PRP read construction (`submit_read_prp`) for 1-page,
//!   2-page, and >2-page non-contiguous physical page lists, plus bounds/alignment
//!   rejection.
//! - Per-queue MSI-X vector assignment (`IV = qid`) and graceful fallback to
//!   vector 0 / 1 queue.

use aluminos_nvme::{
    controller::{
        Bus, Controller, DMA_BYTES, IO_LARGE_SLOTS, IO_PAYLOAD_BYTES, IO_SLOTS,
        IO_SMALL_PAYLOAD_BYTES, IO_SMALL_SLOTS, InterruptBus, MAX_IO_QUEUES, Operation, PAGE,
        PAYLOAD_EXTRA_SMALL, PAYLOAD_LARGE, PAYLOAD_SMALL, TOTAL_BOUNCE_SLOTS, io_cq_offset,
        io_sq_offset, prp_list_offset,
    },
    Error, Result,
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

const BASE: u64 = 0x1234_0000_0000;
const DIRECT_PHYS_BASE: u64 = 0x2_0000_0000;

struct MqQueueState {
    entries: usize,
    sq_head: usize,
    cq_tail: usize,
    phase: bool,
    cq_created: bool,
    sq_created: bool,
    cq_iv: u16,
    cq_ien: bool,
    pending: Vec<[u8; 64]>,
    commands: Vec<[u8; 64]>,
}

impl MqQueueState {
    fn new() -> Self {
        Self {
            entries: 16,
            sq_head: 0,
            cq_tail: 0,
            phase: true,
            cq_created: false,
            sq_created: false,
            cq_iv: 0,
            cq_ien: false,
            pending: Vec::new(),
            commands: Vec::new(),
        }
    }
    fn reset(&mut self) {
        self.sq_head = 0;
        self.cq_tail = 0;
        self.phase = true;
        self.cq_created = false;
        self.sq_created = false;
        self.cq_iv = 0;
        self.cq_ien = false;
        self.pending.clear();
    }
}

struct MqState {
    desired_queues: usize,
    msix_entries: u16,
    armed_vectors: u16,
    bar_bytes: u64,
    /// Controller's max supported SQs and CQs returned in Set Features (FID 0x07) DW0.
    max_sqs: u16,
    max_cqs: u16,
    last_num_queues_cdw11: Option<u32>,
    doorbell_writes: Vec<(usize, u32)>,
    transfers: Vec<(Operation, usize)>,
    queues: Vec<MqQueueState>,
    io_delay: bool,
    disks: BTreeMap<u32, Vec<u8>>,
    /// Simulated external physical RAM pages for zero-copy direct-PRP DMA targets.
    direct_ram: BTreeMap<u64, [u8; PAGE]>,
    csts_reads: usize,
    write_bytes_calls: usize,
    flushes: usize,
    regs: Vec<u32>,
    memory: Vec<u8>,
    sq_head: usize,
    cq_tail: usize,
    phase: bool,
    acquired: bool,
    published: bool,
    drops: usize,
}

impl MqState {
    fn new(desired_queues: usize, max_sqs: u16, max_cqs: u16, queue_entries: u32) -> Self {
        let mut regs = vec![0u32; 0x2000 / 4];
        regs[0] = queue_entries - 1;
        regs[1] = 1 << 5; // CSS = NVM, MPSMIN = 0, DSTRD = 0 (4-byte stride)
        let mut queues = Vec::new();
        for _ in 0..MAX_IO_QUEUES {
            queues.push(MqQueueState::new());
        }
        Self {
            desired_queues,
            msix_entries: MAX_IO_QUEUES as u16,
            armed_vectors: 1,
            bar_bytes: 0x2000,
            max_sqs,
            max_cqs,
            last_num_queues_cdw11: None,
            doorbell_writes: Vec::new(),
            transfers: Vec::new(),
            queues,
            io_delay: false,
            disks: BTreeMap::new(),
            direct_ram: BTreeMap::new(),
            csts_reads: 0,
            write_bytes_calls: 0,
            flushes: 0,
            regs,
            memory: vec![0xa5; DMA_BYTES],
            sq_head: 0,
            cq_tail: 0,
            phase: true,
            acquired: false,
            published: false,
            drops: 0,
        }
    }

    fn complete_io_on(&mut self, qid: usize, index: usize) {
        let cmd = self.queues[qid].pending.remove(index);
        let ns = u32::from_le_bytes(cmd[4..8].try_into().unwrap());
        let cid = u16::from_le_bytes(cmd[2..4].try_into().unwrap());
        let first = u64::from_le_bytes(cmd[24..32].try_into().unwrap());
        let second = u64::from_le_bytes(cmd[32..40].try_into().unwrap());
        if cmd[0] == 0 {
            assert_eq!((first, second), (0, 0));
            self.flushes += 1;
        } else {
            assert!([1, 2].contains(&cmd[0]));
            let block = if ns == 9 { 4096 } else { 512 };
            let bytes = (usize::from(u16::from_le_bytes(cmd[48..50].try_into().unwrap())) + 1) * block;
            let lba = u64::from_le_bytes(cmd[40..48].try_into().unwrap()) as usize;
            let disk = self.disks.entry(ns).or_insert_with(|| vec![0; 4096 * block]);

            // Distinguish bounce DMA (inside BASE..BASE+DMA_BYTES) from direct-PRP RAM pages.
            if first >= BASE && first < BASE + DMA_BYTES as u64 {
                let offset = (first - BASE) as usize;
                let in_large = offset >= PAYLOAD_LARGE
                    && offset < PAYLOAD_SMALL
                    && (offset - PAYLOAD_LARGE) % IO_PAYLOAD_BYTES == 0
                    && bytes <= IO_PAYLOAD_BYTES;
                let in_small = offset >= PAYLOAD_SMALL
                    && offset < PAYLOAD_EXTRA_SMALL
                    && (offset - PAYLOAD_SMALL) % IO_SMALL_PAYLOAD_BYTES == 0
                    && bytes <= IO_SMALL_PAYLOAD_BYTES;
                let in_extra = offset >= PAYLOAD_EXTRA_SMALL
                    && offset < PAYLOAD_EXTRA_SMALL + 64 * IO_SMALL_PAYLOAD_BYTES
                    && (offset - PAYLOAD_EXTRA_SMALL) % IO_SMALL_PAYLOAD_BYTES == 0
                    && bytes <= IO_SMALL_PAYLOAD_BYTES;
                assert!(
                    in_large || in_small || in_extra,
                    "unexpected bounce offset={offset:#x} bytes={bytes}"
                );
                if bytes > 2 * PAGE {
                    let list = (second - BASE) as usize;
                    assert_eq!(list % PAGE, 0);
                    for page in 1..bytes.div_ceil(PAGE) {
                        let entry = list + (page - 1) * 8;
                        let addr = u64::from_le_bytes(self.memory[entry..entry + 8].try_into().unwrap());
                        assert_eq!(addr, first + (page * PAGE) as u64);
                    }
                } else {
                    assert_eq!(second, if bytes > PAGE { first + PAGE as u64 } else { 0 });
                }
                if cmd[0] == 1 {
                    disk[lba * block..lba * block + bytes]
                        .copy_from_slice(&self.memory[offset..offset + bytes]);
                } else {
                    self.memory[offset..offset + bytes]
                        .copy_from_slice(&disk[lba * block..lba * block + bytes]);
                }
            } else {
                // Direct-PRP zero-copy Read or Write targeting external physical RAM pages.
                assert!(cmd[0] == 1 || cmd[0] == 2, "direct PRP used for Read or Write");
                let pages = bytes.div_ceil(PAGE);
                let mut targets = Vec::with_capacity(pages);
                targets.push(first);
                if pages == 1 {
                    assert_eq!(second, 0);
                } else if pages == 2 {
                    targets.push(second);
                } else {
                    let list = (second - BASE) as usize;
                    assert_eq!(list % PAGE, 0);
                    for page in 1..pages {
                        let entry = list + (page - 1) * 8;
                        let addr = u64::from_le_bytes(self.memory[entry..entry + 8].try_into().unwrap());
                        targets.push(addr);
                    }
                }
                if cmd[0] == 2 {
                    let src = &disk[lba * block..lba * block + bytes];
                    for (i, &phys) in targets.iter().enumerate() {
                        let start = i * PAGE;
                        let len = (bytes - start).min(PAGE);
                        let page_buf = self.direct_ram.entry(phys).or_insert([0u8; PAGE]);
                        page_buf[..len].copy_from_slice(&src[start..start + len]);
                    }
                } else {
                    let dst = &mut disk[lba * block..lba * block + bytes];
                    for (i, &phys) in targets.iter().enumerate() {
                        let start = i * PAGE;
                        let len = (bytes - start).min(PAGE);
                        let page_buf = self.direct_ram.get(&phys).expect("direct write source page");
                        dst[start..start + len].copy_from_slice(&page_buf[..len]);
                    }
                }
            }
        }

        let hw_qid = (qid + 1) as u16;
        let q = &mut self.queues[qid];
        let mut c = [0u8; 16];
        c[8..10].copy_from_slice(&(q.sq_head as u16).to_le_bytes());
        c[10..12].copy_from_slice(&hw_qid.to_le_bytes());
        c[12..14].copy_from_slice(&cid.to_le_bytes());
        c[14..16].copy_from_slice(&u16::from(q.phase).to_le_bytes());
        let cq_off = io_cq_offset(qid) + q.cq_tail * 16;
        self.memory[cq_off..cq_off + 16].copy_from_slice(&c);
        q.cq_tail += 1;
        if q.cq_tail == q.entries {
            q.cq_tail = 0;
            q.phase = !q.phase;
        }
        self.acquired = false;
    }
}

struct MqBus {
    state: Rc<RefCell<MqState>>,
    clock: Cell<u64>,
}

impl InterruptBus for MqBus {
    type Route = u16; // Number of MSI-X vectors to arm
    fn enable_interrupts(&mut self, vectors: u16) -> Result<()> {
        if vectors == 0 {
            return Err(Error::Controller);
        }
        self.state.borrow_mut().armed_vectors = vectors;
        Ok(())
    }
}

impl Drop for MqBus {
    fn drop(&mut self) {
        let mut s = self.state.borrow_mut();
        assert_eq!(s.regs[0x14 / 4] & 1, 0, "freed DMA while controller enabled");
        s.drops += 1;
    }
}

impl Bus for MqBus {
    fn completed_transfer(&mut self, operation: Operation, bytes: usize) {
        self.state.borrow_mut().transfers.push((operation, bytes));
    }
    fn desired_io_queues(&self) -> usize {
        self.state.borrow().desired_queues
    }
    fn interrupt_vectors(&self) -> u16 {
        self.state.borrow().armed_vectors
    }
    fn msix_table_entries(&self) -> u16 {
        self.state.borrow().msix_entries
    }
    fn dma_base(&self) -> u64 {
        BASE
    }
    fn dma_bytes(&self) -> usize {
        DMA_BYTES
    }
    fn bar_bytes(&self) -> u64 {
        self.state.borrow().bar_bytes
    }
    fn read_reg(&mut self, offset: usize) -> Result<u32> {
        let mut s = self.state.borrow_mut();
        if offset == 0x1c {
            s.csts_reads += 1;
        }
        Ok(s.regs[offset / 4])
    }
    fn write_reg(&mut self, offset: usize, value: u32) -> Result<()> {
        let mut s = self.state.borrow_mut();
        if offset == 0x14 {
            if value & 1 == 0 {
                s.regs[0x1c / 4] = 0;
                s.regs[offset / 4] = value;
                s.sq_head = 0;
                s.cq_tail = 0;
                s.phase = true;
                for q in &mut s.queues {
                    q.reset();
                }
                return Ok(());
            }
            if value & (1 << 14) != 0 {
                s.regs[0x1c / 4] = 9;
            } else {
                assert!(s.published);
                s.regs[0x1c / 4] = 1;
            }
        }
        s.regs[offset / 4] = value;
        if offset >= 0x1000 {
            s.doorbell_writes.push((offset, value));
        }

        // Admin SQ tail doorbell
        if offset == 0x1000 {
            assert!(s.published);
            let start = s.sq_head * 64;
            let cmd: [u8; 64] = s.memory[start..start + 64].try_into().unwrap();
            let prp = u64::from_le_bytes(cmd[24..32].try_into().unwrap());
            let cdw10 = u32::from_le_bytes(cmd[40..44].try_into().unwrap());
            let cdw11 = u32::from_le_bytes(cmd[44..48].try_into().unwrap());
            let mut dw0 = 0u32;
            match cmd[0] {
                6 => {
                    assert_eq!(prp, BASE + 2 * PAGE as u64);
                    let ns = u32::from_le_bytes(cmd[4..8].try_into().unwrap());
                    let page = &mut s.memory[2 * PAGE..3 * PAGE];
                    page.fill(0);
                    match cmd[40] {
                        1 => {
                            page[512] = 0x66;
                            page[513] = 0x44;
                            page[516..520].copy_from_slice(&9u32.to_le_bytes());
                            page[77] = 8; // MDTS = 2^(12+8) = 1 MiB
                        }
                        0 => {
                            page[..8].copy_from_slice(&4096u64.to_le_bytes());
                            page[8..16].copy_from_slice(&4096u64.to_le_bytes());
                            page[130] = if ns == 9 { 12 } else { 9 };
                        }
                        2 => {
                            for (i, id) in [1u32, 9].into_iter().filter(|&id| id > ns).enumerate() {
                                page[i * 4..i * 4 + 4].copy_from_slice(&id.to_le_bytes());
                            }
                        }
                        _ => panic!("unexpected CNS"),
                    }
                }
                9 => {
                    assert_eq!(cdw10, 7);
                    s.last_num_queues_cdw11 = Some(cdw11);
                    let nsqa = (s.max_sqs - 1) as u32;
                    let ncqa = (s.max_cqs - 1) as u32;
                    dw0 = nsqa | (ncqa << 16);
                }
                5 => {
                    let hw_qid = (cdw10 & 0xffff) as usize;
                    assert!((1..=MAX_IO_QUEUES).contains(&hw_qid));
                    let qid = hw_qid - 1;
                    let expected_entries = ((s.regs[0] & 0xffff) + 1).min(128);
                    assert_eq!(prp, BASE + io_cq_offset(qid) as u64);
                    assert_eq!(cdw10, (hw_qid as u32) | ((expected_entries - 1) << 16));
                    assert_eq!(cdw11 & 1, 1, "PC bit must be set");
                    let q = &mut s.queues[qid];
                    assert!(!q.cq_created);
                    q.cq_created = true;
                    q.entries = expected_entries as usize;
                    q.cq_ien = (cdw11 & 2) != 0;
                    q.cq_iv = (cdw11 >> 16) as u16;
                }
                1 => {
                    let hw_qid = (cdw10 & 0xffff) as usize;
                    assert!((1..=MAX_IO_QUEUES).contains(&hw_qid));
                    let qid = hw_qid - 1;
                    let expected_entries = ((s.regs[0] & 0xffff) + 1).min(128);
                    assert_eq!(prp, BASE + io_sq_offset(qid) as u64);
                    assert_eq!(cdw10, (hw_qid as u32) | ((expected_entries - 1) << 16));
                    assert_eq!(cdw11, 1 | ((hw_qid as u32) << 16));
                    let q = &mut s.queues[qid];
                    assert!(q.cq_created && !q.sq_created);
                    q.sq_created = true;
                }
                _ => panic!("unexpected admin opcode {}", cmd[0]),
            }
            s.sq_head = value as usize;
            let mut c = [0u8; 16];
            c[0..4].copy_from_slice(&dw0.to_le_bytes());
            c[8..10].copy_from_slice(&(value as u16).to_le_bytes());
            c[12..14].copy_from_slice(&cmd[2..4]);
            c[14..16].copy_from_slice(&u16::from(s.phase).to_le_bytes());
            let cq_start = PAGE + s.cq_tail * 16;
            s.memory[cq_start..cq_start + 16].copy_from_slice(&c);
            s.cq_tail += 1;
            if s.cq_tail == 16 {
                s.cq_tail = 0;
                s.phase = !s.phase;
            }
            s.acquired = false;
        } else if offset >= 0x1008 {
            // I/O doorbells (DSTRD = 0 -> stride = 4 bytes)
            let db_index = (offset - 0x1000) / 4;
            let hw_qid = db_index / 2;
            let is_cq = db_index % 2 == 1;
            assert!((1..=MAX_IO_QUEUES).contains(&hw_qid));
            let qid = hw_qid - 1;
            if !is_cq {
                assert!(s.queues[qid].sq_created && s.queues[qid].cq_created && s.published);
                let new_tail = value as usize;
                let entries = s.queues[qid].entries;
                while s.queues[qid].sq_head != new_tail {
                    let sq_off = io_sq_offset(qid) + s.queues[qid].sq_head * 64;
                    let cmd: [u8; 64] = s.memory[sq_off..sq_off + 64].try_into().unwrap();
                    s.queues[qid].sq_head = (s.queues[qid].sq_head + 1) % entries;
                    s.queues[qid].commands.push(cmd);
                    s.queues[qid].pending.push(cmd);
                    if !s.io_delay {
                        s.complete_io_on(qid, 0);
                    }
                }
            } else {
                assert!(s.acquired && s.published);
            }
        }
        Ok(())
    }
    fn read_word(&mut self, offset: usize) -> Result<u32> {
        let s = self.state.borrow();
        Ok(u32::from_le_bytes(s.memory[offset..offset + 4].try_into().unwrap()))
    }
    fn read_bytes(&mut self, offset: usize, out: &mut [u8]) -> Result<()> {
        let s = self.state.borrow();
        assert!(s.acquired);
        out.copy_from_slice(&s.memory[offset..offset + out.len()]);
        Ok(())
    }
    fn write_bytes(&mut self, offset: usize, input: &[u8]) -> Result<()> {
        let mut s = self.state.borrow_mut();
        s.write_bytes_calls += 1;
        s.memory[offset..offset + input.len()].copy_from_slice(input);
        s.published = false;
        Ok(())
    }
    fn acquire(&mut self) {
        self.state.borrow_mut().acquired = true;
    }
    fn publish(&mut self) {
        self.state.borrow_mut().published = true;
    }
    fn now_ns(&self) -> u64 {
        let n = self.clock.get();
        self.clock.set(n + 1_000_000);
        n
    }
}

fn mq_controller(
    desired: usize,
    max_sqs: u16,
    max_cqs: u16,
    entries: u32,
) -> (Controller<MqBus>, Rc<RefCell<MqState>>) {
    let state = Rc::new(RefCell::new(MqState::new(desired, max_sqs, max_cqs, entries)));
    let bus = MqBus { state: state.clone(), clock: Cell::new(0) };
    let c = Controller::initialize(bus).unwrap();
    (c, state)
}

#[test]
fn number_of_queues_negotiation_clamps_to_controller_asymmetric_and_bar_limits() {
    // 1. Controller returns fewer queues than requested (1, 4, asymmetric 6 SQ / 3 CQ, 16, and >16).
    for (desired, max_sqs, max_cqs, expected) in [
        (16, 1, 1, 1),
        (16, 4, 4, 4),
        (16, 6, 3, 3),
        (16, 3, 8, 3),
        (16, 16, 16, 16),
        (16, 64, 64, 16),
        (4, 16, 16, 4),
        (32, 32, 32, MAX_IO_QUEUES),
    ] {
        let (mut c, state) = mq_controller(desired, max_sqs, max_cqs, 128);
        c.configure_io().unwrap();
        assert_eq!(c.io_queue_count(), expected);
        let req_zero = (desired.min(MAX_IO_QUEUES) - 1) as u32;
        assert_eq!(
            state.borrow().last_num_queues_cdw11,
            Some(req_zero | (req_zero << 16)),
            "Set Features FID 0x07 CDW11 mismatch for desired={desired}"
        );
        for qid in 0..expected {
            assert!(state.borrow().queues[qid].cq_created);
            assert!(state.borrow().queues[qid].sq_created);
        }
        for qid in expected..MAX_IO_QUEUES {
            assert!(!state.borrow().queues[qid].cq_created);
            assert!(!state.borrow().queues[qid].sq_created);
        }
        c.shutdown().unwrap();
    }

    // 2. Explicit configure_io_queues(0) is rejected with Bounds.
    let (mut c, _) = mq_controller(4, 16, 16, 128);
    assert_eq!(c.configure_io_queues(0), Err(Error::Bounds));
    c.shutdown().unwrap();

    // 3. BAR doorbell bounds clamp queue count cleanly:
    //    With DSTRD=0 (4B stride), QID 2 CQ doorbell is at 0x1000 + 5*4 = 0x1014 (end 0x1018).
    //    QID 3 CQ doorbell is at 0x1000 + 7*4 = 0x101c (end 0x1020).
    let (mut c, state) = mq_controller(16, 16, 16, 128);
    state.borrow_mut().bar_bytes = 0x1018;
    c.configure_io().unwrap();
    assert_eq!(c.io_queue_count(), 2);
    c.shutdown().unwrap();
}

#[test]
fn multiqueue_concurrent_submission_and_out_of_order_completion_across_queues() {
    let (mut c, state) = mq_controller(8, 8, 8, 128);
    c.configure_io().unwrap();
    assert_eq!(c.io_queue_count(), 8);
    assert_eq!(c.io_queue_depth(), TOTAL_BOUNCE_SLOTS);
    for qid in 0..8 {
        assert_eq!(c.io_queue_depth_on(qid), IO_SLOTS);
    }
    let ns = c.namespace_info(1).unwrap();
    assert_eq!(c.submit_read_on(8, &ns, 0, 1), Err(Error::Bounds));
    assert_eq!(c.poll_io_on(8), Err(Error::Bounds));

    state.borrow_mut().io_delay = true;
    // Submit 2 distinct writes on each of the 8 queues (16 concurrent writes total).
    for qid in 0..8usize {
        for slot in 0..2usize {
            let sector = (qid * 32 + slot * 8) as u64;
            let pattern = ((qid << 4) | slot) as u8;
            c.submit_write_on(qid, &ns, sector, &[pattern; 4096]).unwrap();
        }
    }
    assert_eq!(c.pending_io(), 16);
    for qid in 0..8 {
        assert_eq!(c.pending_io_on(qid), 2);
        // Verify SQ tail doorbell offset: 0x1000 + 2 * (qid + 1) * 4.
        let expected_sq_db = 0x1000 + 2 * (qid + 1) * 4;
        let writes: Vec<u32> = state
            .borrow()
            .doorbell_writes
            .iter()
            .filter(|&&(off, _)| off == expected_sq_db)
            .map(|&(_, val)| val)
            .collect();
        assert_eq!(writes, vec![1, 2], "unexpected SQ doorbell sequence for qid={qid}");
    }

    // Cross-queue overlap rejection: sector 0 is in-flight on qid 0, so qid 5 must reject it.
    assert_eq!(c.submit_read_on(5, &ns, 0, 8), Err(Error::Busy));
    // Cross-queue flush rejection while writes are pending on any queue.
    assert_eq!(c.submit_flush_on(7, &ns), Err(Error::Busy));

    // Complete queues in reverse order and out-of-order within each queue (index 1 before index 0).
    for qid in (0..8usize).rev() {
        state.borrow_mut().complete_io_on(qid, 1);
        let c1 = c.poll_io_on(qid).unwrap().unwrap();
        assert_eq!((c1.queue, c1.sector, c1.operation, c1.status), (qid as u16, (qid * 32 + 8) as u64, Operation::Write, 0));

        state.borrow_mut().complete_io_on(qid, 0);
        let c0 = c.poll_io_on(qid).unwrap().unwrap();
        assert_eq!((c0.queue, c0.sector, c0.operation, c0.status), (qid as u16, (qid * 32) as u64, Operation::Write, 0));
        assert_eq!(c.pending_io_on(qid), 0);

        // Verify CQ head doorbell offset: 0x1000 + (2 * (qid + 1) + 1) * 4.
        let expected_cq_db = 0x1000 + (2 * (qid + 1) + 1) * 4;
        let cq_acks: Vec<u32> = state
            .borrow()
            .doorbell_writes
            .iter()
            .filter(|&&(off, _)| off == expected_cq_db)
            .map(|&(_, val)| val)
            .collect();
        assert_eq!(cq_acks, vec![1, 2], "unexpected CQ doorbell sequence for qid={qid}");
    }
    assert_eq!(c.pending_io(), 0);

    // Flush on queue 3 while concurrent reads run on queues 0 and 7 (read-during-flush preserved).
    c.submit_flush_on(3, &ns).unwrap();
    assert_eq!(c.submit_write_on(0, &ns, 512, &[0xaa; 512]), Err(Error::Busy));
    c.submit_read_on(0, &ns, 0, 8).unwrap();
    c.submit_read_on(7, &ns, 7 * 32 + 8, 8).unwrap();
    state.borrow_mut().complete_io_on(7, 0);
    state.borrow_mut().complete_io_on(0, 0);
    state.borrow_mut().complete_io_on(3, 0);

    // poll_io() drains completions across all queues without specifying qid.
    let mut seen = Vec::new();
    while let Some(done) = c.poll_io().unwrap() {
        seen.push((done.queue, done.operation, done.sector, done.data));
    }
    assert_eq!(seen.len(), 3);
    let r0 = seen.iter().find(|x| x.0 == 0).unwrap();
    assert_eq!(r0.3, vec![0x00; 4096]);
    let r7 = seen.iter().find(|x| x.0 == 7).unwrap();
    assert_eq!(r7.3, vec![0x71; 4096]);
    assert!(seen.iter().any(|x| x.0 == 3 && x.1 == Operation::Flush));

    // Round-robin submit_read distributes across all 8 queues and utilizes >64 bounce slots.
    for i in 0..96usize {
        c.submit_read(&ns, (i * 8) as u64, 8).unwrap();
    }
    assert_eq!(c.pending_io(), 96);
    for qid in 0..8 {
        assert_eq!(c.pending_io_on(qid), 12, "round-robin should balance evenly across 8 queues");
    }
    for qid in 0..8 {
        while !state.borrow().queues[qid].pending.is_empty() {
            state.borrow_mut().complete_io_on(qid, 0);
        }
    }
    let mut drained = 0;
    while c.poll_io().unwrap().is_some() {
        drained += 1;
    }
    assert_eq!(drained, 96);
    assert_eq!(c.pending_io(), 0);
    c.shutdown().unwrap();
}

#[test]
fn direct_prp_zero_copy_reads_1_2_and_multi_page_and_rejects_invalid_addresses() {
    let (mut c, state) = mq_controller(4, 4, 4, 128);
    c.configure_io().unwrap();
    let ns = c.namespace_info(1).unwrap();

    // Seed disk sectors 0..64 (8 pages = 32 KiB) with unique per-page byte patterns.
    {
        let mut s = state.borrow_mut();
        let disk = s.disks.entry(1).or_insert_with(|| vec![0; 4096 * 512]);
        for page in 0..8usize {
            let fill = (0x30 + page) as u8;
            disk[page * PAGE..(page + 1) * PAGE].fill(fill);
        }
    }

    // Reject unaligned, zero, overflow, wrong-length, and invalid-qid direct PRP calls.
    assert_eq!(c.submit_read_prp(4, &ns, 0, 8, &[DIRECT_PHYS_BASE]), Err(Error::Bounds));
    assert_eq!(c.submit_read_prp(0, &ns, 0, 8, &[]), Err(Error::Bounds));
    assert_eq!(c.submit_read_prp(0, &ns, 0, 8, &[DIRECT_PHYS_BASE, DIRECT_PHYS_BASE + 4096]), Err(Error::Bounds));
    assert_eq!(c.submit_read_prp(0, &ns, 0, 8, &[0]), Err(Error::Bounds));
    assert_eq!(c.submit_read_prp(0, &ns, 0, 8, &[DIRECT_PHYS_BASE + 4]), Err(Error::Bounds));
    assert_eq!(c.submit_read_prp(0, &ns, 0, 8, &[u64::MAX & !4095]), Err(Error::Bounds));
    assert_eq!(c.pending_io(), 0);

    // 1-page direct PRP read on queue 1: PRP1 = phys[0], PRP2 = 0.
    let p1 = [DIRECT_PHYS_BASE + 0x10_0000];
    c.submit_read_prp(1, &ns, 0, 8, &p1).unwrap();
    let done = c.poll_io_on(1).unwrap().unwrap();
    assert_eq!((done.queue, done.operation, done.sector, done.bytes, done.status), (1, Operation::Read, 0, PAGE, 0));
    assert!(done.data.is_empty(), "direct-PRP read must not allocate bounce readback");
    assert_eq!(state.borrow().direct_ram[&p1[0]], [0x30; PAGE]);
    {
        let cmd = state.borrow().queues[1].commands[0];
        let prp1 = u64::from_le_bytes(cmd[24..32].try_into().unwrap());
        let prp2 = u64::from_le_bytes(cmd[32..40].try_into().unwrap());
        assert_eq!((prp1, prp2), (p1[0], 0));
    }

    // 2-page non-contiguous direct PRP read on queue 2: PRP1 = phys[0], PRP2 = phys[1].
    let p2 = [DIRECT_PHYS_BASE + 0x20_0000, DIRECT_PHYS_BASE + 0x90_0000];
    c.submit_read_prp(2, &ns, 8, 16, &p2).unwrap();
    let done = c.poll_io_on(2).unwrap().unwrap();
    assert_eq!((done.queue, done.bytes, done.status), (2, 2 * PAGE, 0));
    assert!(done.data.is_empty());
    assert_eq!(state.borrow().direct_ram[&p2[0]], [0x31; PAGE]);
    assert_eq!(state.borrow().direct_ram[&p2[1]], [0x32; PAGE]);
    {
        let cmd = state.borrow().queues[2].commands[0];
        let prp1 = u64::from_le_bytes(cmd[24..32].try_into().unwrap());
        let prp2 = u64::from_le_bytes(cmd[32..40].try_into().unwrap());
        assert_eq!((prp1, prp2), (p2[0], p2[1]));
    }

    // 5-page non-contiguous direct PRP read on queue 3: PRP1 = phys[0], PRP2 = PRP list page.
    let p5 = [
        DIRECT_PHYS_BASE + 0x30_0000,
        DIRECT_PHYS_BASE + 0x70_0000,
        DIRECT_PHYS_BASE + 0x50_0000,
        DIRECT_PHYS_BASE + 0xb0_0000,
        DIRECT_PHYS_BASE + 0x40_0000,
    ];
    c.submit_read_prp(3, &ns, 24, 40, &p5).unwrap();
    let done = c.poll_io_on(3).unwrap().unwrap();
    assert_eq!((done.queue, done.bytes, done.status), (3, 5 * PAGE, 0));
    assert!(done.data.is_empty());
    for (i, &phys) in p5.iter().enumerate() {
        assert_eq!(state.borrow().direct_ram[&phys], [(0x33 + i) as u8; PAGE]);
    }
    {
        let cmd = state.borrow().queues[3].commands[0];
        let prp1 = u64::from_le_bytes(cmd[24..32].try_into().unwrap());
        let prp2 = u64::from_le_bytes(cmd[32..40].try_into().unwrap());
        assert_eq!(prp1, p5[0]);
        assert_eq!(prp2, BASE + prp_list_offset(3, 0) as u64);
    }

    // Direct PRP reads bypass bounce slots completely: even with all 128 bounce slots
    // occupied across queues 0..2, queue 3 can still issue direct PRP reads!
    state.borrow_mut().io_delay = true;
    for i in 0..IO_SLOTS {
        c.submit_read_on(0, &ns, 100 + i as u64 * 8, 8).unwrap();
    }
    for i in 0..IO_SLOTS {
        c.submit_read_on(1, &ns, 1000 + i as u64 * 8, 8).unwrap();
    }
    assert_eq!(c.pending_io(), TOTAL_BOUNCE_SLOTS);
    // Bounce-buffered read on queue 2 is now Busy (all 128 bounce slots taken).
    assert_eq!(c.submit_read_on(2, &ns, 2000, 8), Err(Error::Busy));
    // Direct-PRP read on queue 3 STILL succeeds because it needs zero bounce slots!
    c.submit_read_prp(3, &ns, 0, 8, &p1).unwrap();
    assert_eq!(c.pending_io(), TOTAL_BOUNCE_SLOTS + 1);
    c.cancel_all().unwrap();
    c.restart_io().unwrap();
    assert_eq!(c.io_queue_count(), 4);

    // Block adapter Device::try_read_prp rejects sub-block unaligned requests on 4 KiB namespace.
    let mut disk = aluminos_nvme::block::Device::new(c, 9).unwrap();
    assert_eq!(disk.io_queue_count(), 4);
    assert_eq!(disk.try_read_prp(0, 1, 8, &p1), Err(aluminos_block::Error::Bounds));
    state.borrow_mut().io_delay = false;
    disk.try_read_prp(2, 0, 8, &p1).unwrap();
    assert!(disk.poll_on(2).unwrap().is_some());
    disk.shutdown().unwrap();
}

#[test]
fn msix_vectors_assign_distinct_iv_and_gracefully_fallback_to_vector_zero() {
    // Case A: 4 queues with 4 armed MSI-X vectors -> distinct IV = 0, 1, 2, 3.
    {
        let (mut c, state) = mq_controller(4, 16, 16, 128);
        c.configure_io().unwrap();
        assert_eq!(c.io_queue_count(), 4);
        assert_eq!(c.interrupt_vector_count(), 0);
        for qid in 0..4 {
            assert!(!state.borrow().queues[qid].cq_ien);
            assert_eq!(state.borrow().queues[qid].cq_iv, 0);
        }

        c.cancel_all().unwrap();
        c.enable_interrupts(4).unwrap();
        c.restart_io().unwrap();
        assert_eq!(c.io_queue_count(), 4);
        assert_eq!(c.interrupt_vector_count(), 4);
        for qid in 0..4 {
            let s = state.borrow();
            assert!(s.queues[qid].cq_ien, "IEN must be set on qid={qid}");
            assert_eq!(s.queues[qid].cq_iv, qid as u16, "IV must equal qid={qid}");
        }

        // prepare_wait() and prepare_wait_on(qid) observe completion on queue 2 without consuming it.
        let ns = c.namespace_info(1).unwrap();
        state.borrow_mut().io_delay = true;
        c.submit_read_on(2, &ns, 0, 8).unwrap();
        assert!(!c.prepare_wait().unwrap());
        assert!(!c.prepare_wait_on(2).unwrap());
        state.borrow_mut().complete_io_on(2, 0);
        assert!(c.prepare_wait().unwrap());
        assert!(c.prepare_wait_on(2).unwrap());
        assert!(!c.prepare_wait_on(0).unwrap());
        assert_eq!(c.poll_io_on(2).unwrap().unwrap().queue, 2);
        assert!(!c.prepare_wait().unwrap());
        c.shutdown().unwrap();
    }

    // Case B: 4 queues with only 1 armed MSI-X vector -> graceful fallback to IV = 0 on all CQs.
    {
        let (mut c, state) = mq_controller(4, 16, 16, 128);
        c.configure_io().unwrap();
        c.cancel_all().unwrap();
        c.enable_interrupts(1).unwrap();
        c.restart_io().unwrap();
        assert_eq!(c.io_queue_count(), 4);
        assert_eq!(c.interrupt_vector_count(), 1);
        for qid in 0..4 {
            let s = state.borrow();
            assert!(s.queues[qid].cq_ien, "IEN must be set on qid={qid}");
            assert_eq!(s.queues[qid].cq_iv, 0, "IV must fall back to 0 when vectors < queues");
        }
        c.shutdown().unwrap();
    }

    // Case C: Controller with only 1 queue and 1 vector -> graceful degradation.
    {
        let (mut c, state) = mq_controller(16, 1, 1, 128);
        c.configure_io().unwrap();
        assert_eq!(c.io_queue_count(), 1);
        assert_eq!(c.io_queue_depth(), IO_LARGE_SLOTS + IO_SMALL_SLOTS);
        c.cancel_all().unwrap();
        c.enable_interrupts(1).unwrap();
        c.restart_io().unwrap();
        assert_eq!(c.io_queue_count(), 1);
        assert!(state.borrow().queues[0].cq_ien);
        assert_eq!(state.borrow().queues[0].cq_iv, 0);
        c.shutdown().unwrap();
    }
}

#[test]
fn block_device_try_read_into_completes_zero_copy_direct_prp_read_buffer() {
    use aluminos_block::{BlockDevice, Completion, DmaPageSpan, DmaTarget, SharedPages};
    use std::sync::Arc;

    struct TestSpan {
        phys: u64,
        bytes: Vec<u8>,
    }
    impl SharedPages for TestSpan {
        fn as_bytes(&self) -> &[u8] { &self.bytes }
        fn capacity_bytes(&self) -> usize { self.bytes.len() }
        fn phys_addr(&self) -> Option<u64> { Some(self.phys) }
    }
    impl DmaTarget for TestSpan {
        fn dma_phys_addr(&self) -> u64 { self.phys }
        fn as_bytes_mut(&mut self) -> &mut [u8] { &mut self.bytes }
        fn into_shared(self: Box<Self>) -> Arc<dyn SharedPages> {
            let arc: Arc<Self> = Arc::from(self);
            arc
        }
    }

    let (mut c, state) = mq_controller(4, 16, 16, 128);
    c.configure_io().unwrap();
    let mut disk = vec![0u8; 64 * 512];
    for sector in 0..64usize {
        disk[sector * 512..(sector + 1) * 512].fill((sector as u8).wrapping_add(0x20));
    }
    state.borrow_mut().disks.insert(1, disk);

    let mut dev = aluminos_nvme::block::Device::new(c, 1).unwrap();
    assert!(dev.supports_direct_read());

    // Submit 1-page (4 KiB) and 4-page (16 KiB, uses PRP list) direct reads via BlockDevice::try_read_into.
    for (sector, pages, phys) in [(0u64, 1usize, DIRECT_PHYS_BASE), (8u64, 4usize, DIRECT_PHYS_BASE + 0x10_000)] {
        let len = pages * PAGE;
        let span = DmaPageSpan::new(Box::new(TestSpan { phys, bytes: vec![0u8; len] }), len).unwrap();
        dev.try_read_into(sector, span).unwrap();
        let Completion::Read { sector: done_sector, data } = dev.poll().unwrap().unwrap() else {
            panic!("expected direct read completion");
        };
        assert_eq!(done_sector, sector);
        assert!(data.is_page_backed());
        assert_eq!(data.phys_addr(), Some(phys));
        assert_eq!(data.len(), len);
        // Verify mock controller DMA'd the disk payload into the direct-PRP physical pages.
        for p in 0..pages {
            let page_addr = phys + (p * PAGE) as u64;
            let dma_page = state.borrow().direct_ram.get(&page_addr).copied().expect("direct DMA page written");
            let expected_first = ((sector as usize + p * 8) as u8).wrapping_add(0x20);
            assert_eq!(dma_page[0], expected_first);
        }
    }
    dev.shutdown().unwrap();
}

#[test]
fn direct_prp_write_buffer_and_hot_path_avoid_csts_and_per_entry_prp_writes() {
    use aluminos_block::{BlockDevice, Completion, ReadBuffer, SharedPages};
    use std::sync::Arc;

    struct WritePages {
        phys: u64,
        bytes: Vec<u8>,
    }
    impl SharedPages for WritePages {
        fn as_bytes(&self) -> &[u8] { &self.bytes }
        fn capacity_bytes(&self) -> usize { self.bytes.len() }
        fn phys_addr(&self) -> Option<u64> { Some(self.phys) }
    }

    let (mut c, state) = mq_controller(4, 16, 16, 128);
    c.configure_io().unwrap();
    state.borrow_mut().disks.insert(1, vec![0u8; 512 * 512]);
    let mut dev = aluminos_nvme::block::Device::new(c, 1).unwrap();

    // Prepare a 16-page (64 KiB) page-backed ReadBuffer in mock direct_ram.
    let phys = DIRECT_PHYS_BASE + 0x40_000;
    let pages = 16usize;
    let len = pages * PAGE;
    let mut payload = vec![0u8; len];
    for p in 0..pages {
        let fill = (p as u8).wrapping_add(0x51);
        payload[p * PAGE..(p + 1) * PAGE].fill(fill);
        state.borrow_mut().direct_ram.insert(phys + (p * PAGE) as u64, [fill; PAGE]);
    }
    let shared: Arc<dyn SharedPages> = Arc::new(WritePages { phys, bytes: payload });
    let rb = ReadBuffer::from_shared_pages(shared);

    let csts_before = state.borrow().csts_reads;
    let wb_before = state.borrow().write_bytes_calls;
    dev.try_write_buffer(16, rb).unwrap();
    let done = dev.poll().unwrap().unwrap();
    assert_eq!(done, Completion::Write { sector: 16, sectors: (len / 512) as u32 });

    // Hot path: 0 CSTS MMIO reads, and only 2 write_bytes calls (1 batched PRP list + 1 SQ entry)!
    assert_eq!(state.borrow().csts_reads - csts_before, 0, "I/O hot path must not read CSTS");
    assert_eq!(
        state.borrow().write_bytes_calls - wb_before,
        2,
        "16-page Direct-PRP write must issue 1 batched PRP-list write + 1 SQE write"
    );
    {
        let s = state.borrow();
        let disk = &s.disks[&1];
        for p in 0..pages {
            let off = 16 * 512 + p * PAGE;
            assert_eq!(disk[off], (p as u8).wrapping_add(0x51));
        }
    }
    dev.shutdown().unwrap();
}

#[test]
fn sq_and_cq_doorbell_batching_coalesces_mmio_writes() {
    use aluminos_block::{BlockDevice, Completion};

    let (mut c, state) = mq_controller(1, 16, 16, 128);
    c.configure_io().unwrap();
    let mut disk = vec![0u8; 64 * 4096];
    for s in 0..64usize {
        disk[s * 4096..(s + 1) * 4096].fill((s as u8).wrapping_add(0x11));
    }
    state.borrow_mut().disks.insert(1, disk);
    let mut dev = aluminos_nvme::block::Device::new(c, 1).unwrap();

    // Clear admin doorbell history; QID 1 SQ doorbell is 0x1008, CQ doorbell is 0x100c.
    state.borrow_mut().doorbell_writes.clear();

    // Batch 4 submissions into a single SQ doorbell write.
    dev.begin_submit_batch();
    for i in 0..4u64 {
        dev.try_read(i * 8, 8).unwrap();
    }
    assert!(
        state.borrow().doorbell_writes.is_empty(),
        "SQ doorbell must stay deferred until commit_submissions()"
    );
    dev.commit_submissions().unwrap();
    let sq_writes: Vec<(usize, u32)> = state
        .borrow()
        .doorbell_writes
        .iter()
        .copied()
        .filter(|&(off, _)| off == 0x1008)
        .collect();
    assert_eq!(
        sq_writes,
        vec![(0x1008, 4)],
        "4 batched commands on QID 1 must ring SQ doorbell exactly once with tail=4"
    );

    // Drain all 4 ready CQEs; CQ head doorbell must coalesce into 1 MMIO write at head=4.
    state.borrow_mut().doorbell_writes.clear();
    let mut seen = Vec::new();
    while let Some(done) = dev.poll().unwrap() {
        let Completion::Read { sector, data } = done else {
            panic!("expected read completion");
        };
        assert_eq!(data.len(), 4096);
        assert_eq!(data[0], ((sector / 8) as u8).wrapping_add(0x11));
        seen.push(sector);
    }
    assert_eq!(seen.len(), 4);
    let cq_writes: Vec<(usize, u32)> = state
        .borrow()
        .doorbell_writes
        .iter()
        .copied()
        .filter(|&(off, _)| off == 0x100c)
        .collect();
    assert_eq!(
        cq_writes,
        vec![(0x100c, 4)],
        "4 immediately ready CQEs must coalesce CQ doorbell into a single write with head=4"
    );
    dev.shutdown().unwrap();
}
