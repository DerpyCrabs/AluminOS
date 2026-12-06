//! Validated NVM Identify data. Wire units remain distinct from the shared
//! block API's 512-byte sectors. Metadata/protection formats are not silently
//! interpreted as ordinary data blocks.
use crate::{Error, Result};
const SIZE: usize = 4096;
fn u16_at(b: &[u8], offset: usize) -> u16 { u16::from_le_bytes(b[offset..offset+2].try_into().unwrap()) }
fn u32_at(b: &[u8], offset: usize) -> u32 { u32::from_le_bytes(b[offset..offset+4].try_into().unwrap()) }
fn u64_at(b: &[u8], offset: usize) -> u64 { u64::from_le_bytes(b[offset..offset+8].try_into().unwrap()) }

/// Default APST total entry+exit latency budget (100 ms, matching Linux's
/// `nvme_core.default_ps_max_latency_us`).
pub const DEFAULT_APST_MAX_LATENCY_US: u32 = 100_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerState {
    /// Maximum power in tenths of a milliwatt (0.1 mW units).
    pub max_power_tenth_mw: u32,
    pub entry_latency_us: u32,
    pub exit_latency_us: u32,
    pub non_operational: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControllerInfo {
    pub namespace_count: u32,
    /// None means the controller does not advertise an MDTS limit. The driver
    /// still applies its own DMA-buffer and command-length bounds.
    pub max_transfer_bytes: Option<u64>,
    pub volatile_write_cache: bool,
    pub apst_supported: bool,
    pub power_state_count: u8,
    pub power_states: [PowerState; 32],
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
        let npss = usize::from(bytes[263]).min(31);
        let power_state_count = (npss + 1) as u8;
        let apst_supported = bytes[265] & 1 != 0;
        let mut power_states = [PowerState::default(); 32];
        for ps in 0..usize::from(power_state_count) {
            let off = 2048 + ps * 32;
            let mp = u32::from(u16_at(bytes, off));
            let flags = bytes[off + 3];
            let mps = flags & 1 != 0;
            let non_operational = flags & 2 != 0;
            let max_power_tenth_mw = if mps { mp } else { mp.saturating_mul(100) };
            let entry_latency_us = u32_at(bytes, off + 4);
            let exit_latency_us = u32_at(bytes, off + 8);
            power_states[ps] = PowerState {
                max_power_tenth_mw,
                entry_latency_us,
                exit_latency_us,
                non_operational,
            };
        }
        Ok(Self {
            namespace_count,
            max_transfer_bytes,
            volatile_write_cache: bytes[525] & 1 != 0,
            apst_supported,
            power_state_count,
            power_states,
        })
    }

    /// Build a 256-byte NVMe Autonomous Power State Transition table (32 x u64
    /// entries) for non-operational states whose entry+exit latency fits within
    /// `max_latency_us`. Returns `(table_bytes, deepest_target_ps)` if at least
    /// one transition is programmed.
    pub fn build_apst_table(&self, max_latency_us: u32) -> Option<([u8; 256], u8)> {
        if !self.apst_supported || self.power_state_count <= 1 || max_latency_us == 0 {
            return None;
        }
        let count = usize::from(self.power_state_count).min(32);
        let mut entries = [0u64; 32];
        let mut target: Option<(u8, u32)> = None;
        let mut deepest_ps: Option<u8> = None;
        let mut programmed = false;
        for state in (0..count).rev() {
            let ps = self.power_states[state];
            if let Some((target_ps, target_ms)) = target {
                let target_power = self.power_states[usize::from(target_ps)].max_power_tenth_mw;
                let lowers_power = (ps.max_power_tenth_mw == 0 && !ps.non_operational)
                    || target_power < ps.max_power_tenth_mw;
                if target_ps > state as u8 && lowers_power {
                    // NVMe APST entry: bits 7:3 = ITPS, bits 31:8 = ITPT (ms, 24-bit).
                    entries[state] = (u64::from(target_ps & 0x1f) << 3)
                        | (u64::from(target_ms.min(0x00ff_ffff)) << 8);
                    deepest_ps = Some(deepest_ps.map_or(target_ps, |d| d.max(target_ps)));
                    programmed = true;
                }
            }
            let total_lat = ps.entry_latency_us.saturating_add(ps.exit_latency_us);
            if ps.non_operational && total_lat <= max_latency_us {
                // Shallow non-operational states (< 2 ms latency) transition
                // quickly (>= 5x latency). Deep sleep states (>= 2 ms, e.g.
                // 10-20 ms wakeup) require >= 250 ms of true idle so brief
                // CPU/page-cache bursts never pay a multi-millisecond wake stall.
                let lat_ms = total_lat.div_ceil(1000).max(1);
                let transition_ms = if total_lat >= 2_000 {
                    lat_ms.saturating_mul(25).clamp(250, 2000)
                } else {
                    lat_ms.saturating_mul(5).clamp(5, 2000)
                };
                target = Some((state as u8, transition_ms));
            }
        }
        if !programmed {
            return None;
        }
        let mut bytes = [0u8; 256];
        for (i, entry) in entries.iter().enumerate() {
            bytes[i * 8..i * 8 + 8].copy_from_slice(&entry.to_le_bytes());
        }
        Some((bytes, deepest_ps.unwrap_or(0)))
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
