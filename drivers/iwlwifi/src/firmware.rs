//! Intel TLV uCode layout (iwlwifi/fw/file.h). All slices borrow the boot module.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Header,
    Truncated,
    Section,
    Loader,
    DmaRange,
}

pub struct Firmware<'a> {
    pub version: u32,
    pub build: u32,
    pub loader: &'a [u8],
    records: &'a [u8],
}

fn word(bytes: &[u8]) -> Result<u32, Error> {
    let field = bytes.first_chunk::<4>().ok_or(Error::Truncated)?;
    Ok(u32::from_le_bytes(*field))
}

fn record(bytes: &[u8]) -> Result<(u32, &[u8], &[u8]), Error> {
    let (header, data) = bytes.split_at_checked(8).ok_or(Error::Truncated)?;
    let kind = word(header)?;
    let length = word(&header[4..])? as usize;
    let aligned = length.checked_add(3).ok_or(Error::Truncated)? & !3;
    let (padded, rest) = data.split_at_checked(aligned).ok_or(Error::Truncated)?;
    Ok((kind, &padded[..length], rest))
}

impl<'a> Firmware<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let (header, records) = bytes.split_at_checked(88).ok_or(Error::Header)?;
        if word(header)? != 0 || word(&header[4..])? != 0x0a4c5749 {
            return Err(Error::Header);
        }
        let mut loader = None;
        let mut sections = 0;
        let mut remaining = records;
        while !remaining.is_empty() {
            let (kind, data, rest) = record(remaining)?;
            match kind {
                19 => {
                    word(data).map_err(|_| Error::Section)?;
                    sections += 1usize;
                }
                52 => {
                    if data.is_empty() || loader.replace(data).is_some() {
                        return Err(Error::Loader);
                    }
                }
                _ => {}
            }
            remaining = rest;
        }
        if sections == 0 {
            return Err(Error::Section);
        }
        Ok(Self {
            version: word(&header[72..])?,
            build: word(&header[76..])?,
            loader: loader.ok_or(Error::Loader)?,
            records,
        })
    }

    fn records_of(&self, kind: u32) -> impl Iterator<Item = &[u8]> {
        let mut remaining = self.records;
        core::iter::from_fn(move || {
            while !remaining.is_empty() {
                let (tag, data, rest) = record(remaining).expect("validated immutable firmware");
                remaining = rest;
                if tag == kind { return Some(data); }
            }
            None
        })
    }

    pub fn command_version(&self, group: u8, opcode: u8) -> Option<u8> {
        self.records_of(48).flat_map(|data| data.chunks_exact(4))
            .find(|entry| entry[..2] == [opcode, group]).map(|entry| entry[2])
    }

    pub fn has_capability(&self, bit: u32) -> bool {
        self.records_of(30).any(|entry| entry.len() == 8 &&
            word(entry) == Ok(bit / 32) && word(&entry[4..]).is_ok_and(|bits| bits & (1 << (bit % 32)) != 0))
    }

    /// Build `PHY_CONFIGURATION_CMD v3` (`LEGACY_GROUP = 1, opcode = 0x6a`, 28 bytes)
    /// from the firmware's `PHY_SKU` (TLV 23) and `DEF_CALIB` (TLV 22, regular uCode)
    /// records so the radio executes its full RF/IQ/DC/AGC calibration before scanning.
    pub fn phy_config_cmd(&self) -> Option<[u8; 28]> {
        let phy_cfg = self.records_of(23)
            .find_map(|data| (data.len() >= 4).then(|| word(data).ok()).flatten())?;
        let (flow, event) = self.records_of(22)
            .find_map(|data| {
                if data.len() >= 12 && word(data) == Ok(0) {
                    Some((word(&data[4..]).ok()?, word(&data[8..]).ok()?))
                } else {
                    None
                }
            })
            .unwrap_or((0, 0));
        let mut cmd = [0u8; 28];
        cmd[0..4].copy_from_slice(&phy_cfg.to_le_bytes());
        cmd[4..8].copy_from_slice(&flow.to_le_bytes());
        cmd[8..12].copy_from_slice(&event.to_le_bytes());
        Some(cmd)
    }

    /// Device SRAM locations supplied by the firmware debug-region TLVs.
    pub fn error_tables(&self) -> impl Iterator<Item = (u8, u32)> + '_ {
        let mut remaining = self.records;
        core::iter::from_fn(move || {
            while !remaining.is_empty() {
                let (kind, data, rest) = record(remaining).expect("validated immutable firmware");
                remaining = rest;
                if kind != 0x1000008 || data.len() < 64 || data[12] != 17
                    || !matches!(data[13], 5 | 7 | 10 | 14 | 16 | 18 | 20) {
                    continue;
                }
                let base = word(&data[52..]).ok()?;
                let size = word(&data[56..]).ok()?;
                let offset = word(&data[60..]).ok()?;
                if let Some(address) = base.checked_add(offset) {
                    let address = address & 0x3fffffff;
                    if address != 0 && address % 4 == 0 && size >= 8 {
                        return Some((data[13], address));
                    }
                }
            }
            None
        })
    }

    /// Preserve wire order, including CPU and paging separator records.
    pub fn runtime_sections(&self) -> impl Iterator<Item = (u32, &'a [u8])> {
        let mut remaining = self.records;
        core::iter::from_fn(move || {
            while !remaining.is_empty() {
                let (kind, data, rest) = record(remaining).expect("validated immutable firmware");
                remaining = rest;
                if kind == 19 {
                    return Some((word(data).expect("validated section address"), &data[4..]));
                }
            }
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec;

    #[test]
    fn chunks_skip_separators_and_restart_each_bank_index() {
        let mut image = vec![0; 88];
        image[4..8].copy_from_slice(&0x0a4c5749u32.to_le_bytes());
        image.extend([52,0,0,0, 1,0,0,0, 1,0,0,0]);
        for address in [0u32, 8, 0xffffcccc, 0, 0xaaaabbbb, 0] {
            image.extend([19,0,0,0, 8,0,0,0]);
            image.extend(address.to_le_bytes());
            image.extend([1,2,3,4]);
        }
        let firmware = Firmware::parse(&image).unwrap();
        let chunks: std::vec::Vec<_> = firmware.chunks().map(Result::unwrap).collect();
        assert_eq!(chunks.iter().map(|c| (c.bank, c.index)).collect::<std::vec::Vec<_>>(),
                   [(Bank::Lmac,0), (Bank::Lmac,1), (Bank::Umac,0), (Bank::Paging,0)]);
        assert!(chunks.iter().all(|c| c.data == [1,2,3,4]));
        image[108..112].copy_from_slice(&0xaaaabbbbu32.to_le_bytes());
        assert_eq!(Firmware::parse(&image).unwrap().chunks().next(), Some(Err(Error::Section)));
    }

    #[test]
    fn unaligned_loader_and_section_address() {
        let mut image = vec![0; 88];
        image[4..8].copy_from_slice(&0x0a4c5749u32.to_le_bytes());
        image.extend([52,0,0,0, 1,0,0,0, 42,0,0,0]);
        image.extend([19,0,0,0, 5,0,0,0, 0,16,0,0, 85,0,0,0]);
        let firmware = Firmware::parse(&image).unwrap();
        assert_eq!(firmware.loader, [42]);
        assert_eq!(firmware.runtime_sections().next(), Some((4096, &[85][..])));
        let mut arena = [0; 4097];
        let mut map = [[255; 512]; 3];
        let loader = stage(&firmware, 0xfffff000, &mut arena, &mut map).unwrap();
        assert_eq!(loader.address, 0x1_0000_0000);
        assert_eq!((arena[0], arena[4096]), (85, 42));
        assert_eq!(&map[Bank::Lmac as usize][..8], &0xfffff000u64.to_le_bytes());
        assert_eq!(map[Bank::Umac as usize], [0; 512]);
        let saved = map;
        assert!(matches!(stage(&firmware, 4096, &mut arena[..4096], &mut map), Err(Error::DmaRange)));
        assert_eq!(map, saved);
        for end in 0..image.len() {
            assert!(Firmware::parse(&image[..end]).is_err());
        }
        image.extend([52,0,0,0, 1,0,0,0, 42,0,0,0]);
        assert_eq!(Firmware::parse(&image).err(), Some(Error::Loader));
    }

    #[test]
    fn embedded_pnvm_extracts_tlv_74_or_returns_none() {
        let mut image = vec![0; 88];
        image[4..8].copy_from_slice(&0x0a4c5749u32.to_le_bytes());
        image.extend([52,0,0,0, 1,0,0,0, 1,0,0,0]);
        image.extend([19,0,0,0, 8,0,0,0, 0,0,0,0, 1,2,3,4]);
        assert_eq!(Firmware::parse(&image).unwrap().embedded_pnvm(), None);
        image.extend([74,0,0,0, 6,0,0,0, 0xaa,0xbb,0xcc,0xdd,0xee,0xff,0,0]);
        assert_eq!(
            Firmware::parse(&image).unwrap().embedded_pnvm(),
            Some(&[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff][..])
        );
    }
}

/// Indices in Intel's context-info DRAM map, in hardware order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Bank {
    Umac,
    Lmac,
    Paging,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunk<'a> {
    pub bank: Bank,
    pub index: usize,
    pub data: &'a [u8],
}

impl<'a> Firmware<'a> {
    /// The loader consumes payload bytes; the TLV address word identifies
    /// bank boundaries and is never part of a DMA chunk.
    pub fn chunks(&self) -> impl Iterator<Item = Result<Chunk<'a>, Error>> {
        let mut bank = Bank::Lmac;
        let mut index = 0;
        self.runtime_sections().filter_map(move |(address, data)| {
            let next = match address {
                0xffffcccc if bank == Bank::Lmac => Some(Bank::Umac),
                0xaaaabbbb if bank == Bank::Umac => Some(Bank::Paging),
                0xffffcccc | 0xaaaabbbb => return Some(Err(Error::Section)),
                _ => None,
            };
            if let Some(next) = next {
                if index == 0 { return Some(Err(Error::Section)); }
                bank = next;
                index = 0;
                return None;
            }
            if index >= 64 || data.is_empty() || data.len() > 32768 {
                return Some(Err(Error::Section));
            }
            let chunk = Chunk { bank, index, data };
            index += 1;
            Some(Ok(chunk))
        })
    }
}

/// Location of the separately programmed image loader in the DMA arena.
pub struct Loader {
    pub address: u64,
    pub length: usize,
}

/// Populate the context-info DRAM map in hardware byte order. The caller owns
/// the coherent arena and may publish the map to the NIC only after success.
pub fn stage(firmware: &Firmware<'_>, base: u64, arena: &mut [u8],
             map: &mut [[u8; 512]; 3]) -> Result<Loader, Error> {
    let mut cursor = 0usize;
    let mut place = |data: &[u8]| -> Result<u64, Error> {
        let next = base.checked_add(cursor as u64).ok_or(Error::DmaRange)?;
        let mut addr = next.checked_add(4095).ok_or(Error::DmaRange)? & !4095;
        let last = addr.checked_add(data.len() as u64 - 1).ok_or(Error::DmaRange)?;
        if addr >> 32 != last >> 32 {
            addr = last & !0xffff_ffff;
        }
        addr.checked_add(data.len() as u64).ok_or(Error::DmaRange)?;
        let start = usize::try_from(addr - base).map_err(|_| Error::DmaRange)?;
        cursor = start.checked_add(data.len()).ok_or(Error::DmaRange)?;
        arena.get_mut(start..cursor).ok_or(Error::DmaRange)?.copy_from_slice(data);
        Ok(addr)
    };
    let mut entries = [[0; 512]; 3];
    for chunk in firmware.chunks() {
        let chunk = chunk?;
        let addr = place(chunk.data)?;
        let start = chunk.index * 8;
        entries[chunk.bank as usize][start..start+8].copy_from_slice(&addr.to_le_bytes());
    }
    let address = place(firmware.loader)?;
    *map = entries;
    Ok(Loader { address, length: firmware.loader.len() })
}

/// Select the board calibration image for the SKU reported in ALIVE. A SKU
/// section may advertise more than one compatible MAC/radio pair.
pub fn pnvm<'a>(mut records: &'a [u8], sku: [u32; 3], mac: u16, radio: u16)
    -> Result<[&'a [u8]; 2], Error>
{
    let mut selected = false;
    let mut compatible = false;
    let mut chunks: [&[u8]; 2] = [&[]; 2];
    let mut count = 0;
    while !records.is_empty() {
        let (kind, data, rest) = record(records)?;
        records = rest;
        match kind {
            64 => {
                if selected && compatible && count == 2 { return Ok(chunks); }
                if data.len() != 12 { return Err(Error::Section); }
                selected = [word(data)?, word(&data[4..])?, word(&data[8..])?] == sku;
                compatible = false;
                count = 0;
            }
            58 if selected => {
                compatible |= word(data)? == u32::from(mac) | (u32::from(radio) << 16);
            }
            19 if selected => {
                if word(data)? == 0xddddeeee { continue; }
                if data.len() <= 4 || count >= chunks.len() { return Err(Error::Section); }
                chunks[count] = &data[4..];
                count += 1;
            }
            _ => {}
        }
    }
    if selected && compatible && count == 2 { Ok(chunks) } else { Err(Error::Section) }
}

impl<'a> Firmware<'a> {
    /// Extract embedded PNVM TLV 74 (`IWL_UCODE_TLV_PNVM_DATA`), preferred on BZ+ devices.
    pub fn embedded_pnvm(&self) -> Option<&'a [u8]> {
        let mut remaining = self.records;
        while !remaining.is_empty() {
            let (kind, data, rest) = record(remaining).expect("validated immutable firmware");
            remaining = rest;
            if kind == 74 && !data.is_empty() {
                return Some(data);
            }
        }
        None
    }

    pub fn fragmented_pnvm(&self) -> bool {
        let mut remaining = self.records;
        while !remaining.is_empty() {
            let (kind, data, rest) = record(remaining).expect("validated immutable firmware");
            remaining = rest;
            if kind == 30 && data.len() == 8 && word(data) == Ok(1)
                && word(&data[4..]).is_ok_and(|bits| bits & 1 != 0) { return true; }
        }
        false
    }
}
