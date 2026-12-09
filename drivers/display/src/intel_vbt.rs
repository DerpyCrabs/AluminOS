//! Connector wiring published by Intel firmware in BDB General Definitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connector {
    pub device_type: u16,
    pub dvo_port: u8,
    pub ddc_pin: u8,
    pub aux_channel: u8,
    pub legacy_tc: bool,
    pub lane_reversal: bool,
}

fn word(data: &[u8], offset: usize) -> Option<usize> {
    Some(u16::from_le_bytes(data.get(offset..offset + 2)?.try_into().ok()?) as usize)
}

/// Modern VBTs (BDB 158+) carry the AUX channel in the child device record.
/// The returned identifiers use firmware numbering, before platform mapping.
pub fn connectors(vbt: &[u8]) -> Option<impl Iterator<Item = Connector> + '_> {
    if !vbt.starts_with(b"$VBT") { return None; }
    let header = word(vbt, 22)?;
    let vbt = vbt.get(..word(vbt, 24)?)?;
    let offset = u32::from_le_bytes(vbt.get(28..32)?.try_into().ok()?) as usize;
    if header < 32 || offset < header { return None; }
    let bdb = vbt.get(offset..)?;
    if !bdb.starts_with(b"BIOS_DATA_BLOCK ") || word(bdb, 16)? < 158 { return None; }
    let version = word(bdb, 16)?;
    let start = word(bdb, 18)?;
    if start < 22 { return None; }
    let mut blocks = bdb.get(start..word(bdb, 20)?)?;
    loop {
        let id = *blocks.first()?;
        let mut len = word(blocks, 1)?;
        let payload = blocks.get(3..)?;
        // MIPI sequence v3 uses a 32-bit length inside the payload.
        if id == 53 && *payload.first()? >= 3 {
            len = u32::from_le_bytes(payload.get(1..5)?.try_into().ok()?) as usize;
        }
        let block = payload.get(..len)?;
        if id == 2 {
            let stride = usize::from(*block.get(4)?);
            let children = block.get(5..)?;
            if stride < 26 || children.len() % stride != 0 { return None; }
            return Some(children.chunks_exact(stride).filter_map(move |c| {
                let device_type = u16::from_le_bytes([c[2], c[3]]);
                (device_type != 0).then_some(Connector {
                    device_type, dvo_port: c[16], ddc_pin: c[19], aux_channel: c[25],
                    legacy_tc: c.get(33).is_some_and(|flags| version >= 195 && flags & (if version >= 209 {3} else {1}) == 0),
                    lane_reversal: c[23] & 0x02 != 0,
                })
            }));
        }
        blocks = payload.get(len..)?;
    }
}

/// Physical extent of the raw VBT advertised by the Intel graphics OpRegion.
/// The caller must admit it as read-only firmware memory before mapping it.
pub fn raw_vbt_range(asls: u64, opregion: &[u8]) -> Option<core::ops::Range<u64>> {
    if asls == 0 || !opregion.starts_with(b"IntelGraphicsMem") { return None; }
    let size_kib = u32::from_le_bytes(opregion.get(16..20)?.try_into().ok()?);
    let major = *opregion.get(23)?;
    let minor = *opregion.get(22)?;
    let mailboxes = u32::from_le_bytes(opregion.get(88..92)?.try_into().ok()?);
    if size_kib < 8 || major < 2 || mailboxes & 4 == 0 { return None; }
    let rvda = u64::from_le_bytes(opregion.get(0x3ba..0x3c2)?.try_into().ok()?);
    let rvds = u32::from_le_bytes(opregion.get(0x3c2..0x3c6)?.try_into().ok()?);
    if rvda == 0 || rvds == 0 { return None; }
    let base = if (major, minor) >= (2, 1) {
        if rvda < u64::from(size_kib) * 1024 { return None; }
        asls.checked_add(rvda)?
    } else {
        rvda
    };
    Some(base..base.checked_add(u64::from(rvds))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_vbt_address_changed_from_absolute_to_relative_in_version_2_1() {
        let mut region = [0; 1024];
        region[..16].copy_from_slice(b"IntelGraphicsMem");
        region[16] = 8;
        region[23] = 2;
        region[88] = 4;
        region[0x3ba..0x3c2].copy_from_slice(&8192u64.to_le_bytes());
        region[0x3c2..0x3c6].copy_from_slice(&7680u32.to_le_bytes());
        assert_eq!(raw_vbt_range(4096, &region), Some(8192..15872));
        region[22] = 1;
        assert_eq!(raw_vbt_range(4096, &region), Some(12288..19968));
        assert_eq!(raw_vbt_range(u64::MAX - 8192, &region), None);
        region[0x3bb] = 0;
        assert_eq!(raw_vbt_range(4096, &region), None);
    }

    #[test]
    fn connectors_parses_lane_reversal_from_child_flags_1() {
        let mut vbt = [0u8; 160];
        let vbt_len = vbt.len() as u16;
        vbt[..4].copy_from_slice(b"$VBT");
        vbt[22..24].copy_from_slice(&48u16.to_le_bytes()); // header size
        vbt[24..26].copy_from_slice(&vbt_len.to_le_bytes()); // vbt size
        vbt[28..32].copy_from_slice(&48u32.to_le_bytes()); // bdb offset
        let bdb = &mut vbt[48..];
        let bdb_len = bdb.len() as u16;
        bdb[..16].copy_from_slice(b"BIOS_DATA_BLOCK ");
        bdb[16..18].copy_from_slice(&266u16.to_le_bytes()); // bdb version
        bdb[18..20].copy_from_slice(&24u16.to_le_bytes()); // bdb header size
        bdb[20..22].copy_from_slice(&bdb_len.to_le_bytes()); // bdb size
        // Block 2 (General Definitions) with two 36-byte children (5 + 2*36 = 77 bytes).
        let blk = &mut bdb[24..];
        blk[0] = 2;
        blk[1..3].copy_from_slice(&77u16.to_le_bytes());
        blk[3 + 4] = 36;
        // Child 0: ThinkPad eDP-1 with lane_reversal bit (byte 23 = 0xc2).
        let c0 = &mut blk[3 + 5..3 + 5 + 36];
        c0[2..4].copy_from_slice(&0x1806u16.to_le_bytes());
        c0[16] = 10;
        c0[23] = 0xc2;
        c0[25] = 0x40;
        // Child 1: TC1 without lane reversal (byte 23 = 0xc0).
        let c1 = &mut blk[3 + 5 + 36..3 + 5 + 72];
        c1[2..4].copy_from_slice(&0x68c6u16.to_le_bytes());
        c1[16] = 13;
        c1[23] = 0xc0;
        c1[25] = 0x60;
        c1[33] = 0x03;

        let list: alloc::vec::Vec<_> = connectors(&vbt).unwrap().collect();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].dvo_port, list[0].aux_channel, list[0].lane_reversal), (10, 0x40, true));
        assert_eq!((list[1].dvo_port, list[1].aux_channel, list[1].lane_reversal, list[1].legacy_tc), (13, 0x60, false, false));
    }
}
