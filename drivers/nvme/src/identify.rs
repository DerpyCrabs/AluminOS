//! Validated NVM Identify data. Wire units remain distinct from the shared
//! block API's 512-byte sectors. Metadata/protection formats are not silently
//! interpreted as ordinary data blocks.
use crate::{Error, Result};
const SIZE: usize = 4096;
fn u32_at(b: &[u8], offset: usize) -> u32 { u32::from_le_bytes(b[offset..offset+4].try_into().unwrap()) }
fn u64_at(b: &[u8], offset: usize) -> u64 { u64::from_le_bytes(b[offset..offset+8].try_into().unwrap()) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControllerInfo {
    pub namespace_count: u32,
    /// None means the controller does not advertise an MDTS limit. The driver
    /// still applies its own DMA-buffer and command-length bounds.
    pub max_transfer_bytes: Option<u64>,
    pub volatile_write_cache: bool,
}
impl ControllerInfo {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != SIZE { return Err(Error::Bounds); }
        for (range, required) in [(bytes[512],6), (bytes[513],4)] {
            if range & 15 > required || range >> 4 < required { return Err(Error::Unsupported); }
        }
        let namespace_count = u32_at(bytes,516);
        if namespace_count == 0 { return Err(Error::Unsupported); }
        // Controller admission fixes CAP.MPSMIN=0 (4 KiB), hence MDTS units.
        let max_transfer_bytes = if bytes[77] == 0 { None } else {
            Some(1u64.checked_shl(12 + u32::from(bytes[77])).ok_or(Error::Unsupported)?)
        };
        Ok(Self { namespace_count, max_transfer_bytes, volatile_write_cache: bytes[525] & 1 != 0 })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Namespace {
    id: u32,
    blocks: u64,
    block_shift: u8,
    sectors: u64,
    read_only: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range { pub lba: u64, pub blocks: u32, pub bytes: usize }
impl Namespace {
    pub fn parse(id: u32, bytes: &[u8]) -> Result<Self> {
        if id == 0 || id == u32::MAX || bytes.len() != SIZE { return Err(Error::Bounds); }
        let blocks = u64_at(bytes,0); let capacity = u64_at(bytes,8); let used = u64_at(bytes,16);
        if blocks == 0 || capacity == 0 { return Err(Error::Unsupported); }
        if capacity > blocks || used > capacity { return Err(Error::Bounds); }
        // NVMe 1.x formats: low four FLBAS bits select one of at most 16 LBAFs.
        // Extended formats are rejected until their metadata contract is owned.
        let format = usize::from(bytes[26] & 15);
        if bytes[25] > 15 || format > usize::from(bytes[25]) || bytes[26] & !15 != 0 || bytes[29] != 0 {
            return Err(Error::Unsupported);
        }
        let offset = 128 + format * 4;
        let metadata = u16::from_le_bytes([bytes[offset],bytes[offset+1]]);
        let block_shift = bytes[offset+2];
        if metadata != 0 || !matches!(block_shift,9|12) { return Err(Error::Unsupported); }
        let sectors = blocks.checked_mul(1u64 << (block_shift-9)).ok_or(Error::Bounds)?;
        Ok(Self { id, blocks, block_shift, sectors, read_only: bytes[99] & 1 != 0 })
    }
    pub fn id(&self) -> u32 { self.id }
    pub fn blocks(&self) -> u64 { self.blocks }
    pub fn block_bytes(&self) -> u32 { 1 << self.block_shift }
    pub fn sectors(&self) -> u64 { self.sectors }
    pub fn read_only(&self) -> bool { self.read_only }
    /// Validate a native-block-aligned request before queue/DMA mutation.
    /// A higher-level sub-block adapter must explicitly own any RMW operation.
    pub fn range(&self, sector: u64, sectors: u32, max_bytes: u64) -> Result<Range> {
        let factor = 1u64 << (self.block_shift-9);
        if sectors == 0 || sector % factor != 0 || u64::from(sectors) % factor != 0
            || sector.checked_add(u64::from(sectors)).ok_or(Error::Bounds)? > self.sectors {
            return Err(Error::Bounds);
        }
        let blocks = u64::from(sectors) / factor;
        let bytes = u64::from(sectors) * 512;
        if blocks > 65536 || bytes > max_bytes { return Err(Error::Bounds); }
        Ok(Range { lba: sector/factor, blocks: blocks as u32,
            bytes: usize::try_from(bytes).map_err(|_| Error::Bounds)? })
    }
}

pub struct ActiveNamespaces { ids: [u32;1024], len: usize }
impl ActiveNamespaces {
    /// CNS=2 page: strictly increasing identifiers greater than the request's
    /// cursor, followed only by zeros. A full page requires another query.
    pub fn parse(after: u32, bytes: &[u8]) -> Result<Self> {
        if bytes.len() != SIZE || after == u32::MAX { return Err(Error::Bounds); }
        let mut result = Self { ids: [0;1024], len: 0 };
        let mut last = after; let mut ended = false;
        for offset in (0..SIZE).step_by(4) {
            let id = u32_at(bytes,offset);
            if id == 0 { ended = true; continue; }
            if ended || id <= last || id == u32::MAX { return Err(Error::Completion); }
            result.ids[result.len] = id; result.len += 1; last = id;
        }
        Ok(result)
    }
    pub fn ids(&self) -> &[u32] { &self.ids[..self.len] }
    pub fn next_after(&self) -> Option<u32> { (self.len == 1024).then(|| self.ids[1023]) }
}
