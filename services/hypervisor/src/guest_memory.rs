use crate::hv_ffi::{self as hv, HvRegion, Vm};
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

impl MemoryError {
    pub(crate) fn from_status(code: u32) -> Self {
        match code {
            1 => Self::Empty,
            2 | 25 => Self::Overflow,
            3 => Self::Overlap,
            4 => Self::Unmapped,
            5 => Self::ReadOnly,
            _ => unreachable!("invalid memory status {code}"),
        }
    }

    pub(crate) fn code(self) -> u32 {
        self as u32 + 1
    }
}

fn check_status(code: u32) -> Result<(), MemoryError> {
    if code == 0 {
        Ok(())
    } else {
        Err(MemoryError::from_status(code))
    }
}

#[derive(Default, Debug)]
pub struct GuestMemoryMap {
    pub(crate) vm: Vm,
    // Borrowed by slots(). All lookups and validation use the VM map.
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
        let id = self.vm.id();
        let region = HvRegion {
            gpa: slot.gpa,
            size: slot.size,
            hpa: slot.hpa,
            readonly: slot.readonly,
        };
        check_status(hv::hv_insert(id, region))?;
        // Refresh only the suffix shifted by this insertion.
        self.slots.push(slot);
        for (i, entry) in self.slots.iter_mut().enumerate().rev() {
            let r = hv::hv_region(id, i);
            *entry = MemorySlot {
                gpa: r.gpa,
                size: r.size,
                hpa: r.hpa,
                readonly: r.readonly,
            };
            if r.gpa == slot.gpa {
                break;
            }
        }
        Ok(())
    }

    pub fn translate(&self, gpa: GuestPhysAddr) -> Result<u64, MemoryError> {
        let result = hv::hv_translate(self.vm.id(), gpa.0);
        check_status(result.status)?;
        Ok(result.value)
    }

    pub fn validate_range(&self, gpa: u64, len: u64, write: bool) -> Result<(), MemoryError> {
        check_status(hv::hv_range(self.vm.id(), gpa, len, write))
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
        check_status(hv::hv_check(self.len() as u64, addr, len))
    }
    fn read(&self, addr: u64, dst: &mut [u8]) -> Result<(), MemoryError> {
        check_status(hv::hv_read(self, addr, dst))
    }
    fn write(&mut self, addr: u64, src: &[u8]) -> Result<(), MemoryError> {
        check_status(hv::hv_write(self, addr, src))
    }
}
