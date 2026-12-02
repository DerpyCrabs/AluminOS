use crate::guest_memory::{GuestMemoryMap, MemoryError};
use alloc::{vec, vec::Vec};

#[derive(Clone, Copy, Debug)]
pub struct DescFlags(pub u16);
impl DescFlags {
    pub const NEXT: u16 = 1;
    pub const WRITE: u16 = 2;
    pub const INDIRECT: u16 = 4;
}

#[derive(Clone, Copy, Debug)]
pub struct VirtqDesc {
    pub addr: u64,
    pub len: u32,
    pub flags: DescFlags,
    pub next: u16,
}

#[derive(Debug, PartialEq, Eq)]
pub enum QueueError {
    Size,
    Index,
    Cycle,
    Indirect,
    Order,
    Memory(MemoryError),
}

fn valid_size(size: usize) -> bool {
    size.is_power_of_two() && size <= 32768
}

#[derive(Debug, Default)]
pub struct DescriptorChain {
    pub readable: Vec<VirtqDesc>,
    pub writable: Vec<VirtqDesc>,
}
impl DescriptorChain {
    /// Walk a direct split-ring chain. Indirect tables require feature negotiation.
    pub fn walk(
        descs: &[VirtqDesc],
        head: u16,
        memory: &GuestMemoryMap,
    ) -> Result<Self, QueueError> {
        Self::walk_checked(descs, head, |addr, len, write| {
            memory.validate_range(addr, len, write)
        })
    }
    pub(crate) fn walk_checked(
        descs: &[VirtqDesc],
        head: u16,
        check: impl Fn(u64, u64, bool) -> Result<(), MemoryError>,
    ) -> Result<Self, QueueError> {
        if !valid_size(descs.len()) {
            return Err(QueueError::Size);
        }
        let mut visited = vec![false; descs.len()];
        let mut result = Self::default();
        let mut index = usize::from(head);
        loop {
            let desc = *descs.get(index).ok_or(QueueError::Index)?;
            if visited[index] {
                return Err(QueueError::Cycle);
            }
            visited[index] = true;
            if desc.flags.0 & DescFlags::INDIRECT != 0 {
                return Err(QueueError::Indirect);
            }
            let write = desc.flags.0 & DescFlags::WRITE != 0;
            check(desc.addr, u64::from(desc.len), write).map_err(QueueError::Memory)?;
            if write {
                result.writable.push(desc);
            } else if result.writable.is_empty() {
                result.readable.push(desc);
            } else {
                return Err(QueueError::Order);
            }
            if desc.flags.0 & DescFlags::NEXT == 0 {
                return Ok(result);
            }
            index = usize::from(desc.next);
        }
    }
}

/// Exclusive byte view of the split used ring. Live transport owns publication barriers.
pub struct UsedRing<'a> {
    bytes: &'a mut [u8],
    size: u16,
}
impl<'a> UsedRing<'a> {
    pub fn new(bytes: &'a mut [u8], size: u16) -> Result<Self, QueueError> {
        if !valid_size(usize::from(size)) || bytes.len() < 4 + 8 * usize::from(size) {
            return Err(QueueError::Size);
        }
        Ok(Self { bytes, size })
    }
    pub fn push(&mut self, head: u16, written: u32) -> Result<(), QueueError> {
        if head >= self.size {
            return Err(QueueError::Index);
        }
        let idx = u16::from_le_bytes([self.bytes[2], self.bytes[3]]);
        let at = 4 + 8 * usize::from(idx % self.size);
        self.bytes[at..at + 4].copy_from_slice(&u32::from(head).to_le_bytes());
        self.bytes[at + 4..at + 8].copy_from_slice(&written.to_le_bytes());
        self.bytes[2..4].copy_from_slice(&idx.wrapping_add(1).to_le_bytes());
        Ok(())
    }
}
