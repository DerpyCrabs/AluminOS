//! Connector wiring published by Intel firmware in BDB General Definitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connector {
    pub device_type: u16,
    pub dvo_port: u8,
    pub ddc_pin: u8,
    pub aux_channel: u8,
    pub legacy_tc: bool,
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
}
