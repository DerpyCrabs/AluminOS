//! NVM Express 1.4 register/command layout, also used by QEMU 8.2.2.
//! https://nvmexpress.org/wp-content/uploads/NVM-Express-1_4b-2020.09.21-Ratified.pdf
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub queue_entries: u32,
    pub doorbell_stride: u32,
    pub ready_timeout_ns: u64,
}
impl Capabilities {
    /// The initial backend uses contiguous queues and 4 KiB host pages.
    pub fn parse(cap: u64) -> Result<Self> {
        let minimum = (cap >> 48) & 15;
        let maximum = (cap >> 52) & 15;
        if cap & (1 << 37) == 0 || minimum != 0 || maximum < minimum {
            return Err(Error::Unsupported);
        }
        let queue_entries = (cap as u32 & 0xffff) + 1;
        if queue_entries < 2 { return Err(Error::Unsupported); }
        Ok(Self { queue_entries, doorbell_stride: 4 << ((cap >> 32) & 15),
            ready_timeout_ns: (((cap >> 24) & 255) + 1) * 500_000_000 })
    }
    pub fn doorbell(self, queue: u16, completion: bool, bar_bytes: u64) -> Result<u64> {
        let offset = 0x1000 + (u64::from(queue) * 2 + u64::from(completion)) * u64::from(self.doorbell_stride);
        if offset.checked_add(4).ok_or(Error::Bounds)? > bar_bytes { return Err(Error::Bounds); }
        Ok(offset)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command(pub [u32; 16]);
impl Command {
    pub fn new(opcode: u8, cid: u16, namespace: u32) -> Self {
        let mut words = [0; 16];
        words[0] = u32::from(opcode) | (u32::from(cid) << 16);
        words[1] = namespace;
        Self(words)
    }
    pub fn set_prps(&mut self, first: u64, second: u64) {
        self.0[6] = first as u32; self.0[7] = (first >> 32) as u32;
        self.0[8] = second as u32; self.0[9] = (second >> 32) as u32;
    }
    pub fn read_write(write: bool, cid: u16, namespace: u32, lba: u64, blocks: u32) -> Result<Self> {
        Self::read_write_fua(write, false, cid, namespace, lba, blocks)
    }
    pub fn read_write_fua(write: bool, fua: bool, cid: u16, namespace: u32, lba: u64, blocks: u32) -> Result<Self> {
        if namespace == 0 || namespace == u32::MAX || !(1..=65536).contains(&blocks)
            || lba.checked_add(u64::from(blocks) - 1).is_none() { return Err(Error::Bounds); }
        let mut command = Self::new(if write { 1 } else { 2 }, cid, namespace);
        command.0[10] = lba as u32; command.0[11] = (lba >> 32) as u32;
        command.0[12] = (blocks - 1) | if fua { 1u32 << 30 } else { 0 };
        Ok(command)
    }
    pub fn bytes(self) -> [u8; 64] {
        let mut bytes = [0; 64];
        for (word, chunk) in self.0.into_iter().zip(bytes.chunks_exact_mut(4)) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub result: u32,
    pub sq_head: u16,
    pub sq_id: u16,
    pub cid: u16,
    /// Includes SCT, SC, CRD, M and DNR, but not the phase bit.
    pub status: u16,
    pub phase: bool,
}
impl Completion {
    /// Caller must first acquire the device-written phase/status word and then
    /// take a coherent snapshot of the entry through its DMA ownership API.
    pub fn parse(bytes: [u8; 16]) -> Self {
        let status = u16::from_le_bytes([bytes[14], bytes[15]]);
        Self { result: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            sq_head: u16::from_le_bytes([bytes[8], bytes[9]]),
            sq_id: u16::from_le_bytes([bytes[10], bytes[11]]),
            cid: u16::from_le_bytes([bytes[12], bytes[13]]),
            status: status >> 1, phase: status & 1 != 0 }
    }
}

/// PRPs for a contiguous DMA payload covering at most two 4 KiB pages.
/// Larger requests need a separately owned PRP list, never a third-page pointer
/// in PRP2. This bounded primitive does not silently truncate such requests.
pub fn direct_prps(address: u64, bytes: usize) -> Result<(u64, u64)> {
    if address == 0 || address & 3 != 0 || bytes == 0 { return Err(Error::Bounds); }
    address.checked_add(u64::try_from(bytes - 1).map_err(|_| Error::Bounds)?).ok_or(Error::Bounds)?;
    let first = 4096 - (address & 4095) as usize;
    if bytes <= first { return Ok((address, 0)); }
    if bytes - first > 4096 { return Err(Error::Bounds); }
    Ok((address, address.checked_add(first as u64).ok_or(Error::Bounds)?))
}
