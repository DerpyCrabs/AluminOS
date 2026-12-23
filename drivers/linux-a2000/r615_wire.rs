// SPDX-License-Identifier: GPL-2.0
//! GA106 GSP 615.78.08, msgq v2. Mirrors the AluminOS R615 boot and
//! session contracts. Only operate on CPU-owned buffers or slot snapshots.
//! The transport owns publication, barriers, timeouts and mailbox polling.
#![forbid(unsafe_code)]

#[path = "rm_notify.rs"]
pub(super) mod rm_notify;

pub(crate) const PAGE: usize = 4096;
pub(crate) const QUEUE_BYTES: usize = 0x40000;
pub(crate) const COMMAND: usize = PAGE;
pub(crate) const STATUS: usize = COMMAND + QUEUE_BYTES;
pub(crate) const SHARED_BYTES: usize = STATUS + QUEUE_BYTES;
pub(crate) const SLOTS: u32 = (QUEUE_BYTES / PAGE - 1) as u32;
pub(crate) const INIT: u32 = 0x10001;
pub(crate) const EXEC_HS_BIN: u32 = 0x10003;
pub(crate) const MEMSYS_STATIC_CONFIG: u32 = 0x20800a1c;
pub(crate) const GET_REGIONS: u32 = 0x20801320;
pub(crate) const REGION_BYTES: usize = 8 + 16 * 56;

const DMA_LIMIT: u64 = 1 << 40;
const GMC: u32 = 0x2610de7e;
const RM: u32 = 0x2510de7e;
const RM_HEADER: usize = 56;
const GMC_HEADER: usize = 64;

// R615 message_queue_cpu.c _getMsgQueueParams and our rm_arguments:
// one MCTP record occupies 1..16 ring pages. Only the next *record*
// gets a fresh RPC header and sequence (rpc.c _issueRpcLarge).
pub(crate) const MAX_RECORD: usize = 16 * PAGE;
const RECORD_DATA: usize = MAX_RECORD - RM_HEADER;
const CONTROL: u32 = 76;
const CONTROL_BYTES: usize = 40;
const CONTINUATION_RECORD: u32 = 71;
// Local bound for a single atomic publication. Two records suffice for
// all eight R615 static GR global SM order tables and fit a 63-page ring.
const CONTROL_LIMIT: usize = 2 * RECORD_DATA;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Error {
    Bounds,
    Address,
    Header,
    Counter,
    Packet,
    Sequence,
    Status(u32),
}

type Result<T> = core::result::Result<T, Error>;

// Offsets passed to these helpers refer to fixed-size structures whose
// enclosing length has already been checked.
fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn quad(b: &[u8], at: usize) -> u64 {
    u64::from(word(b, at)) | (u64::from(word(b, at + 4)) << 32)
}

fn put(b: &mut [u8], at: usize, value: u32) {
    b[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put64(b: &mut [u8], at: usize, value: u64) {
    b[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// One contiguous DMA extent. Its first page maps itself and both queues.
/// Only firmware publishes the status header. Counters live in BAR0.
pub(crate) fn initialize_shared(out: &mut [u8], base: u64) -> Result<()> {
    if out.len() != SHARED_BYTES {
        return Err(Error::Bounds);
    }
    if base == 0 || base & 4095 != 0 || base > DMA_LIMIT - SHARED_BYTES as u64 {
        return Err(Error::Address);
    }
    out.fill(0);
    for i in 0..SHARED_BYTES / PAGE {
        put64(out, i * 8, base + (i * PAGE) as u64);
    }
    put(out, COMMAND, 2);
    put(out, COMMAND + 4, QUEUE_BYTES as u32);
    put(out, COMMAND + 8, PAGE as u32);
    put(out, COMMAND + 12, SLOTS);
    put(out, COMMAND + 16, PAGE as u32);
    Ok(())
}

pub(crate) fn validate_status_header(b: &[u8]) -> Result<()> {
    if b.len() < 32 {
        return Err(Error::Bounds);
    }
    if word(b, 0) & 0xffff != 2
        || word(b, 4) != QUEUE_BYTES as u32
        || word(b, 8) != PAGE as u32
        || word(b, 12) != SLOTS
        || word(b, 16) != PAGE as u32
    {
        return Err(Error::Header);
    }
    Ok(())
}

pub(crate) fn occupied(producer: u32, consumer: u32) -> Result<u32> {
    let count = producer.wrapping_sub(consumer);
    if count > SLOTS {
        return Err(Error::Counter);
    }
    Ok(count)
}

/// Core resume may clear HEAD. Prefer a valid wrapping zero over the cache.
pub(crate) fn resumed_producer(
    observed: u32,
    cached: u32,
    consumer: u32,
    resuming: bool,
) -> Result<u32> {
    occupied(cached, consumer)?;
    match occupied(observed, consumer) {
        Ok(_) => Ok(observed),
        Err(_) if resuming && observed == 0 => Ok(cached),
        Err(e) => Err(e),
    }
}

fn envelope(out: &mut [u8], vendor: u32, total: usize) -> Result<()> {
    if !(RM_HEADER..=MAX_RECORD).contains(&total) || out.len() != total.next_multiple_of(PAGE) {
        return Err(Error::Bounds);
    }
    out.fill(0);
    put(out, 0, 0x4d435450);
    put(out, 4, total as u32);
    put(out, 8, 0xc0000001);
    put(out, 12, vendor);
    put(out, 16, (total - 24) as u32);
    Ok(())
}

fn record_size(first: &[u8]) -> Result<usize> {
    if first.len() < RM_HEADER {
        return Err(Error::Bounds);
    }
    let size = word(first, 4) as usize;
    if !(RM_HEADER..=MAX_RECORD).contains(&size) {
        return Err(Error::Bounds);
    }
    if word(first, 0) != 0x4d435450
        || word(first, 8) != 0xc0000001
        || !matches!(word(first, 12), RM | GMC)
        || word(first, 16) as usize != size - 24
        || word(first, 20) != 0
    {
        return Err(Error::Packet);
    }
    Ok(size)
}

// With 63 slots a u32 counter rollover and a ring wrap are different.
// Reject a span that would touch the same slot twice across rollover.
fn disjoint(first: u32, pages: u32) -> bool {
    pages != 0
        && pages <= SLOTS
        && (first.checked_add(pages - 1).is_some() || pages <= (u32::MAX % SLOTS) + 1)
}

pub(crate) fn can_publish(tx: u32, consumed: u32, pages: u32) -> Result<bool> {
    let pending = occupied(tx, consumed)?;
    Ok(pages != 0 && pages <= SLOTS - pending && disjoint(consumed, pending + pages))
}

/// Validate the prefix before reading any further published ring pages.
pub(crate) fn record_pages(first: &[u8], head: u32, rx: u32) -> Result<u32> {
    let available = occupied(head, rx)?;
    let pages = record_size(first)?.div_ceil(PAGE) as u32;
    if first.len() < PAGE || pages > available || !disjoint(rx, available) {
        return Err(Error::Counter);
    }
    Ok(pages)
}

pub(crate) fn slot(counter: u32) -> usize {
    PAGE + (counter % SLOTS) as usize * PAGE
}

/// Command slot zero. GSP_INIT includes the registry and returns GMC static
/// configuration directly. This profile assumes Q35 with one root port.
pub(crate) fn init_request(
    out: &mut [u8],
    pci_id: u32,
    subsystem: u32,
    revision: u32,
    bdf: u64,
) -> Result<()> {
    envelope(out, GMC, 288)?;
    put(out, 24, INIT);
    put(out, 28, 224);
    put64(out, 32, 1);
    put(out, 40, 49152);
    // NVKV immediate values, including HOST_OS_TYPE_UNIX for Linux and
    // the actual host page size (gmcapi_system_info.h).
    for (i, (key, value)) in [
        (1, pci_id),
        (2, subsystem),
        (3, revision),
        (16, 0x88000),
        (17, PAGE as u32),
        (0x70, 1),
        (0x71, 1),
        (0x78, PAGE as u32),
    ]
    .into_iter()
    .enumerate()
    {
        put(out, 64 + i * 8, key);
        put(out, 68 + i * 8, value);
    }
    for (i, (key, value)) in [
        (0x1020, bdf),
        (0x1000, 2),
        (0x1001, 2),
        (0x1032, 0x7fff_ffff_ffff),
    ]
    .into_iter()
    .enumerate()
    {
        put64(out, 128 + i * 16, 0x1_20000000 | key);
        put64(out, 136 + i * 16, value);
    }
    put64(out, 192, 0x3_00000040);
    for (at, name) in [
        (200, &b"RMSecBusResetEnable\0"[..]),
        (240, &b"RMForcePcieConfigSave\0"[..]),
    ] {
        put64(out, at, ((name.len() as u64) << 32) | 0x30003070);
        out[at + 8..at + 8 + name.len()].copy_from_slice(name);
        put64(out, at + 32, 0x1_00003071);
    }
    put64(out, 280, 0x1_00001110);
    Ok(())
}

/// Normal unload. Wait for the suspended mailbox bit, not a response slot.
pub(crate) fn suspend_request(out: &mut [u8], sequence: u64) -> Result<()> {
    if sequence == 0 || sequence >> 63 != 0 {
        return Err(Error::Sequence);
    }
    envelope(out, GMC, 72)?;
    put(out, 24, 0x10004);
    put(out, 28, 8);
    put64(out, 32, sequence);
    Ok(())
}

fn packet(b: &[u8], vendor: u32, header: usize) -> Result<&[u8]> {
    let n = record_size(b)?;
    if n < header || n > b.len() {
        return Err(Error::Bounds);
    }
    if word(b, 12) != vendor {
        return Err(Error::Packet);
    }
    Ok(&b[..n])
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Response<'a> {
    pub(crate) status: u32,
    pub(crate) payload: &'a [u8],
}

/// GMC MMU_FAULT_QUEUED carries no fault address. The event is asynchronous
/// (high sequence bit set) and must never satisfy a pending RM request.
pub(crate) fn mmu_fault_queued(b: &[u8]) -> bool {
    packet(b, GMC, GMC_HEADER).is_ok_and(|msg| {
        msg.len() == GMC_HEADER
            && word(msg, 24) == 0x40001
            && word(msg, 28) == 0
            && quad(msg, 32) >> 63 == 1
            && msg[40..] == [0; 24]
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FaultEvent<'a> {
    Rc {
        engine: u32,
        chid: u32,
        exception: u32,
        address: u64,
        kind: u32,
        instance: u64,
    },
    Xid {
        id: u32,
        runlist: u32,
        chid: u32,
        message: &'a str,
    },
}

/// These are unsolicited messages, with no pending request sequence to match.
fn rm_event(b: &[u8]) -> Option<(u32, &[u8])> {
    let b = packet(b, RM, RM_HEADER).ok()?;
    if word(b, 24) != 0x03000000 || word(b, 28) != 0x43505256 || word(b, 32) != word(b, 16) {
        return None;
    }
    Some((word(b, 36), &b[RM_HEADER..]))
}

/// R615 g_rpc-structures.h, rc_triggered_v17_02 and os_error_log_v17_00.
pub(crate) fn fault_event(b: &[u8]) -> Option<FaultEvent<'_>> {
    let (function, p) = rm_event(b)?;
    match function {
        // A variable-size journal follows the fixed portion. Do not log its contents.
        0x1004 if p.len() >= 64 && word(p, 60) as usize <= p.len() - 64 => Some(FaultEvent::Rc {
            engine: word(p, 0),
            chid: word(p, 4),
            exception: word(p, 16),
            address: quad(p, 28),
            kind: word(p, 36),
            instance: quad(p, 48),
        }),
        0x1006 if p.len() == 272 => {
            let end = p[16..]
                .iter()
                .take_while(|&&v| (32..=126).contains(&v))
                .count();
            Some(FaultEvent::Xid {
                id: word(p, 0),
                runlist: word(p, 8),
                chid: word(p, 12),
                message: core::str::from_utf8(&p[16..16 + end]).ok()?,
            })
        }
        _ => None,
    }
}

/// Non-buffered VF MMU fault snapshot, dev_vm.h and dev_fb.h. The low
/// twelve bits contain metadata. Never treat a stale or busy latch as a VA.
pub(crate) fn latched_address(before: u32, after: u32, info: u32, lo: u32, hi: u32) -> Option<u64> {
    if before != after
        || before >> 30 != 2
        || info >> 31 == 0
        || [before, info, lo, hi]
            .iter()
            .any(|&v| v == u32::MAX || v >> 16 == 0xbadf)
    {
        return None;
    }
    Some((u64::from(hi) << 32) | u64::from(lo & !0xfff))
}

/// Only unfragmented replies. For INIT, require success and a nonempty
/// configuration before using the returned NVKV stream.
pub(crate) fn response(b: &[u8], command: u32, sequence: u64) -> Result<Response<'_>> {
    let b = packet(b, GMC, GMC_HEADER)?;
    if command > 0xffffff
        || word(b, 24) != (command | 0x1000000)
        || word(b, 28) as usize != b.len() - GMC_HEADER
        || b[44..64] != [0; 20]
    {
        return Err(Error::Packet);
    }
    if quad(b, 32) != sequence {
        return Err(Error::Sequence);
    }
    let status = word(b, 40);
    if command == INIT && status == 0 && b.len() == GMC_HEADER {
        return Err(Error::Packet);
    }
    Ok(Response {
        status,
        payload: &b[GMC_HEADER..],
    })
}

/// Function payload includes the whole RM header (32 bytes for ALLOC, 16
/// for FREE, 40 for CONTROL) and all parameters. No R570 translation.
pub(crate) fn rm_request(
    out: &mut [u8],
    function: u32,
    sequence: u32,
    payload: &[u8],
) -> Result<()> {
    if sequence == 0 {
        return Err(Error::Sequence);
    }
    if payload.len() > RECORD_DATA {
        return Err(Error::Bounds);
    }
    envelope(out, RM, RM_HEADER + payload.len())?;
    put(out, 24, 0x03000000);
    put(out, 28, 0x43505256);
    put(out, 32, (32 + payload.len()) as u32);
    put(out, 36, function);
    if function != CONTINUATION_RECORD {
        put(out, 40, u32::MAX);
        put(out, 44, u32::MAX);
    }
    put(out, 48, sequence);
    out[RM_HEADER..RM_HEADER + payload.len()].copy_from_slice(payload);
    Ok(())
}

/// Plan the entire exchange before publishing anything. Only large flat
/// GSP_RM_CONTROL payloads have a known bidirectional, fixed-length reply.
pub(crate) struct Request<'a> {
    function: u32,
    sequence: u32,
    data: &'a [u8],
}

impl<'a> Request<'a> {
    pub(crate) fn new(function: u32, sequence: u32, data: &'a [u8]) -> Result<Self> {
        if data.len() > CONTROL_LIMIT || function == CONTINUATION_RECORD {
            return Err(Error::Bounds);
        }
        if data.len() > PAGE - RM_HEADER
            && (function != CONTROL
                || word(data, 16) as usize != data.len() - CONTROL_BYTES
                || word(data, 12) != 0
                || data[20..CONTROL_BYTES] != [0; 20])
        {
            return Err(Error::Packet);
        }
        let req = Self {
            function,
            sequence,
            data,
        };
        if sequence == 0 || sequence.checked_add(req.records()).is_none() {
            return Err(Error::Sequence);
        }
        Ok(req)
    }

    pub(crate) fn records(&self) -> u32 {
        self.data.len().div_ceil(RECORD_DATA).max(1) as u32
    }

    pub(crate) fn pages(&self) -> u32 {
        (self.data.len() + self.records() as usize * RM_HEADER).div_ceil(PAGE) as u32
    }

    fn record(&self, index: u32) -> Result<(u32, u32, &'a [u8])> {
        if index >= self.records() {
            return Err(Error::Sequence);
        }
        let start = index as usize * RECORD_DATA;
        let end = (start + RECORD_DATA).min(self.data.len());
        let function = if index == 0 {
            self.function
        } else {
            CONTINUATION_RECORD
        };
        Ok((function, self.sequence + index, &self.data[start..end]))
    }

    pub(crate) fn encode(&self, index: u32, out: &mut [u8]) -> Result<usize> {
        let (func, seq, chunk) = self.record(index)?;
        let bytes = (RM_HEADER + chunk.len()).next_multiple_of(PAGE);
        rm_request(out.get_mut(..bytes).ok_or(Error::Bounds)?, func, seq, chunk)?;
        Ok(bytes)
    }

    pub(crate) fn reply<'b>(&self, index: u32, packet: &'b [u8]) -> Result<&'b [u8]> {
        let (func, seq, chunk) = self.record(index)?;
        let reply = rm_response(packet, func, seq)?.payload;
        if self.data.len() > PAGE - RM_HEADER {
            if reply.len() != chunk.len() {
                return Err(Error::Bounds);
            }
            if index == 0
                && (reply[..12] != self.data[..12] || word(reply, 16) != word(self.data, 16))
            {
                return Err(Error::Packet);
            }
        } else if reply.len() > PAGE - RM_HEADER {
            return Err(Error::Bounds);
        }
        Ok(reply)
    }
}

/// Match the complete transport header before interpreting even an empty
/// remote rejection. The RM wrapper checks object identity and inner status.
pub(crate) fn rm_response(b: &[u8], function: u32, sequence: u32) -> Result<Response<'_>> {
    let b = packet(b, RM, RM_HEADER)?;
    if word(b, 24) != 0x03000000
        || word(b, 28) != 0x43505256
        || word(b, 32) != word(b, 16)
        || word(b, 36) != function
        || word(b, 52) != 0
    {
        return Err(Error::Packet);
    }
    if sequence == 0 || word(b, 48) != sequence {
        return Err(Error::Sequence);
    }
    let status = word(b, 40);
    if status != 0 {
        return Err(Error::Status(status));
    }
    Ok(Response {
        status,
        payload: &b[RM_HEADER..],
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HsBinary {
    pub(crate) imem: u64,
    pub(crate) dmem: u64,
    pub(crate) code_va: u32,
    pub(crate) code_pa: u32,
    pub(crate) code_bytes: u32,
    pub(crate) data_pa: u32,
    pub(crate) data_bytes: u32,
    pub(crate) signature: u32,
    pub(crate) ucode: u32,
}

/// EXEC_HS_BINARY refers to local VRAM and Falcon-local instruction/data
/// memory. Consume the callback slot before running the requested binary.
pub(crate) fn hs_binary(b: &[u8], vram_limit: u64) -> Result<HsBinary> {
    let b = packet(b, GMC, GMC_HEADER)?;
    if b.len() != 144
        || word(b, 24) != EXEC_HS_BIN
        || word(b, 28) != 80
        || b[40..64] != [0; 24]
        || b[80..96] != [0; 16]
        || b[132..144] != [0; 12]
        || word(b, 108) != u32::MAX
        || word(b, 124) != 1024
    {
        return Err(Error::Packet);
    }
    if quad(b, 32) >> 63 != 1 {
        return Err(Error::Sequence);
    }
    let h = HsBinary {
        imem: quad(b, 64),
        dmem: quad(b, 72),
        code_va: word(b, 96),
        code_pa: word(b, 100),
        code_bytes: word(b, 104),
        data_pa: word(b, 112),
        data_bytes: word(b, 116),
        signature: word(b, 120),
        ucode: word(b, 128),
    };
    let valid = |base: u64, delta: u32, local: u32, bytes: u32| {
        base != 0
            && base & 255 == 0
            && bytes != 0
            && (delta | local | bytes) & 255 == 0
            && u64::from(local) + u64::from(bytes) <= 65536
            && base <= vram_limit
            && u64::from(delta) + u64::from(bytes) <= vram_limit - base
    };
    if vram_limit > DMA_LIMIT
        || !(1..=16).contains(&h.ucode)
        || h.code_va > 0xffff00
        || !valid(h.imem, h.code_va, h.code_pa, h.code_bytes)
        || !valid(h.dmem, 0, h.data_pa, h.data_bytes)
    {
        return Err(Error::Address);
    }
    if h.signature & 3 != 0
        || h.signature < h.data_pa
        || u64::from(h.signature) + 384 > u64::from(h.data_pa) + u64::from(h.data_bytes)
    {
        return Err(Error::Bounds);
    }
    Ok(h)
}

// Sequential data describes adjacent keys, whereas an array occupies a
// single key. Keep the final word's padding out of the callback's slice.
fn nvkv<'a>(
    mut b: &'a [u8],
    mut visit: impl FnMut(u64, u64, core::ops::Range<usize>, &'a [u8]) -> Result<()>,
) -> Result<()> {
    if b.len() & 7 != 0 {
        return Err(Error::Bounds);
    }
    while !b.is_empty() {
        let instruction = quad(b, 0);
        b = &b[8..];
        let op = (instruction >> 28) & 15;
        let count = (instruction >> 32) as usize;
        let key = (instruction & 0xffff) as usize;
        if op != 0 && count == 0 {
            return Err(Error::Packet);
        }
        let width = match op {
            0 => 0,     // immediate
            1 | 4 => 4, // sequential u32 or u32 array
            2 | 5 => 8, // sequential u64 or u64 array
            3 => 1,
            _ => return Err(Error::Packet),
        };
        let len = count.checked_mul(width).ok_or(Error::Bounds)?;
        let data = b.get(..len).ok_or(Error::Bounds)?;
        b = &b[len.next_multiple_of(8)..];
        let keys = if matches!(op, 1 | 2) { count } else { 1 };
        if keys > 65536 - key {
            return Err(Error::Packet);
        }
        visit(op, (instruction >> 16) & 0xfff, key..key + keys, data)?;
    }
    Ok(())
}

/// NVGMC_SC_BAR1_PDE_BASE may be one key of a sequential NVKV run.
/// The returned root remains owned by firmware.
pub(crate) fn bar1_root(b: &[u8], framebuffer_bytes: u64) -> Result<Option<u64>> {
    bar_root(b, framebuffer_bytes, 0x1020)
}

/// NVGMC_SC_BAR2_PDE_BASE. Absence disables the optional fault probe.
pub(crate) fn bar2_root(b: &[u8], framebuffer_bytes: u64) -> Result<Option<u64>> {
    bar_root(b, framebuffer_bytes, 0x1021)
}

fn bar_root(b: &[u8], framebuffer_bytes: u64, key: usize) -> Result<Option<u64>> {
    let mut root = None;
    nvkv(b, |op, index, keys, data| {
        if keys.contains(&key) {
            if op != 2 || index != 0 || root.is_some() {
                return Err(Error::Packet);
            }
            let address = quad(data, (key - keys.start) * 8);
            if address == 0
                || address & 4095 != 0
                || address
                    .checked_add(PAGE as u64)
                    .is_none_or(|end| end > framebuffer_bytes)
            {
                return Err(Error::Bounds);
            }
            root = Some(address);
        }
        Ok(())
    })?;
    Ok(root)
}

/// Decode the three GPU identity fields from a successful INIT payload.
/// Keep names NUL-terminated for Nova and GID in its original binary order.
pub(crate) fn identity(payload: &[u8]) -> Result<([u8; 64], [u8; 64], [u8; 16])> {
    const NAME: usize = 0x2000;
    const SHORT_NAME: usize = 0x2001;
    const GID_SHA1: usize = 0x2002;
    let mut fields = [None; 3];
    nvkv(payload, |op, index, keys, data| {
        if keys.start <= GID_SHA1 && NAME < keys.end {
            // Only a single, unindexed ARRAY8 is allowed for each key.
            if op != 3 || index != 0 {
                return Err(Error::Packet);
            }
            if fields[keys.start - NAME].replace(data).is_some() {
                return Err(Error::Packet);
            }
        }
        Ok(())
    })?;
    let name = |key: usize| {
        let b = fields[key - NAME].ok_or(Error::Packet)?;
        let n = b.iter().position(|&c| c == 0).ok_or(Error::Packet)?;
        if !(1..64).contains(&n) {
            return Err(Error::Bounds);
        }
        let mut out = [0; 64];
        out[..n].copy_from_slice(&b[..n]);
        Ok(out)
    };
    let gid = fields[GID_SHA1 - NAME].ok_or(Error::Packet)?;
    let gid = gid.try_into().map_err(|_| Error::Bounds)?;
    Ok((name(NAME)?, name(SHORT_NAME)?, gid))
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub(crate) base: u64,
    /// Exclusive upper bound, unlike the inclusive RM limit.
    pub(crate) end: u64,
    pub(crate) compressible: bool,
}

/// Parse the parameter block of NV2080_CTRL_CMD_FB_GET_FB_REGION_INFO.
/// Only unreserved, unprotected ISO regions below non-WPR are delegated.
/// Consume only the returned prefix, and only on success.
pub(crate) fn usable_vram(params: &[u8], limit: u64, out: &mut [Region]) -> Result<usize> {
    if params.len() != REGION_BYTES {
        return Err(Error::Bounds);
    }
    let count = word(params, 0) as usize;
    if !(1..=16).contains(&count) {
        return Err(Error::Bounds);
    }
    let mut used = 0;
    for r in params[8..].chunks_exact(56).take(count) {
        let base = quad(r, 0);
        let end = quad(r, 8).checked_add(1).ok_or(Error::Address)?;
        let reserved = quad(r, 16);
        if base >= end || reserved > end - base || r[28..31].iter().any(|&v| v > 1) {
            return Err(Error::Packet);
        }
        if reserved != 0 || r[29] != 1 || r[30] != 0 || word(r, 52) != 0 {
            continue;
        }
        if end > limit
            || (base | end) & 65535 != 0
            || out[..used]
                .iter()
                .any(|prev| prev.base < end && base < prev.end)
        {
            return Err(Error::Address);
        }
        *out.get_mut(used).ok_or(Error::Bounds)? = Region {
            base,
            end,
            compressible: r[28] == 1,
        };
        used += 1;
    }
    if used == 0 {
        return Err(Error::Address);
    }
    Ok(used)
}

// Match the R615 MEMSYS contract used by AluminOS. Only physical raw
// compression has hardware-managed tags and a 64 KiB page on GA106.
pub(crate) fn raw_compression(params: &[u8], region: &Region) -> bool {
    region.compressible
        && params.len() == 40
        && params[..5] == [0, 0, 1, 0, 0]
        && params[5] <= 1
        && params[6] <= 1
        && params[16] <= 1
        && word(params, 20) == 65536
        && word(params, 24) == 16
        && (1..=256).contains(&word(params, 32))
        && (1..=256).contains(&word(params, 36))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fault_events_require_complete_records_and_bounded_journals() {
        let mut b = [0; PAGE];
        let mut rc = [0; 68];
        put(&mut rc, 0, 0x1);
        put(&mut rc, 4, 16);
        put(&mut rc, 16, 31);
        put64(&mut rc, 28, 0xabc_def0_1000);
        put(&mut rc, 36, 2);
        put64(&mut rc, 48, 0x1_9876_5000);
        put(&mut rc, 60, 4);
        rm_request(&mut b, 0x1004, 1, &rc).unwrap();
        assert_eq!(
            fault_event(&b),
            Some(FaultEvent::Rc {
                engine: 1,
                chid: 16,
                exception: 31,
                address: 0xabc_def0_1000,
                kind: 2,
                instance: 0x1_9876_5000,
            })
        );
        for n in 0..RM_HEADER + rc.len() {
            assert_eq!(fault_event(&b[..n]), None);
        }
        for off in [0, 4, 12, 16, 24, 28, 32, 36, RM_HEADER + 60] {
            b[off] ^= 0x80;
            assert_eq!(fault_event(&b), None);
            b[off] ^= 0x80;
        }
        rm_request(&mut b, 0x1004, 1, &rc[..63]).unwrap();
        assert_eq!(fault_event(&b), None);
    }

    #[test]
    fn xid_log_is_bounded_to_first_printable_line() {
        let mut b = [0; PAGE];
        let mut xid = [0; 272];
        put(&mut xid, 0, 31);
        put(&mut xid, 8, 2);
        put(&mut xid, 12, 16);
        xid[16..24].copy_from_slice(b"fault\nxx");
        rm_request(&mut b, 0x1006, 1, &xid).unwrap();
        assert_eq!(
            fault_event(&b),
            Some(FaultEvent::Xid {
                id: 31,
                runlist: 2,
                chid: 16,
                message: "fault",
            })
        );
        rm_request(&mut b, 0x1006, 1, &xid[..271]).unwrap();
        assert_eq!(fault_event(&b), None);
    }

    #[test]
    fn latch_ignores_stale_busy_and_inaccessible_registers() {
        let valid = 1 << 31;
        let sample = |before, after, info| latched_address(before, after, info, 0x1234_5678, 0x12);
        assert_eq!(sample(valid, valid, valid), Some(0x12_1234_5000));
        assert_eq!(sample(0, 0, valid), None);
        assert_eq!(sample(valid, valid, 0), None);
        assert_eq!(sample(valid, valid | 1, valid), None);
        assert_eq!(sample(3 << 30, 3 << 30, valid), None);
        assert_eq!(sample(0xbadf_1200, 0xbadf_1200, valid), None);
        assert_eq!(latched_address(valid, valid, valid, 1, u32::MAX), None);
    }

    #[test]
    fn recognize_only_complete_gmc_fault_events() {
        let mut b = [0; PAGE];
        envelope(&mut b, GMC, GMC_HEADER).unwrap();
        put(&mut b, 24, 0x40001);
        put64(&mut b, 32, (1 << 63) | 1);
        assert!(mmu_fault_queued(&b));
        assert!(!mmu_fault_queued(&b[..63]));
        for off in [0, 4, 8, 12, 16, 20, 24, 28, 39, 40, 63] {
            b[off] ^= 0x80;
            assert!(!mmu_fault_queued(&b));
            b[off] ^= 0x80;
        }
    }

    #[test]
    fn queue_bootstrap_and_reset_while_wrapping() {
        let mut b = vec![0x55; SHARED_BYTES];
        let base = DMA_LIMIT - SHARED_BYTES as u64;
        for bad in [0, 1, base + 4096, u64::MAX - 4095] {
            assert_eq!(initialize_shared(&mut b, bad), Err(Error::Address));
        }
        assert!(b.iter().all(|v| *v == 0x55));
        initialize_shared(&mut b, base).unwrap();
        for i in 0..129 {
            assert_eq!(quad(&b, 8 * i), base + i as u64 * 4096);
        }
        assert!(b[COMMAND + 20..].iter().all(|v| *v == 0));
        assert!(validate_status_header(&b[STATUS..]).is_err());
        let h = &mut b[COMMAND..COMMAND + 32];
        h[2] = 9;
        validate_status_header(h).unwrap();
        for at in [0, 4, 8, 12, 16] {
            h[at] ^= 1;
            assert_eq!(validate_status_header(h), Err(Error::Header));
            h[at] ^= 1;
        }
        assert!(validate_status_header(&h[..31]).is_err());
        for tail in [0u32, 63, u32::MAX - 42, u32::MAX] {
            for n in 0..=63 {
                assert_eq!(occupied(tail.wrapping_add(n), tail), Ok(n));
            }
            assert!(occupied(tail.wrapping_add(64), tail).is_err());
        }
        assert_eq!(resumed_producer(0, 65, 64, true), Ok(65));
        assert!(resumed_producer(0, 65, 64, false).is_err());
        assert!(resumed_producer(0, 128, 64, true).is_err());
        assert!(resumed_producer(2, 65, 64, true).is_err());
        assert_eq!(resumed_producer(0, u32::MAX, u32::MAX, true), Ok(0));
    }

    #[test]
    fn q35_init_and_fire_and_forget_suspend() {
        let mut b = [0xff; PAGE];
        init_request(&mut b, 0x253110de, 0x151d10de, 0xa1, 0x100).unwrap();
        assert_eq!(quad(&b, 0), 0x120_4d435450);
        assert_eq!(quad(&b, 24), 0xe0_00010001);
        assert_eq!((quad(&b, 32), word(&b, 40)), (1, 49152));
        assert_eq!(quad(&b, 64), 0x253110de_00000001);
        assert_eq!(quad(&b, 72), 0x151d10de_00000002);
        assert_eq!(quad(&b, 80), 0xa1_00000003);
        assert_eq!(quad(&b, 112), 0x1_00000071);
        assert_eq!((quad(&b, 128), quad(&b, 136)), (0x1_20001020, 0x100));
        assert_eq!(quad(&b, 152), 2);
        assert_eq!(quad(&b, 200), 0x14_30003070);
        assert_eq!(&b[208..228], b"RMSecBusResetEnable\0");
        assert_eq!(quad(&b, 240), 0x16_30003070);
        assert_eq!(&b[248..270], b"RMForcePcieConfigSave\0");
        assert_eq!(quad(&b, 280), 0x1_00001110);
        assert!(b[288..].iter().all(|v| *v == 0));
        for n in [0, 1 << 63, u64::MAX] {
            assert_eq!(suspend_request(&mut b, n), Err(Error::Sequence));
        }
        suspend_request(&mut b, 7).unwrap();
        assert_eq!(
            (word(&b, 4), quad(&b, 24), quad(&b, 32)),
            (72, 0x8_00010004, 7)
        );
        assert!(b[40..].iter().all(|v| *v == 0));
    }

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn init_rejection_and_static_config_extent() {
        let mut b = bytes(&[
            0x4d435450, 64, 0xc0000001, 0x2610de7e, 40, 0, 0x1010001, 0, 1, 0, 0x40, 0, 0, 0, 0, 0,
        ]);
        assert_eq!(response(&b, INIT, 1).unwrap().status, 0x40);
        put(&mut b, 40, 0);
        assert_eq!(response(&b, INIT, 1), Err(Error::Packet));
        b.extend_from_slice(&[0; 24]);
        put(&mut b, 4, 80);
        put(&mut b, 16, 56);
        put(&mut b, 28, 16);
        put64(&mut b, 64, 0x1_20001020);
        put64(&mut b, 72, 0x8000);
        b[80..].fill(0xff);
        let p = response(&b, INIT, 1).unwrap();
        assert_eq!(p.payload.len(), 16);
        assert_eq!(bar1_root(p.payload, 0x9000), Ok(Some(0x8000)));
        for n in 0..80 {
            assert!(response(&b[..n], INIT, 1).is_err());
        }
        for at in [0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 44, 48, 52, 56, 60] {
            b[at] ^= 1;
            assert!(response(&b, INIT, 1).is_err());
            b[at] ^= 1;
        }
    }

    #[test]
    fn bar2_may_follow_bar1_in_the_same_nvkv_record() {
        let mut b = [0; 40];
        put64(&mut b, 0, 0x2_20001020);
        put64(&mut b, 8, 0x7000);
        put64(&mut b, 16, 0x8000);
        assert_eq!(bar1_root(&b, 0x9000), Ok(Some(0x7000)));
        assert_eq!(bar2_root(&b, 0x9000), Ok(Some(0x8000)));
        assert_eq!(bar2_root(&b, 0x8000), Err(Error::Bounds));
        put64(&mut b, 24, 0x1_20001021);
        put64(&mut b, 32, 0x6000);
        assert_eq!(bar2_root(&b, 0x9000), Err(Error::Packet));
        assert_eq!(bar1_root(&b, 0x9000), Ok(Some(0x7000)));
        put64(&mut b, 0, 0x1_20001020);
        assert_eq!(bar2_root(&b[..16], 0x9000), Ok(None));
    }

    #[test]
    fn nvkv_skips_arrays_and_requires_unique_aligned_pde() {
        let mut b = [0; 56];
        put64(&mut b, 0, 0x3_30002000);
        b[8..11].copy_from_slice(b"GPU");
        assert_eq!(bar1_root(&b[..16], 0x4000), Ok(None));
        put64(&mut b, 16, 0x2_2000101f);
        put64(&mut b, 32, 0x3000);
        assert_eq!(bar1_root(&b, 0x4000), Ok(Some(0x3000)));
        for n in 17..40 {
            assert!(bar1_root(&b[..n], 0x4000).is_err());
        }
        for root in [0, 1, 0x4000, u64::MAX - 4095] {
            put64(&mut b, 32, root);
            assert!(bar1_root(&b, 0x4000).is_err());
        }
        put64(&mut b, 32, 0x3000);
        for bad in [
            0x1_20001020,
            0x1_20011020,
            0x1_50001020,
            0x2_2000ffff,
            0x70000000,
        ] {
            put64(&mut b, 40, bad);
            put64(&mut b, 48, 0x3000);
            assert!(bar1_root(&b, 0x4000).is_err());
        }
    }

    #[test]
    fn identity_uses_array_length_and_checks_key_shape() {
        let mut b = [0x55; 88];
        put64(&mut b, 0, 0x10_30002002);
        b[8..24].copy_from_slice(b"\x00\xff123456789abcde");
        put64(&mut b, 24, 0x1_20001020);
        put64(&mut b, 32, 0x4000);
        put64(&mut b, 40, 0x6_30002001);
        b[48..54].copy_from_slice(b"A2000\0");
        put64(&mut b, 56, 0x11_30002000);
        b[64..81].copy_from_slice(b"NVIDIA RTX A2000\0");
        assert_eq!(bar1_root(&b, 0x5000), Ok(Some(0x4000)));
        let (long, short, gid) = identity(&b).unwrap();
        assert_eq!(&long[..16], b"NVIDIA RTX A2000");
        assert!(long[16..].iter().all(|&c| c == 0));
        assert_eq!(&short[..6], b"A2000\0");
        assert_eq!(gid, b[8..24]);
        for n in 0..b.len() {
            assert!(identity(&b[..n]).is_err());
        }
        for (at, header) in [
            (0, 0xf_30002002), // alignment padding is not part of GID
            (0, 0x10_30012002),
            (0, 0x10_30002003),
            (0, 0x2_20001fff),  // sequential run colliding with NAME
            (40, 0x5_30002001), // no NUL inside the declared array
            (40, 0x6_30002000),
            (56, 0x11_30002001),
        ] {
            let mut bad = b;
            put64(&mut bad, at, header);
            assert!(identity(&bad).is_err());
        }
        let mut duplicate = b.to_vec();
        duplicate.extend_from_slice(&b[..24]);
        assert!(identity(&duplicate).is_err());
    }

    #[test]
    fn callback_bounds_local_memory_and_signature() {
        let b = bytes(&[
            0x4d435450, 144, 0xc0000001, 0x2610de7e, 120, 0, 0x10003, 80, 0, 0x80000000, 0, 0, 0,
            0, 0, 0, 0x75b44000, 1, 0x75b48100, 1, 0, 0, 0, 0, 0x100, 0, 0x4000, 0xffffffff, 0,
            0x2400, 0x1f10, 0x400, 1, 0, 0, 0,
        ]);
        let limit = 0x175d00000;
        let h = hs_binary(&b, limit).unwrap();
        assert_eq!((h.imem, h.dmem, h.code_va), (0x175b44000, 0x175b48100, 256));
        assert!(hs_binary(&b, h.dmem + u64::from(h.data_bytes) - 1).is_err());
        for n in 0..144 {
            assert!(hs_binary(&b[..n], limit).is_err());
        }
        for (at, value) in [
            (24, 0x1010003),
            (36, 0),
            (40, 1),
            (64, 1),
            (68, u32::MAX),
            (80, 1),
            (96, 1),
            (100, 65536),
            (104, 0),
            (108, 0),
            (112, 65536),
            (116, 0),
            (120, 0x2300),
            (124, 1),
            (128, 17),
            (132, 1),
        ] {
            let mut bad = b.clone();
            put(&mut bad, at, value);
            assert!(hs_binary(&bad, limit).is_err(), "offset {at}");
        }
    }

    #[test]
    fn rm_preserves_inner_status_and_bounds_transport_rejections() {
        let mut b = [0; PAGE];
        let mut p = [0; 40 + REGION_BYTES];
        put(&mut p, 8, GET_REGIONS);
        put(&mut p, 16, REGION_BYTES as u32);
        for (f, n) in [(103, 32 + 120), (10, 16), (76, p.len())] {
            rm_request(&mut b, f, 3, &p[..n]).unwrap();
            assert_eq!(word(&b, 4), (56 + n) as u32);
            assert_eq!(word(&b, 32), (32 + n) as u32);
            assert_eq!(quad(&b, 40), u64::MAX);
            assert_eq!(&b[56..56 + n], &p[..n]);
            put64(&mut b, 40, 0);
            let inner = if f == 103 { 16 } else { 12 };
            put(&mut b, 56 + inner, 0x22);
            let reply = rm_response(&b, f, 3).unwrap();
            assert_eq!(
                (
                    reply.status,
                    reply.payload.len(),
                    word(reply.payload, inner)
                ),
                (0, n, 0x22)
            );
            for at in [0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 48, 52] {
                b[at] ^= 1;
                assert!(rm_response(&b, f, 3).is_err());
                b[at] ^= 1;
            }
            for len in 0..56 + n {
                assert!(rm_response(&b[..len], f, 3).is_err());
            }
        }
        put(&mut b, 4, 56);
        put(&mut b, 16, 32);
        put(&mut b, 32, 32);
        put(&mut b, 40, 0x2a);
        assert_eq!(rm_response(&b, 76, 3), Err(Error::Status(0x2a)));
        assert_eq!(rm_response(&b, 76, 4), Err(Error::Sequence));
        assert!(rm_request(&mut b, 76, 0, &p).is_err());
        assert!(rm_request(&mut b, 76, 1, &[0; 4041]).is_err());
        assert!(rm_request(&mut b[..PAGE - 1], 76, 1, &p).is_err());
        rm_request(&mut b, 76, 1, &[0; 4040]).unwrap();
    }

    fn control(cmd: u32, params: usize) -> Vec<u8> {
        let mut bytes = vec![0; 40 + params];
        put(&mut bytes, 0, 0xc1000001);
        put(&mut bytes, 4, 0xc1002080);
        put(&mut bytes, 8, cmd);
        put(&mut bytes, 16, params as u32);
        for (i, b) in bytes[40..].iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        bytes
    }

    #[test]
    fn global_sm_order_spans_three_ring_pages_but_one_sequence() {
        let data = control(0x2080121b, 10264);
        let request = Request::new(76, 9, &data).unwrap();
        assert_eq!((request.records(), request.pages()), (1, 3));
        let mut packet = vec![0xaa; MAX_RECORD];
        let bytes = request.encode(0, &mut packet).unwrap();
        assert_eq!(bytes, 3 * PAGE);
        assert_eq!(
            (word(&packet, 4), word(&packet, 16), word(&packet, 32)),
            (10360, 10336, 10336)
        );
        assert_eq!((word(&packet, 36), word(&packet, 48)), (76, 9));
        assert_eq!(quad(&packet, 40), u64::MAX);
        assert_eq!(&packet[56..10360], &data);
        assert!(packet[10360..bytes].iter().all(|&b| b == 0));
        assert_eq!(packet[bytes], 0xaa);
        assert_eq!(request.encode(1, &mut packet), Err(Error::Sequence));

        let mut ring = vec![0; QUEUE_BYTES];
        let tx = SLOTS - 1;
        assert!(!can_publish(tx, 1, 3).unwrap());
        assert!(can_publish(tx, 2, 3).unwrap());
        for (i, page) in packet[..bytes].chunks_exact(PAGE).enumerate() {
            let offset = slot(tx + i as u32);
            ring[offset..offset + PAGE].copy_from_slice(page);
        }
        assert_eq!(&ring[PAGE..3 * PAGE], &packet[PAGE..bytes]);
        assert_eq!(
            record_pages(&ring[slot(tx)..], tx + 2, tx),
            Err(Error::Counter)
        );
        assert_eq!(record_pages(&ring[slot(tx)..], tx + 3, tx), Ok(3));
        put64(&mut packet, 40, 0);
        assert_eq!(request.reply(0, &packet[..bytes]).unwrap(), &data);
        assert_eq!(request.reply(0, &packet[..10359]), Err(Error::Bounds));
        for at in [0, 4, 8, 12, 16, 20, 32, 36, 48, 52, 56, 60, 64, 72] {
            packet[at] ^= 1;
            assert!(request.reply(0, &packet).is_err());
            packet[at] ^= 1;
        }
        put(&mut packet, 68, 0x56);
        assert_eq!(word(request.reply(0, &packet).unwrap(), 12), 0x56);
    }

    #[test]
    fn static_gr_sm_order_needs_a_real_continuation_record() {
        let data = control(0x20800a23, 8 * (512 * 20 + 4));
        let req = Request::new(76, 14, &data).unwrap();
        assert_eq!((req.records(), req.pages()), (2, 21));
        let mut first = vec![0; MAX_RECORD];
        let mut tail = vec![0xff; MAX_RECORD];
        assert_eq!(req.encode(0, &mut first), Ok(16 * PAGE));
        assert_eq!(req.encode(1, &mut tail), Ok(5 * PAGE));
        assert_eq!(word(&first, 4), 65536);
        assert_eq!(word(&first, 72), 81952);
        assert_eq!((word(&tail, 4), word(&tail, 32)), (16568, 16544));
        assert_eq!((word(&tail, 36), word(&tail, 48)), (71, 15));
        assert_eq!(quad(&tail, 40), 0);
        assert_eq!(&tail[56..16568], &data[65480..]);
        put64(&mut first, 40, 0);
        let mut joined = req.reply(0, &first).unwrap().to_vec();
        assert!(req.reply(0, &tail).is_err());
        assert!(req.reply(1, &first).is_err());
        let mut event = [0; PAGE];
        rm_request(&mut event, 0x1006, 15, &[0; 272]).unwrap();
        assert!(fault_event(&event).is_some());
        assert_eq!(req.reply(1, &event), Err(Error::Packet));
        joined.extend_from_slice(req.reply(1, &tail).unwrap());
        assert_eq!(joined, data);
        put(&mut tail, 48, 16);
        assert_eq!(req.reply(1, &tail), Err(Error::Sequence));
        put(&mut tail, 48, 15);
        put(&mut tail, 40, 0x2a);
        assert_eq!(req.reply(1, &tail), Err(Error::Status(0x2a)));
        rm_request(&mut tail[..PAGE], 71, 15, &[0; 4]).unwrap();
        assert_eq!(req.reply(1, &tail), Err(Error::Bounds));
        put(&mut tail, 40, 0x22);
        assert_eq!(req.reply(1, &tail), Err(Error::Status(0x22)));
    }

    #[test]
    fn control_boundaries_fail_before_publication() {
        for (size, records, pages) in [
            (4000, 1, 1),
            (4001, 1, 2),
            (65440, 1, 16),
            (65441, 2, 17),
            (130920, 2, 32),
        ] {
            let data = control(1, size);
            let req = Request::new(76, 2, &data).unwrap();
            assert_eq!((req.records(), req.pages()), (records, pages));
            let mut out = vec![0xff; PAGE - 1];
            assert_eq!(req.encode(0, &mut out), Err(Error::Bounds));
            assert!(out.iter().all(|&b| b == 0xff));
        }
        let mut data = control(1, 130921);
        assert!(Request::new(76, 2, &data).is_err());
        data.pop();
        assert!(Request::new(76, 2, &data).is_err());
        put(&mut data, 16, 130920);
        for func in [71, 10, 103] {
            assert!(Request::new(func, 2, &data).is_err());
        }
        assert!(Request::new(76, u32::MAX - 2, &data).is_ok());
        for seq in [0, u32::MAX - 1, u32::MAX] {
            assert!(Request::new(76, seq, &data).is_err());
        }
        data[20] = 1;
        assert!(Request::new(76, 2, &data).is_err());
        assert!(!can_publish(u32::MAX - 3, u32::MAX - 3, 5).unwrap());
        assert!(can_publish(u32::MAX - 1, u32::MAX - 1, 3).unwrap());
        assert!(can_publish(64, 0, 1).is_err());
    }

    #[test]
    fn raw_compression_requires_firmware_policy_and_eligible_buddy() {
        let region = Region {
            base: 65536,
            end: 131072,
            compressible: true,
        };
        let mut reply = [0; 40];
        reply[2] = 1;
        for (off, value) in [(20, 65536), (24, 16), (32, 6), (36, 4)] {
            put(&mut reply, off, value);
        }
        assert!(raw_compression(&reply, &region));
        assert!(!raw_compression(&reply[..39], &region));
        assert!(!raw_compression(
            &reply,
            &Region {
                compressible: false,
                ..region
            }
        ));
        for i in [0, 1, 2, 3, 4, 20, 24, 33, 37] {
            let mut bad = reply;
            bad[i] ^= 1;
            assert!(!raw_compression(&bad, &region));
        }
    }

    #[test]
    fn vram_delegation_filters_regions_and_rejects_bad_geometry() {
        let mut p = [0; REGION_BYTES];
        put(&mut p, 0, 6);
        for i in 0..6 {
            let at = 8 + i * 56;
            let base = (i as u64 + 1) << 20;
            put64(&mut p, at, base);
            put64(&mut p, at + 8, base + 0xfffff);
            p[at + 29] = 1;
        }
        p[8 + 28] = 1;
        p[8 + 56 + 16] = 1;
        p[8 + 2 * 56 + 29] = 0;
        p[8 + 3 * 56 + 30] = 1;
        p[8 + 4 * 56 + 52] = 1;
        let mut out = [Region::default(); 2];
        assert_eq!(usable_vram(&p, 0x700000, &mut out), Ok(2));
        assert_eq!(
            out[0],
            Region {
                base: 0x100000,
                end: 0x200000,
                compressible: true
            }
        );
        assert_eq!(
            out[1],
            Region {
                base: 0x600000,
                end: 0x700000,
                compressible: false
            }
        );
        assert!(usable_vram(&p, 0x6fffff, &mut out).is_err());
        assert!(usable_vram(&p, 0x700000, &mut out[..1]).is_err());
        for (at, v) in [
            (0, 0),
            (0, 17),
            (8, 1),
            (8 + 56 + 28, 2),
            (8 + 5 * 56 + 2, 0x10),
        ] {
            let mut bad = p;
            bad[at] = v;
            assert!(usable_vram(&bad, 0x700000, &mut out).is_err());
        }
        put64(&mut p, 16, u64::MAX);
        assert!(usable_vram(&p, u64::MAX, &mut out).is_err());
    }
}
