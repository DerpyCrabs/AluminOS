use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestPhysAddr(pub u64);

#[derive(Clone, Copy, Debug)]
pub struct MemorySlot {
    pub gpa: u64,
    pub size: u64,
    pub hpa: u64,
    pub readonly: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryError {
    Empty,
    Overflow,
    Overlap,
    Unmapped,
    ReadOnly,
}

#[derive(Default, Debug)]
pub struct GuestMemoryMap {
    slots: Vec<MemorySlot>,
}

impl GuestMemoryMap {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn slots(&self) -> &[MemorySlot] {
        &self.slots
    }

    pub fn insert(&mut self, slot: MemorySlot) -> Result<(), MemoryError> {
        if slot.size == 0 {
            return Err(MemoryError::Empty);
        }
        let end = slot
            .gpa
            .checked_add(slot.size)
            .ok_or(MemoryError::Overflow)?;
        slot.hpa
            .checked_add(slot.size)
            .ok_or(MemoryError::Overflow)?;
        let i = self.slots.partition_point(|s| s.gpa < slot.gpa);
        if i > 0 && self.slots[i - 1].gpa + self.slots[i - 1].size > slot.gpa
            || self.slots.get(i).is_some_and(|s| s.gpa < end)
        {
            return Err(MemoryError::Overlap);
        }
        self.slots.insert(i, slot);
        Ok(())
    }

    fn containing(&self, gpa: u64) -> Result<&MemorySlot, MemoryError> {
        let i = self.slots.partition_point(|s| s.gpa + s.size <= gpa);
        self.slots
            .get(i)
            .filter(|s| s.gpa <= gpa)
            .ok_or(MemoryError::Unmapped)
    }

    pub fn translate(&self, gpa: GuestPhysAddr) -> Result<u64, MemoryError> {
        let s = self.containing(gpa.0)?;
        Ok(s.hpa + (gpa.0 - s.gpa))
    }

    pub fn validate_range(&self, mut gpa: u64, len: u64, write: bool) -> Result<(), MemoryError> {
        let end = gpa.checked_add(len).ok_or(MemoryError::Overflow)?;
        while gpa < end {
            let slot = self.containing(gpa)?;
            if write && slot.readonly {
                return Err(MemoryError::ReadOnly);
            }
            gpa = slot.gpa + slot.size;
        }
        Ok(())
    }
}

/// Guest-physical RAM access. The caller serializes access with guest execution.
pub trait GuestMemory {
    fn check(&self, addr: u64, len: u64, write: bool) -> Result<(), MemoryError>;
    fn read(&self, addr: u64, dst: &mut [u8]) -> Result<(), MemoryError>;
    fn write(&mut self, addr: u64, src: &[u8]) -> Result<(), MemoryError>;
}

impl GuestMemory for [u8] {
    fn check(&self, addr: u64, len: u64, _write: bool) -> Result<(), MemoryError> {
        if addr.checked_add(len).ok_or(MemoryError::Overflow)? > self.len() as u64 {
            return Err(MemoryError::Unmapped);
        }
        Ok(())
    }
    fn read(&self, addr: u64, dst: &mut [u8]) -> Result<(), MemoryError> {
        self.check(addr, dst.len() as u64, false)?;
        dst.copy_from_slice(&self[addr as usize..addr as usize + dst.len()]);
        Ok(())
    }
    fn write(&mut self, addr: u64, src: &[u8]) -> Result<(), MemoryError> {
        self.check(addr, src.len() as u64, true)?;
        self[addr as usize..addr as usize + src.len()].copy_from_slice(src);
        Ok(())
    }
}
