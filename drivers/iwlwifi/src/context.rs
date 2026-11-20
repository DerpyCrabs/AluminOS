//! BZ firmware boot layout (Intel IPC_CONTEXT_INFO_S and PERIPH_SCRATCH_S).
use crate::firmware::{self, Error, Firmware, Loader};

const PAGE: usize = 4096;
const SCRATCH: usize = PAGE;
const INFO: usize = 2 * PAGE;
const HEAD: usize = 3 * PAGE;
const FREE: usize = 4 * PAGE;
const USED: usize = FREE + RX_ENTRIES * 16;
const COMMAND: usize = USED + RX_ENTRIES * 4;
const COMMAND_ENTRIES: usize = 128;
const RX_ENTRIES: usize = 4096;
// Populate a bounded initial set. Hardware can only consume descriptors
// through the write index, independently of the ring capacity.
const RX_BUFFERS: usize = 256;
pub const INITIAL_RX_WRITE: u32 = ((RX_BUFFERS as u32 - 1) / 8) * 8;
pub const BOOT_STAGE_MIRROR: usize = INFO;
pub const SCRATCH_MAC_ID: usize = SCRATCH;
pub const RX_HEAD: usize = HEAD;
const COMMAND_DATA: usize = COMMAND + COMMAND_ENTRIES * 256;
pub const COMMAND_TAIL: usize = COMMAND_DATA + COMMAND_ENTRIES * 64;
const RECEIVE: usize = COMMAND_TAIL + PAGE;

pub fn command_slot(write: u16) -> (usize, usize) {
    let index = usize::from(write) % COMMAND_ENTRIES;
    (COMMAND + index * 256, COMMAND_DATA + index * 64)
}
#[test]
fn command_window_reuses_slots_across_sequence_and_pointer_wrap() {
    assert_ne!(command_slot(0), command_slot(127));
    assert_eq!(command_slot(0), command_slot(128));
    assert_eq!(command_slot(0), command_slot(256));
    assert_eq!(command_slot(127), command_slot(u16::MAX));
}
const MGMT_TFD: usize = RECEIVE + RX_BUFFERS * PAGE;
const MGMT_COUNTS: usize = MGMT_TFD + 128 * 256;
// One synchronous management transmission may be outstanding.
pub const MGMT_PACKET: usize = MGMT_COUNTS + 2 * PAGE;
const IMAGE: usize = MGMT_PACKET + PAGE;

pub struct ManagementTransfer {
    pub header: [u8; 56],
    pub descriptor: [u8; 32],
    pub slot: usize,
    pub count: usize,
}

/// Build TX_CMD v10/v11 for open authentication or association. The first
/// twenty bytes include the firmware's writable security bookkeeping. The
/// remaining command and MAC header form TB1, and the frame body forms TB2.
pub fn management_transfer(base: u64, queue: u16, write: u16, frame: &[u8], channel: u8,
                           antennas: u32, firmware_data_rate: bool) -> Option<ManagementTransfer> {
    if !(1..512).contains(&queue) || !(25..=PAGE-64+24).contains(&frame.len())
        || !matches!((frame[0], frame[1]), (0 | 0xb0, 0) | (8, 1 | 0x41)) || channel == 0 { return None; }
    let antennas = antennas & 3;
    if antennas == 0 { return None; }
    let antenna = 1u32 << antennas.trailing_zeros();
    let index = usize::from(write) % 128;
    let mut header = [0; 56];
    header[..4].copy_from_slice(&[0x1c, 0, index as u8, (queue & 31) as u8]);
    header[4..6].copy_from_slice(&(frame.len() as u16).to_le_bytes());
    header[6] = if frame[1] & 0x40 != 0 { 1 } else { 3 }; // host rate; firmware encrypts protected frames
    header[8..12].copy_from_slice(&(12u32 << 8).to_le_bytes());
    let rate = (antenna << 14) | (u32::from(channel > 14) << 8);
    if firmware_data_rate && frame[1] & 0x40 != 0 {
        header[6] = 0; // Protected data uses the associated station's TLC table.
    } else {
        header[20..24].copy_from_slice(&rate.to_le_bytes());
    }
    header[32..].copy_from_slice(&frame[..24]);
    let mut descriptor = [0; 32];
    descriptor[0] = 3;
    let packet = base.checked_add(MGMT_PACKET as u64)?;
    for (entry, (offset, len)) in descriptor[2..].chunks_exact_mut(10)
        .zip([(0, 20u16), (20, 36), (64, (frame.len()-24) as u16)]) {
        let address = packet.checked_add(offset)?;
        if address >> 32 != address.checked_add(u64::from(len)-1)? >> 32 { return None; }
        entry[..2].copy_from_slice(&len.to_le_bytes());
        entry[2..].copy_from_slice(&address.to_le_bytes());
    }
    Some(ManagementTransfer { header, descriptor, slot: MGMT_TFD + index * 256,
                              count: MGMT_COUNTS + index * 2 })
}

#[test]
fn authentication_transfer_preserves_mpdu_and_command_layout() {
    let mut frame = [0x42; 30];
    frame[..2].copy_from_slice(&[0xb0, 0]);
    let transfer = management_transfer(0x100000, 1, 128, &frame, 36, 2, true).unwrap();
    assert_eq!(&transfer.header[..8], &[0x1c,0,0,1,30,0,3,0]);
    assert_eq!(&transfer.header[20..24], &0x8100u32.to_le_bytes());
    assert_eq!(&transfer.header[32..], &frame[..24]);
    assert_eq!(transfer.descriptor[22..24], [6,0]);
    assert_eq!(transfer.count, MGMT_COUNTS);
    assert_eq!(transfer.slot, MGMT_TFD);
    frame[..2].copy_from_slice(&[8, 0x41]);
    let data = management_transfer(0x100000, 1, 0, &frame, 36, 2, true).unwrap();
    assert_eq!(data.header[6], 0);
    assert_eq!(&data.header[20..24], &[0; 4]);
    let fixed = management_transfer(0x100000, 1, 0, &frame, 36, 2, false).unwrap();
    assert_eq!(fixed.header[6], 1);
    assert!(management_transfer(0, 1, 0, &frame, 36, 0, true).is_none());
}


/// SCD_QUEUE_CONFIG_CMD v3. The BZ minimum of 128 TFDs share the boot DMA
/// domain, with a separate byte-count table addressed by the scheduler.
pub fn management_queue(base: u64, station: u8) -> Option<[u8; 36]> {
    let mask = 1u32.checked_shl(u32::from(station))?;
    let mut cmd = [0; 36];
    cmd[4..8].copy_from_slice(&mask.to_le_bytes());
    cmd[8] = 15; // IWL_MGMT_TID
    cmd[16..20].copy_from_slice(&4u32.to_le_bytes()); // log2(128) - 3
    cmd[20..28].copy_from_slice(&base.checked_add(MGMT_COUNTS as u64)?.to_le_bytes());
    cmd[28..36].copy_from_slice(&base.checked_add(MGMT_TFD as u64)?.to_le_bytes());
    Some(cmd)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxReport {
    pub status: u8,
    pub rate_flags: u32,
    pub retries: u8,
    pub airtime_us: u16,
}

/// For a serialized single-MPDU queue, the scheduler returns ownership
/// through the trailing SSN, including when the transmission failed.
pub fn management_completion(payload: &[u8], queue: u16, next: u16) -> Option<TxReport> {
    let fields = payload.first_chunk::<48>()?;
    let word = |i: usize| u16::from_le_bytes([fields[i], fields[i + 1]]);
    if fields[0] != 1 || word(36) != queue || word(44) != next { return None; }
    Some(TxReport {
        status: fields[40], rate_flags: u32::from_le_bytes(fields[4..8].try_into().ok()?),
        retries: fields[3], airtime_us: word(8),
    })
}

#[test]
fn management_retirement_matches_queue_and_full_scheduler_sequence() {
    let mut reply = [0; 48];
    reply[0] = 1;
    reply[36..38].copy_from_slice(&257u16.to_le_bytes());
    reply[44..46].copy_from_slice(&0xf123u16.to_le_bytes());
    reply[40] = 0x83;
    reply[3] = 2;
    reply[4..8].copy_from_slice(&0x8104u32.to_le_bytes());
    reply[8..10].copy_from_slice(&513u16.to_le_bytes());
    assert_eq!(management_completion(&reply, 257, 0xf123), Some(TxReport {
        status: 0x83, retries: 2, rate_flags: 0x8104, airtime_us: 513,
    }));
    assert_eq!(management_completion(&reply, 1, 0xf123), None);
    assert_eq!(management_completion(&reply, 257, 0x0123), None);
    assert_eq!(management_completion(&reply[..47], 257, 0xf123), None);
    reply[0] = 2;
    assert_eq!(management_completion(&reply, 257, 0xf123), None);
}

/// TX_QUEUE_CFG_RSP v2. Queue zero is already owned by the command ring.
pub fn assigned_queue(payload: &[u8]) -> Option<(u16, u16)> {
    let bytes: &[u8; 8] = payload.try_into().ok()?;
    let number = u16::from_le_bytes([bytes[0], bytes[1]]);
    let write = u16::from_le_bytes([bytes[4], bytes[5]]);
    (1..512).contains(&number).then_some((number, write))
}

#[test]
fn queue_response_separates_id_from_flags_and_keeps_full_pointer() {
    let mut payload = [1, 0, 1, 0, 0x23, 0x81, 0, 0];
    assert_eq!(assigned_queue(&payload), Some((1, 0x8123)));
    assert_eq!(assigned_queue(&payload[..7]), None);
    payload[0] = 0;
    assert_eq!(assigned_queue(&payload), None);
    payload[1] = 2;
    assert_eq!(assigned_queue(&payload), None);
}

#[test]
fn management_queue_uses_requester_addresses_and_one_station() {
    let cmd = management_queue(1 << 32, 3).unwrap();
    assert_eq!(cmd[4..9], [8, 0, 0, 0, 15]);
    let addr = |offset| u64::from_le_bytes(cmd[offset..offset+8].try_into().unwrap());
    assert_eq!(addr(20) - addr(28), 128 * 256);
    assert!(addr(28) > 1 << 32);
    assert!(management_queue(0, 32).is_none());
    assert!(management_queue(u64::MAX, 0).is_none());
}
const DRAM_MAP: usize = 124;
const SCRATCH_COMMON: usize = DRAM_MAP + 3 * 512;
const SCRATCH_FULL: usize = SCRATCH_COMMON + 8 * 8;

pub const DMA_BYTES: usize = 4 * 1024 * 1024;

pub const PNVM_DESCRIPTOR: usize = DMA_BYTES - 8 * PAGE;
pub const PNVM_DATA: usize = PNVM_DESCRIPTOR + PAGE;
pub const PNVM_CONFIG: usize = SCRATCH + 16;

pub struct BootContext {
    pub context_address: u64,
    pub loader: Loader,
}

/// Build all addresses relative to the requester-visible base. The caller
/// retains exclusive ownership until both context and IML CSRs are programmed.
pub fn prepare(firmware: &Firmware<'_>, revision: u16, base: u64, arena: &mut [u8])
    -> Result<BootContext, Error>
{
    if base == 0 || base % PAGE as u64 != 0 || arena.len() < IMAGE {
        return Err(Error::DmaRange);
    }
    let end = base.checked_add(IMAGE as u64 - 1).ok_or(Error::DmaRange)?;
    if base >> 32 != end >> 32 { return Err(Error::DmaRange); }
    let (control, images) = arena.get_mut(..PNVM_DESCRIPTOR).ok_or(Error::DmaRange)?.split_at_mut(IMAGE);
    let mut map = [[0; 512]; 3];
    let loader = firmware::stage(firmware, end.checked_add(1).ok_or(Error::DmaRange)?, images, &mut map)?;
    control.fill(0);
    let addr = |offset: usize| (base + offset as u64).to_le_bytes();
    for (field, target) in [(8, INFO), (16, HEAD), (24, INFO + PAGE/2),
        (32, INFO + 3*PAGE/4), (52, COMMAND), (60, USED), (88, SCRATCH)] {
        control[field..field+8].copy_from_slice(&addr(target));
    }
    control[68..70].copy_from_slice(&((COMMAND_ENTRIES.ilog2()-3) as u16).to_le_bytes());
    control[70..72].copy_from_slice(&(RX_ENTRIES.ilog2() as u16).to_le_bytes());
    control[96..100].copy_from_slice(&(SCRATCH_COMMON as u32).to_le_bytes());
    let scratch = &mut control[SCRATCH..SCRATCH+SCRATCH_FULL];
    scratch[..2].copy_from_slice(&revision.to_le_bytes());
    scratch[4..6].copy_from_slice(&((SCRATCH_FULL/4) as u16).to_le_bytes());
    // 4 KiB receive buffers, MTR mode, 256-byte transfer descriptors.
    scratch[8..12].copy_from_slice(&0x000f_0000u32.to_le_bytes());
    scratch[48..56].copy_from_slice(&addr(FREE));
    for (slot, bank) in scratch[DRAM_MAP..SCRATCH_COMMON].chunks_exact_mut(512).zip(map) {
        slot.copy_from_slice(&bank);
    }
    for i in 0..RX_BUFFERS {
        let offset = FREE + 16*i;
        control[offset..offset+2].copy_from_slice(&((i+1) as u16).to_le_bytes());
        control[offset+8..offset+16].copy_from_slice(&addr(RECEIVE + i*PAGE));
    }
    Ok(BootContext { context_address: base, loader })
}

/// RX data and TX completions use one FIFO. Once transmission owns a DMA
/// buffer, reclamation must reach its completion even with a full network sink.
pub fn defer_rx_data(sink_full: bool, tx_outstanding: bool) -> bool {
    sink_full && !tx_outstanding
}

#[test]
fn full_sink_does_not_block_a_transmit_completion_behind_data() {
    assert!(defer_rx_data(true, false));
    assert!(!defer_rx_data(true, true));
    assert!(!defer_rx_data(false, true));
}

pub fn next_rx_slot(index: usize) -> usize {
    (index + 1) % RX_ENTRIES
}

pub fn free_slot(index: usize) -> Option<usize> {
    (index < RX_ENTRIES).then(|| FREE + 16 * index)
}

#[test]
fn receive_ring_wraps_independently_of_the_buffer_pool() {
    assert_eq!(next_rx_slot(RX_ENTRIES - 1), 0);
    assert_eq!(free_slot(RX_ENTRIES - 1), Some(USED - 16));
    assert_eq!(free_slot(RX_ENTRIES), None);
    assert_eq!(receive_buffer(RX_BUFFERS as u16 + 1), None);
}

pub fn completion_slot(index: usize) -> Option<usize> {
    (index < RX_ENTRIES).then(|| USED + 4 * index)
}

pub fn receive_buffer(id: u16) -> Option<usize> {
    let index = usize::from(id).checked_sub(1)?;
    (index < RX_BUFFERS).then(|| RECEIVE + PAGE * index)
}
