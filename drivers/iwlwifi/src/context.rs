//! BZ firmware boot layout (Intel IPC_CONTEXT_INFO_S and PERIPH_SCRATCH_S).
use crate::firmware::{self, Error, Firmware, Loader};

const PAGE: usize = 4096;
pub const RX_BUF_BYTES: usize = PAGE;
const SCRATCH: usize = PAGE;
const INFO: usize = 2 * PAGE;
const HEAD: usize = 3 * PAGE;
const FREE: usize = 4 * PAGE;
const USED: usize = FREE + RX_ENTRIES * 16;
const FREE1: usize = USED + RX_ENTRIES * 4;
const USED1: usize = FREE1 + RX_ENTRIES * 16;
const COMMAND: usize = USED1 + RX_ENTRIES * 4;
const COMMAND_ENTRIES: usize = 128;
const RX_ENTRIES: usize = 4096;
// 1536 default-queue 4 KiB receive buffers (matching Linux default amsdu_size=0 -> IWL_AMSDU_4K),
// leaving >3.5 MiB for BZ firmware staging in the 12 MiB DMA arena.
pub const RX0_BUFFERS: usize = 1536;
pub const RX1_BUFFERS: usize = 0;
const RX_BUFFERS: usize = RX0_BUFFERS + RX1_BUFFERS;
pub const INITIAL_RX_WRITE: u32 = ((RX0_BUFFERS as u32 - 1) / 8) * 8;
pub const INITIAL_RX1_WRITE: u32 = if RX1_BUFFERS > 0 { ((RX1_BUFFERS as u32 - 1) / 8) * 8 } else { 0 };
pub const BOOT_STAGE_MIRROR: usize = INFO;
pub const SCRATCH_MAC_ID: usize = SCRATCH;
pub const RX_HEAD: usize = HEAD;
pub const RX1_HEAD: usize = HEAD + 2;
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
const MGMT_TFD: usize = RECEIVE + RX_BUFFERS * RX_BUF_BYTES;
const MGMT_COUNTS: usize = MGMT_TFD + 128 * 256;
// One synchronous management transmission may be outstanding.
pub const MGMT_PACKET: usize = MGMT_COUNTS + 2 * PAGE;
// Dedicated QoS data TX ring (TID 0) with 1024 TFDs (cb_size=7, matching iwlmvm)
// and 512 pipelined 6 KiB slots (supporting up to 3-subframe TX A-MSDUs).
pub const DATA_TFD_ENTRIES: usize = 1024;
pub const DATA_TX_SLOTS: usize = 512;
pub const DATA_PACKET_STRIDE: usize = 6144;
const DATA_TFD: usize = MGMT_PACKET + PAGE;
const DATA_COUNTS: usize = DATA_TFD + DATA_TFD_ENTRIES * 256;
pub const DATA_PACKETS: usize = DATA_COUNTS + 2 * PAGE;
const IMAGE: usize = DATA_PACKETS + DATA_TX_SLOTS * DATA_PACKET_STRIDE;

pub fn data_packet_offset(write: u16) -> usize {
    DATA_PACKETS + (usize::from(write) % DATA_TX_SLOTS) * DATA_PACKET_STRIDE
}

pub struct ManagementTransfer {
    pub header: [u8; 60],
    pub header_len: usize,
    pub mac_header_len: usize,
    pub descriptor: [u8; 32],
    pub slot: usize,
    pub count: usize,
}

pub struct DataTransfer {
    pub header: [u8; 60],
    pub header_len: usize,
    pub mac_header_len: usize,
    pub descriptor: [u8; 32],
    pub packet_offset: usize,
    pub slot: usize,
    pub count: usize,
}

/// Build TX_CMD v10/v11 for open authentication, association, Action, or EAPOL frames.
/// The first twenty bytes include the firmware's writable security bookkeeping.
/// The remaining command and MAC header form TB1, and the frame body forms TB2.
pub fn management_transfer(base: u64, queue: u16, write: u16, frame: &[u8], channel: u8,
                           antennas: u32, firmware_data_rate: bool) -> Option<ManagementTransfer> {
    let qos = frame.first().copied() == Some(0x88);
    let mac_hdr = if qos { 26usize } else { 24usize };
    if !(1..512).contains(&queue) || frame.len() <= mac_hdr || frame.len() > PAGE - 64 + mac_hdr
        || !matches!((frame[0], frame[1]), (0 | 0xb0 | 0xd0, 0) | (8, 1 | 0x41) | (0x88, 1)) || channel == 0 { return None; }
    let antennas = antennas & 3;
    if antennas == 0 { return None; }
    let antenna = 1u32 << antennas.trailing_zeros();
    let index = usize::from(write) % 128;
    let mut header = [0u8; 60];
    header[..4].copy_from_slice(&[0x1c, 0, index as u8, (queue & 31) as u8]);
    header[4..6].copy_from_slice(&(frame.len() as u16).to_le_bytes());
    header[6] = if frame[1] & 0x40 != 0 { 1 } else { 3 }; // host rate; firmware encrypts protected frames
    let offload_words = (mac_hdr / 2) as u32;
    let offload_pad = if mac_hdr % 4 != 0 { 1u32 << 13 } else { 0 }; // TX_CMD_OFFLD_PAD
    header[8..12].copy_from_slice(&((offload_words << 8) | offload_pad).to_le_bytes());
    let rate = (antenna << 14) | (u32::from(channel > 14) << 8);
    if firmware_data_rate && frame[1] & 0x40 != 0 {
        header[6] = 0; // Protected data uses the associated station's TLC table.
    } else if firmware_data_rate && matches!(frame[0], 0 | 0xd0 | 0x88) {
        // AssocReq, Action (ADDBA Resp), and QoS EAPOL use ENCRYPT_DIS | HIGH_PRI with FW rate selection (matching iwlmvm).
        header[6] = 6;
    } else {
        header[20..24].copy_from_slice(&rate.to_le_bytes());
    }
    header[32..32 + mac_hdr].copy_from_slice(&frame[..mac_hdr]);
    let header_len = (32 + mac_hdr).next_multiple_of(4);
    let tb1_len = (header_len - 20) as u16;
    let mut descriptor = [0; 32];
    descriptor[0] = 3;
    let packet = base.checked_add(MGMT_PACKET as u64)?;
    for (entry, (offset, len)) in descriptor[2..].chunks_exact_mut(10)
        .zip([(0, 20u16), (20, tb1_len), (64, (frame.len() - mac_hdr) as u16)]) {
        let address = packet.checked_add(offset)?;
        if address >> 32 != address.checked_add(u64::from(len)-1)? >> 32 { return None; }
        entry[..2].copy_from_slice(&len.to_le_bytes());
        entry[2..].copy_from_slice(&address.to_le_bytes());
    }
    Some(ManagementTransfer { header, header_len, mac_header_len: mac_hdr, descriptor,
                              slot: MGMT_TFD + index * 256, count: MGMT_COUNTS + index * 2 })
}

/// Build TX_CMD v10/v11 for a pipelined data queue (TID 0) supporting both
/// 24-byte non-QoS and 26-byte QoS Data (`0x88`) protected MPDUs.
pub fn data_transfer(
    base: u64,
    queue: u16,
    write: u16,
    frame: &[u8],
    channel: u8,
    antennas: u32,
    firmware_data_rate: bool,
) -> Option<DataTransfer> {
    data_transfer_csum(base, queue, write, frame, channel, antennas, firmware_data_rate, false)
}

/// Build TX_CMD v10/v11 for a pipelined data queue with optional hardware
/// IPv4 L4 (and L3 for A-MSDU) checksum offload matching `iwl_mvm_tx_csum`.
pub fn data_transfer_csum(
    base: u64,
    queue: u16,
    write: u16,
    frame: &[u8],
    channel: u8,
    antennas: u32,
    firmware_data_rate: bool,
    ipv4_l4_csum: bool,
) -> Option<DataTransfer> {
    let qos = frame.first().copied() == Some(0x88);
    let mac_hdr = if qos { 26usize } else { 24usize };
    if !(1..512).contains(&queue)
        || frame.len() <= mac_hdr
        || frame.len() > DATA_PACKET_STRIDE - 64 + mac_hdr
        || !matches!((frame[0], frame[1]), (8 | 0x88, 0x41))
        || channel == 0
    {
        return None;
    }
    let antennas = antennas & 3;
    if antennas == 0 {
        return None;
    }
    let antenna = 1u32 << antennas.trailing_zeros();
    let index = usize::from(write) % DATA_TFD_ENTRIES;
    let mut header = [0u8; 60];
    header[..4].copy_from_slice(&[0x1c, 0, index as u8, (queue & 31) as u8]);
    header[4..6].copy_from_slice(&(frame.len() as u16).to_le_bytes());
    header[6] = if firmware_data_rate { 0 } else { 1 };
    let amsdu = qos && frame.get(24).is_some_and(|qc| qc & 0x80 != 0);
    let offload_words = (mac_hdr / 2) as u32;
    let mut offload_flags = if amsdu {
        1u32 << 14 // TX_CMD_OFFLD_AMSDU (no PAD; 14-byte A-MSDU subframe header aligns payload)
    } else if mac_hdr % 4 != 0 {
        1u32 << 13 // TX_CMD_OFFLD_PAD
    } else {
        0
    };
    if ipv4_l4_csum {
        // TX_CMD_OFFLD_IP_HDR = 4 words (8B SNAP), TX_CMD_OFFLD_L4_EN = BIT(6),
        // and TX_CMD_OFFLD_L3_EN = BIT(7) for IPv4 A-MSDU (matching mvm/tx.c:103-116).
        offload_flags |= (4u32 << 0) | (1u32 << 6);
        if amsdu {
            offload_flags |= 1u32 << 7;
        }
    }
    header[8..12].copy_from_slice(&((offload_words << 8) | offload_flags).to_le_bytes());
    if !firmware_data_rate {
        let rate = (antenna << 14) | (u32::from(channel > 14) << 8);
        header[20..24].copy_from_slice(&rate.to_le_bytes());
    }
    header[32..32 + mac_hdr].copy_from_slice(&frame[..mac_hdr]);
    // Write 4-byte aligned header_len to DMA, while TB1 omits the 2-byte pad for A-MSDU.
    let header_len = (32 + mac_hdr).next_multiple_of(4); // 56 (non-QoS) or 60 (QoS)
    let tb1_len = if amsdu {
        (32 + mac_hdr - 20) as u16 // 38 bytes (20B TB0 + 38B TB1 = 58B = 32B cmd + 26B QoS hdr)
    } else {
        (header_len - 20) as u16
    };
    let body_len = (frame.len() - mac_hdr) as u16;
    let packet_offset = data_packet_offset(write);
    let packet = base.checked_add(packet_offset as u64)?;
    let mut descriptor = [0u8; 32];
    descriptor[0] = 3;
    for (entry, (offset, len)) in descriptor[2..]
        .chunks_exact_mut(10)
        .zip([(0u64, 20u16), (20, tb1_len), (64, body_len)])
    {
        let address = packet.checked_add(offset)?;
        if address >> 32 != address.checked_add(u64::from(len) - 1)? >> 32 {
            return None;
        }
        entry[..2].copy_from_slice(&len.to_le_bytes());
        entry[2..].copy_from_slice(&address.to_le_bytes());
    }
    Some(DataTransfer {
        header,
        header_len,
        mac_header_len: mac_hdr,
        descriptor,
        packet_offset,
        slot: DATA_TFD + index * 256,
        count: DATA_COUNTS + index * 2,
    })
}

#[test]
fn authentication_transfer_preserves_mpdu_and_command_layout() {
    let mut frame = [0x42; 30];
    frame[..2].copy_from_slice(&[0xb0, 0]);
    let transfer = management_transfer(0x100000, 1, 128, &frame, 36, 2, true).unwrap();
    assert_eq!(&transfer.header[..8], &[0x1c,0,0,1,30,0,3,0]);
    assert_eq!(&transfer.header[20..24], &0x8100u32.to_le_bytes());
    assert_eq!(transfer.header_len, 56);
    assert_eq!(&transfer.header[32..56], &frame[..24]);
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
    // QoS Data frame (26-byte MAC header) sets TX_CMD_OFFLD_MH_SIZE=13 | TX_CMD_OFFLD_PAD (bit 13) and 40B TB1
    let mut qos = [0x55u8; 40];
    qos[..2].copy_from_slice(&[0x88, 0x41]);
    qos[24] = 0x00; // TID 0, non-A-MSDU
    let qtx = data_transfer(0x100000, 2, 0, &qos, 36, 3, true).unwrap();
    assert_eq!(u32::from_le_bytes(qtx.header[8..12].try_into().unwrap()), (13 << 8) | (1 << 13));
    assert_eq!(qtx.header_len, 60);
    assert_eq!(u16::from_le_bytes(qtx.descriptor[12..14].try_into().unwrap()), 40);
    assert_eq!(u16::from_le_bytes(qtx.descriptor[22..24].try_into().unwrap()), 14);
    // QoS A-MSDU frame sets TX_CMD_OFFLD_AMSDU (bit 14), clears PAD, and uses 38B unpadded TB1
    qos[24] = 0x80; // TID 0 | A-MSDU Present
    let atx = data_transfer(0x100000, 2, 1, &qos, 36, 3, true).unwrap();
    assert_eq!(u32::from_le_bytes(atx.header[8..12].try_into().unwrap()), (13 << 8) | (1 << 14));
    assert_eq!(atx.header_len, 60);
    assert_eq!(u16::from_le_bytes(atx.descriptor[12..14].try_into().unwrap()), 38);
    assert_eq!(u16::from_le_bytes(atx.descriptor[22..24].try_into().unwrap()), 14);
    // Hardware TX L4 (+ L3 for A-MSDU) checksum offload flags matching iwlmvm
    let atx_csum = data_transfer_csum(0x100000, 2, 1, &qos, 36, 3, true, true).unwrap();
    assert_eq!(
        u32::from_le_bytes(atx_csum.header[8..12].try_into().unwrap()),
        (13 << 8) | (1 << 14) | (4 << 0) | (1 << 6) | (1 << 7)
    );
    qos[24] = 0x00;
    let qtx_csum = data_transfer_csum(0x100000, 2, 0, &qos, 36, 3, true, true).unwrap();
    assert_eq!(
        u32::from_le_bytes(qtx_csum.header[8..12].try_into().unwrap()),
        (13 << 8) | (1 << 13) | (4 << 0) | (1 << 6)
    );
    // Verify 4 KiB RB pool and 512x6 KiB TX slots fit comfortably inside the 12 MiB DMA arena.
    assert_eq!(RX_BUF_BYTES, 4096);
    assert!(IMAGE + 2 * 1024 * 1024 < PNVM_DESCRIPTOR);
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

/// SCD_QUEUE_CONFIG_CMD v3 for the pipelined QoS Best-Effort data queue (TID 0).
pub fn data_queue(base: u64, station: u8) -> Option<[u8; 36]> {
    let mask = 1u32.checked_shl(u32::from(station))?;
    let mut cmd = [0; 36];
    cmd[4..8].copy_from_slice(&mask.to_le_bytes());
    cmd[8] = 0; // TID 0 (AC_BE)
    cmd[16..20].copy_from_slice(&((DATA_TFD_ENTRIES.ilog2() - 3) as u32).to_le_bytes()); // log2(256) - 3 = 5
    cmd[20..28].copy_from_slice(&base.checked_add(DATA_COUNTS as u64)?.to_le_bytes());
    cmd[28..36].copy_from_slice(&base.checked_add(DATA_TFD as u64)?.to_le_bytes());
    Some(cmd)
}

/// RX_BAID_ALLOCATION_CONFIG_CMD v2 (`DATA_PATH_GROUP = 5, opcode = 0x16`).
pub fn rx_baid_add(station: u8, tid: u8, ssn: u16, win_size: u16) -> Option<[u8; 16]> {
    let mask = 1u32.checked_shl(u32::from(station))?;
    if tid >= 16 || win_size == 0 {
        return None;
    }
    let mut cmd = [0u8; 16];
    // action = 0 (IWL_RX_BAID_ACTION_ADD)
    cmd[4..8].copy_from_slice(&mask.to_le_bytes());
    cmd[8] = tid;
    cmd[12..14].copy_from_slice(&ssn.to_le_bytes());
    cmd[14..16].copy_from_slice(&win_size.to_le_bytes());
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

/// Parse a TX_RSP completion on the pipelined data queue and return the
/// hardware-retired SSN along with the transmission telemetry report.
pub fn data_completion(payload: &[u8], queue: u16) -> Option<(u16, TxReport)> {
    let fields = payload.first_chunk::<48>()?;
    let frame_count = usize::from(fields[0]);
    let word = |i: usize| u16::from_le_bytes([fields[i], fields[i + 1]]);
    if frame_count == 0 || word(36) != queue {
        return None;
    }
    // `status` is a variable-length array of `frame_count` 4-byte `agg_tx_status`
    // entries starting at offset 40, immediately followed by `next_reclaimed` (`u32`).
    let ssn_off = 40 + 4 * frame_count;
    let ssn_bytes = payload.get(ssn_off..ssn_off + 2)?;
    let ssn = u16::from_le_bytes([ssn_bytes[0], ssn_bytes[1]]);
    Some((
        ssn,
        TxReport {
            status: fields[40],
            rate_flags: u32::from_le_bytes(fields[4..8].try_into().ok()?),
            retries: fields[3],
            airtime_us: word(8),
        },
    ))
}

/// Parse a `COMPRESSED_BA_RES` (`BA_NOTIF = 0xc5`) notification for `queue`
/// and return `(tfd_index, rate_flags, txed, acked)`.
pub fn compressed_ba_completion(payload: &[u8], queue: u16) -> Option<(u16, u32, u16, u16)> {
    let hdr = payload.first_chunk::<32>()?;
    let txed = u16::from_le_bytes([hdr[14], hdr[15]]);
    let done = u16::from_le_bytes([hdr[16], hdr[17]]);
    let rate_flags = u32::from_le_bytes(hdr[24..28].try_into().ok()?);
    let tfd_cnt = usize::from(u16::from_le_bytes([hdr[28], hdr[29]]));
    for i in 0..tfd_cnt {
        let off = 32 + i * 8;
        let entry = payload.get(off..off + 8)?;
        let q_num = u16::from_le_bytes([entry[0], entry[1]]);
        if q_num == queue {
            let tfd_index = u16::from_le_bytes([entry[2], entry[3]]);
            return Some((tfd_index, rate_flags, txed, done));
        }
    }
    None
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
    let mut agg = [0u8; 64];
    agg[0] = 3; // 3 aggregated frames => next_reclaimed at offset 40 + 12 = 52
    agg[36..38].copy_from_slice(&2u16.to_le_bytes());
    agg[40] = 1;
    agg[52..54].copy_from_slice(&0x0407u16.to_le_bytes());
    assert_eq!(data_completion(&agg, 2).map(|(ssn, r)| (ssn, r.status)), Some((0x0407, 1)));
    let mut ba = [0u8; 40];
    ba[14..16].copy_from_slice(&16u16.to_le_bytes()); // txed
    ba[16..18].copy_from_slice(&16u16.to_le_bytes()); // done
    ba[24..28].copy_from_slice(&0x31dc18u32.to_le_bytes()); // HE 160MHz 2x2 MCS8
    ba[28..30].copy_from_slice(&1u16.to_le_bytes()); // tfd_cnt = 1
    ba[32..34].copy_from_slice(&2u16.to_le_bytes()); // q_num = 2
    ba[34..36].copy_from_slice(&0x0040u16.to_le_bytes()); // tfd_index = 64
    assert_eq!(compressed_ba_completion(&ba, 2), Some((64, 0x31dc18, 16, 16)));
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

#[test]
fn data_queue_baid_and_rfh_queue1_layouts_match_firmware_contract() {
    let base = 0x2000_0000u64;
    let dq = data_queue(base, 0).unwrap();
    assert_eq!(u32::from_le_bytes(dq[4..8].try_into().unwrap()), 1);
    assert_eq!(dq[8], 0); // TID 0
    assert_eq!(u32::from_le_bytes(dq[16..20].try_into().unwrap()), 7); // log2(1024) - 3
    let rfh = rfh_queue_config_cmd(base);
    assert_eq!((rfh[0], rfh[4]), (1, 1));
    assert_eq!(u64::from_le_bytes(rfh[8..16].try_into().unwrap()), base + RX1_HEAD as u64);
    assert_eq!(u64::from_le_bytes(rfh[16..24].try_into().unwrap()), base + FREE1 as u64);
    assert_eq!(u64::from_le_bytes(rfh[24..32].try_into().unwrap()), base + USED1 as u64);
    let baid = rx_baid_add(0, 0, 42, 256).unwrap();
    assert_eq!(u32::from_le_bytes(baid[0..4].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(baid[4..8].try_into().unwrap()), 1);
    assert_eq!(baid[8], 0);
    assert_eq!(u16::from_le_bytes([baid[12], baid[13]]), 42);
    assert_eq!(u16::from_le_bytes([baid[14], baid[15]]), 256);
    assert!(rx_baid_add(0, 16, 0, 64).is_none());
    assert!(rx_baid_add(0, 0, 0, 0).is_none());
}
const DRAM_MAP: usize = 124;
const SCRATCH_COMMON: usize = DRAM_MAP + 3 * 512;
const SCRATCH_FULL: usize = SCRATCH_COMMON + 8 * 8;

pub const DMA_BYTES: usize = 12 * 1024 * 1024;

pub const PNVM_DESCRIPTOR: usize = DMA_BYTES - 16 * PAGE;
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
    if base == 0 || base % PAGE as u64 != 0 || arena.len() < PNVM_DATA {
        return Err(Error::DmaRange);
    }
    let end = base.checked_add(IMAGE as u64 - 1).ok_or(Error::DmaRange)?;
    if base >> 32 != end >> 32 { return Err(Error::DmaRange); }
    let (head_area, pnvm_area) = arena.split_at_mut(PNVM_DESCRIPTOR);
    pnvm_area[..PAGE].fill(0);
    let (control, images) = head_area.split_at_mut(IMAGE);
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
    // 4 KiB RB mode (matching Linux default amsdu_size=0 -> IWL_AMSDU_4K), MTR mode, 256B TFDs.
    scratch[8..12].copy_from_slice(&0x000f_0000u32.to_le_bytes());
    scratch[48..56].copy_from_slice(&addr(FREE));
    for (slot, bank) in scratch[DRAM_MAP..SCRATCH_COMMON].chunks_exact_mut(512).zip(map) {
        slot.copy_from_slice(&bank);
    }
    for i in 0..RX0_BUFFERS {
        let offset = FREE + 16 * i;
        control[offset..offset + 2].copy_from_slice(&((i + 1) as u16).to_le_bytes());
        control[offset + 8..offset + 16].copy_from_slice(&addr(RECEIVE + i * RX_BUF_BYTES));
    }
    for i in 0..RX1_BUFFERS {
        let buf_idx = RX0_BUFFERS + i;
        let offset = FREE1 + 16 * i;
        control[offset..offset + 2].copy_from_slice(&((buf_idx + 1) as u16).to_le_bytes());
        control[offset + 8..offset + 16].copy_from_slice(&addr(RECEIVE + buf_idx * RX_BUF_BYTES));
    }
    Ok(BootContext { context_address: base, loader })
}

/// Build `RFH_QUEUE_CONFIG_CMD` (`DATA_PATH_GROUP = 5, opcode = 0x0d`, 36 bytes)
/// configuring RSS data RX queue 1 (`q_num = 1`), matching `iwl_configure_rxq`.
pub fn rfh_queue_config_cmd(base: u64) -> [u8; 36] {
    let mut cmd = [0u8; 36];
    cmd[0] = 1; // num_queues = 1
    cmd[4] = 1; // q_num = 1
    cmd[8..16].copy_from_slice(&(base + RX1_HEAD as u64).to_le_bytes());
    cmd[16..24].copy_from_slice(&(base + FREE1 as u64).to_le_bytes());
    cmd[24..32].copy_from_slice(&(base + USED1 as u64).to_le_bytes());
    // cmd[32..36] = fr_bd_wid = 0 (updated via HBUS_TARG_WRPTR doorbell)
    cmd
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

pub fn free_slot_q(queue: u8, index: usize) -> Option<usize> {
    let base = if queue == 0 { FREE } else { FREE1 };
    (index < RX_ENTRIES).then(|| base + 16 * index)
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

pub fn completion_slot_q(queue: u8, index: usize) -> Option<usize> {
    let base = if queue == 0 { USED } else { USED1 };
    (index < RX_ENTRIES).then(|| base + 4 * index)
}

pub fn receive_buffer(id: u16) -> Option<usize> {
    let index = usize::from(id).checked_sub(1)?;
    (index < RX_BUFFERS).then(|| RECEIVE + RX_BUF_BYTES * index)
}
