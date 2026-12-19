use crate::guest_memory::{GuestMemoryMap, MemoryError};
use crate::hv_ffi::{HvDesc, hv_used, hv_walk};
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

impl QueueError {
    pub(crate) fn from_status(code: u32) -> Self {
        match code {
            18 => Self::Size,
            19 => Self::Index,
            20 => Self::Cycle,
            21 => Self::Indirect,
            22 => Self::Order,
            33..=37 => Self::Memory(MemoryError::from_status(code - 32)),
            _ => unreachable!("invalid queue status {code}"),
        }
    }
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
        if descs.len() > 32768 {
            return Err(QueueError::Size);
        }
        let table: Vec<_> = descs
            .iter()
            .map(|d| HvDesc {
                addr: d.addr,
                length: d.len,
                flags: d.flags.0,
                next: d.next,
            })
            .collect();
        let mut order = vec![0; table.len()];
        let chain = hv_walk(memory.vm.id(), &table, head, &mut order);
        if chain.status != 0 {
            return Err(QueueError::from_status(chain.status));
        }
        let entries = |indices: &[u16]| indices.iter().map(|&i| descs[usize::from(i)]).collect();
        let (input, output) = order.split_at(chain.readable);
        Ok(Self {
            readable: entries(input),
            writable: entries(&output[..chain.writable]),
        })
    }
}

/// Exclusive byte view of the split used ring. Live transport owns publication barriers.
pub struct UsedRing<'a> {
    bytes: &'a mut [u8],
    size: u16,
}
impl<'a> UsedRing<'a> {
    pub fn new(bytes: &'a mut [u8], size: u16) -> Result<Self, QueueError> {
        // A head equal to size checks the ring layout without publishing an entry.
        match hv_used(bytes, size, size, 0) {
            19 => Ok(Self { bytes, size }),
            code => Err(QueueError::from_status(code)),
        }
    }
    pub fn push(&mut self, head: u16, written: u32) -> Result<(), QueueError> {
        match hv_used(self.bytes, self.size, head, written) {
            0 => Ok(()),
            code => Err(QueueError::from_status(code)),
        }
    }
}
