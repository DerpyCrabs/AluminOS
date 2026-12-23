// SPDX-License-Identifier: GPL-2.0
//! Replayable MMU fault buffer (NVC369) wire encoding/decoding and MMU fault
//! replay command encoding for Turing/Ampere/Ada/Hopper+ GPUs.
//! Sources: R615 clc369.h, dev_vm.h, ctrl2080internal.h, uvm_turing_fault_buffer.c.
#![forbid(unsafe_code)]

pub(crate) const PAGE: usize = 4096;
pub(crate) const ENTRY_BYTES: usize = 32; // NVC369_BUF_SIZE
pub(crate) const MAX_PAGES: usize = 256; // NV2080_CTRL_INTERNAL_GMMU_FAULT_BUFFER_MAX_PAGES

pub(crate) const CMD_GMMU_STATIC_INFO: u32 = 0x20800a59;
pub(crate) const CMD_REGISTER_FAULT_BUFFER: u32 = 0x20800a9b;
pub(crate) const CMD_UNREGISTER_FAULT_BUFFER: u32 = 0x20800a9c;
pub(crate) const REGISTER_BYTES: usize = 16 + MAX_PAGES * 8; // 2064
pub(crate) const STATIC_INFO_BYTES: usize = 16;

// NV_VIRTUAL_FUNCTION_PRIV_MMU_FAULT_BUFFER_* for index 1 (REPLAYABLE_FAULT_BUFFER).
pub(crate) const VF_FAULT_LO: usize = 0xb83020;
pub(crate) const VF_FAULT_HI: usize = 0xb83024;
pub(crate) const VF_FAULT_GET: usize = 0xb83028;
pub(crate) const VF_FAULT_PUT: usize = 0xb8302c;
pub(crate) const VF_FAULT_SIZE: usize = 0xb83030;
pub(crate) const PTR_MASK: u32 = 0x000f_ffff;
pub(crate) const GET_OVERFLOW_CLEAR: u32 = 1 << 31;

/// Parsed 32-byte NVC369 replayable fault buffer entry.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FaultPacket {
    /// 4 KiB-aligned GPU physical address of the faulting channel's instance block.
    pub inst_ptr: u64,
    /// Instance block aperture (0 = VID_MEM, 2 = SYS_COH, 3 = SYS_NCOH).
    pub inst_aperture: u8,
    /// Canonical 4 KiB-aligned faulting GPU virtual address.
    pub fault_va: u64,
    /// NVC369 fault type (0 = PDE, 2 = PTE, 0xa = RO_VIOLATION, 0xb = ATOMIC_VIOLATION).
    pub fault_type: u8,
    /// NVC369 access type (0 = READ, 1 = WRITE, 2 = ATOMIC, 3 = PREFETCH).
    pub access_type: u8,
    /// True if hardware expects a replayable fault replay to resume execution.
    pub replayable: bool,
    /// NVC369 client unit ID.
    pub client_id: u8,
    /// NVC369 client type (`0 = GPC`, `1 = HUB`).
    pub client_type: u8,
    /// NVC369 GPC ID.
    pub gpc_id: u8,
}

impl FaultPacket {
    /// Whether the fault requires write permission on the mapped page.
    pub fn is_write(&self) -> bool {
        matches!(self.access_type, 1 | 2) || matches!(self.fault_type, 0xa | 0xb)
    }
}

/// Sign-extend a 49-bit GPU virtual address to canonical 64-bit form.
pub(crate) fn canonical_va(va: u64) -> u64 {
    let masked = va & ((1u64 << 49) - 1);
    if (masked >> 48) & 1 != 0 {
        masked | !((1u64 << 49) - 1)
    } else {
        masked
    }
}

/// Inspect word 7 bit 31 (NVC369_BUF_ENTRY_VALID).
pub(crate) fn entry_valid(raw: &[u8; ENTRY_BYTES]) -> bool {
    let w7 = u32::from_le_bytes([raw[28], raw[29], raw[30], raw[31]]);
    (w7 >> 31) != 0
}

/// Decode a valid 32-byte NVC369 fault packet. Returns None if VALID is 0.
pub(crate) fn parse_entry(raw: &[u8; ENTRY_BYTES]) -> Option<FaultPacket> {
    let w = |i: usize| {
        u32::from_le_bytes([raw[i * 4], raw[i * 4 + 1], raw[i * 4 + 2], raw[i * 4 + 3]])
    };
    let w7 = w(7);
    if (w7 >> 31) == 0 {
        return None;
    }
    let w0 = w(0);
    let w1 = w(1);
    let w2 = w(2);
    let w3 = w(3);
    let inst_ptr = (u64::from(w1) << 32) | u64::from(w0 & !0xfff);
    let inst_aperture = ((w0 >> 8) & 3) as u8;
    let raw_va = (u64::from(w3) << 32) | u64::from(w2 & !0xfff);
    Some(FaultPacket {
        inst_ptr,
        inst_aperture,
        fault_va: canonical_va(raw_va),
        fault_type: (w7 & 0x1f) as u8,
        access_type: ((w7 >> 16) & 0xf) as u8,
        replayable: ((w7 >> 7) & 1) != 0,
        client_id: ((w7 >> 8) & 0x7f) as u8,
        client_type: ((w7 >> 20) & 1) as u8,
        gpc_id: ((w7 >> 24) & 0x1f) as u8,
    })
}

/// Parse replayableFaultBufferSize from NV2080_CTRL_CMD_INTERNAL_GMMU_GET_STATIC_INFO.
pub(crate) fn parse_static_size(reply: &[u8]) -> Option<usize> {
    if reply.len() < 4 {
        return None;
    }
    let bytes = u32::from_le_bytes([reply[0], reply[1], reply[2], reply[3]]) as usize;
    if bytes < PAGE || bytes % PAGE != 0 || bytes / PAGE > MAX_PAGES {
        return None;
    }
    Some(bytes)
}

/// Encode NV2080_CTRL_INTERNAL_GMMU_REGISTER_FAULT_BUFFER_PARAMS (2064 bytes).
pub(crate) fn encode_register(
    out: &mut [u8],
    client: u32,
    object: u32,
    buffer_bytes: usize,
    dma_base: u64,
) -> Option<()> {
    if out.len() != REGISTER_BYTES
        || buffer_bytes < PAGE
        || buffer_bytes % PAGE != 0
        || buffer_bytes / PAGE > MAX_PAGES
        || dma_base == 0
        || dma_base & (PAGE as u64 - 1) != 0
    {
        return None;
    }
    out.fill(0);
    out[0..4].copy_from_slice(&client.to_le_bytes());
    out[4..8].copy_from_slice(&object.to_le_bytes());
    out[8..12].copy_from_slice(&(buffer_bytes as u32).to_le_bytes());
    let pages = buffer_bytes / PAGE;
    for i in 0..pages {
        let addr = dma_base.checked_add((i * PAGE) as u64)?;
        let off = 16 + i * 8;
        out[off..off + 8].copy_from_slice(&addr.to_le_bytes());
    }
    Some(())
}

/// Encode NV_VIRTUAL_FUNCTION_PRIV_MMU_INVALIDATE_{PDB,UPPER,trigger} words
/// for replayable fault replay (`REPLAY_START` or `REPLAY_START_ACK_ALL`).
/// Uses ALL_PDB + ALL_VA + SYS_MEMBAR + ACK_GLOBALLY + TRIGGER so all stalled
/// uTLBs across every GPC resume cleanly after PTE updates.
pub(crate) fn replay_words(ack_all: bool) -> [u32; 3] {
    let replay = if ack_all { 2u32 } else { 1u32 }; // START_ACK_ALL=2, START=1
    let ctrl = (1u32 << 31) // TRIGGER_TRUE
        | (1u32 << 7) // ACK_GLOBALLY
        | (1u32 << 6) // SYS_MEMBAR_TRUE
        | (replay << 3) // REPLAY
        | (1u32 << 1) // ALL_PDB_TRUE
        | 1u32; // ALL_VA_TRUE
    [0, 0, ctrl]
}

/// Encode NV_VIRTUAL_FUNCTION_PRIV_MMU_INVALIDATE words for targeted fault
/// cancellation (`REPLAY_CANCEL_TARGETED`). Cancels only the stalled uTLB
/// entry identified by `(gpc_id, client_id, client_type)` so unserviceable
/// faults terminate the offending channel without disturbing co-tenants.
pub(crate) fn replay_cancel_targeted(pkt: &FaultPacket) -> [u32; 3] {
    let ctrl = (1u32 << 31) // TRIGGER_TRUE
        | (u32::from(pkt.client_type & 1) << 20) // CANCEL_CLIENT_TYPE (0=GPC, 1=HUB)
        | (u32::from(pkt.gpc_id & 0x1f) << 15) // CANCEL_GPC_ID
        | (u32::from(pkt.client_id & 0x3f) << 9) // CANCEL_CLIENT_ID
        | (1u32 << 7) // ACK_GLOBALLY
        | (1u32 << 6) // SYS_MEMBAR_TRUE
        | (3u32 << 3) // REPLAY_CANCEL_TARGETED
        | (1u32 << 1) // ALL_PDB_TRUE
        | 1u32; // ALL_VA_TRUE
    [0, 0, ctrl]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_nvc369_packet_and_canonical_va() {
        let mut raw = [0u8; ENTRY_BYTES];
        assert!(!entry_valid(&raw));
        assert_eq!(parse_entry(&raw), None);

        // inst_ptr = 0x1_2345_6000 (VID_MEM=0), fault_va = 0x7f12_3456_7000
        let w0: u32 = 0x2345_6000;
        let w1: u32 = 0x0000_0001;
        let w2: u32 = 0x3456_7000;
        let w3: u32 = 0x0000_7f12;
        // NVC369 w7: VALID[31] | GPC_ID[28:24]=3 | ACCESS_TYPE[19:16]=1 (WRITE) |
        // CLIENT[14:8]=0x15 | REPLAYABLE[7]=1 | FAULT_TYPE[4:0]=2 (INVALID_PTE).
        let w7: u32 = (1u32 << 31)
            | (3u32 << 24)
            | (1u32 << 16)
            | (0x15u32 << 8)
            | (1u32 << 7)
            | 2u32;
        for (i, word) in [w0, w1, w2, w3, 0, 0, 0, w7].into_iter().enumerate() {
            raw[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        assert!(entry_valid(&raw));
        let pkt = parse_entry(&raw).unwrap();
        assert_eq!(pkt.inst_ptr, 0x1_2345_6000);
        assert_eq!(pkt.inst_aperture, 0);
        assert_eq!(pkt.fault_va, 0x0000_7f12_3456_7000);
        assert_eq!(pkt.fault_type, 2);
        assert_eq!(pkt.access_type, 1);
        assert!(pkt.replayable);
        assert!(pkt.is_write());
        assert_eq!(pkt.client_id, 0x15);
        assert_eq!(pkt.gpc_id, 3);

        // High canonical VA (bit 48 set -> sign extended).
        assert_eq!(canonical_va(1u64 << 48), 0xffff_0000_0000_0000);
    }

    #[test]
    fn encodes_register_and_replay_words() {
        let mut buf = [0xaa; REGISTER_BYTES];
        encode_register(&mut buf, 0xc1d00001, 0xc100c369, 16384, 0x4000_0000).unwrap();
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 0xc1d00001);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 0xc100c369);
        assert_eq!(u32::from_le_bytes(buf[8..12].try_into().unwrap()), 16384);
        assert_eq!(u32::from_le_bytes(buf[12..16].try_into().unwrap()), 0);
        for i in 0..4u64 {
            let off = 16 + i as usize * 8;
            assert_eq!(
                u64::from_le_bytes(buf[off..off + 8].try_into().unwrap()),
                0x4000_0000 + i * 4096
            );
        }
        assert_eq!(replay_words(true), [0, 0, 0x8000_00d3]);
        assert_eq!(replay_words(false), [0, 0, 0x8000_00cb]);
        let cancel_pkt = FaultPacket {
            client_id: 0x15,
            client_type: 0,
            gpc_id: 3,
            ..FaultPacket::default()
        };
        assert_eq!(
            replay_cancel_targeted(&cancel_pkt),
            [0, 0, 0x8000_00db | (3 << 15) | (0x15 << 9)]
        );
    }
}
