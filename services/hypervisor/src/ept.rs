use crate::hv_ffi::{HvResult, hv_entry, hv_index, hv_map, hv_root};
use alloc::{vec, vec::Vec};

pub type Table = [u64; 512];

#[derive(Clone, Copy, Debug)]
pub struct EptPermissions {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}
#[derive(Clone, Copy, Debug)]
#[repr(u64)]
pub enum EptMemoryType {
    Uncacheable = 0,
    WriteBack = 6,
}
#[derive(Debug, PartialEq, Eq)]
pub enum EptError {
    Address,
    Permissions,
    Conflict,
    OutOfFrames,
    DuplicateFrame,
}

impl EptPermissions {
    fn bits(self) -> u64 {
        self.read as u64 | (self.write as u64) << 1 | (self.execute as u64) << 2
    }
}

pub(crate) fn check_status(code: u32) -> Result<(), EptError> {
    Err(match code {
        0 => return Ok(()),
        6 => EptError::Address,
        7 => EptError::Permissions,
        8 => EptError::Conflict,
        9 => EptError::OutOfFrames,
        10 => EptError::DuplicateFrame,
        _ => unreachable!("invalid EPT status {code}"),
    })
}

fn value(result: HvResult) -> Result<u64, EptError> {
    check_status(result.status)?;
    Ok(result.value)
}

#[derive(Clone, Copy, Debug)]
pub struct EptEntry(pub u64);
impl EptEntry {
    pub fn table(hpa: u64) -> Result<Self, EptError> {
        value(hv_entry(hpa, 1, 0, 0)).map(Self)
    }
    pub fn leaf(
        hpa: u64,
        large: bool,
        p: EptPermissions,
        ty: EptMemoryType,
    ) -> Result<Self, EptError> {
        value(hv_entry(hpa, 2 + u32::from(large), p.bits(), ty as u64)).map(Self)
    }
}
#[derive(Clone, Copy, Debug)]
pub struct EptPointer(pub u64);
impl EptPointer {
    pub fn new(root: u64) -> Result<Self, EptError> {
        value(hv_entry(root, 0, 0, 0)).map(Self)
    }
}
pub fn indices(address: u64) -> [usize; 4] {
    core::array::from_fn(|depth| hv_index(address, depth))
}

pub struct EptTableBuilder<'a, F> {
    root: EptPointer,
    frames: Vec<u64>,
    words: Vec<Table>,
    tables: Vec<&'a mut Table>,
    allocate: F,
}
impl<'a, F: FnMut() -> Option<(u64, &'a mut Table)>> EptTableBuilder<'a, F> {
    pub fn new(mut allocate: F) -> Result<Self, EptError> {
        let (addr, table) = allocate().ok_or(EptError::OutOfFrames)?;
        let root = EptPointer(value(hv_root(&[addr], table, &mut 0))?);
        Ok(Self {
            root,
            frames: vec![addr],
            words: vec![*table],
            tables: vec![table],
            allocate,
        })
    }
    pub fn pointer(&self) -> EptPointer {
        self.root
    }
    pub fn table(&self, hpa: u64) -> Option<&Table> {
        let i = self.frames.iter().position(|&addr| addr == hpa)?;
        Some(self.tables[i])
    }

    pub fn map(
        &mut self,
        gpa: u64,
        hpa: u64,
        large: bool,
        perms: EptPermissions,
        ty: EptMemoryType,
    ) -> Result<(), EptError> {
        // The ABI takes contiguous words. Supply one borrowed frame at a time
        // and publish partial paths even when the allocator runs out.
        let mut cursor = self.frames.len();
        loop {
            let before = cursor;
            let code = hv_map(
                &self.frames,
                self.words.as_flattened_mut(),
                &mut cursor,
                gpa,
                hpa,
                large,
                perms.bits(),
                ty as u64,
            );
            if code == 9 {
                if let Some((addr, table)) = (self.allocate)() {
                    self.frames.push(addr);
                    self.tables.push(table);
                    self.words.push([0; 512]);
                    continue;
                }
            } else if code != 0 && cursor != before {
                // A rejected frame was consumed by the callback but is not a table.
                self.frames.pop();
                self.tables.pop();
                self.words.pop();
            }
            for (dest, src) in self.tables.iter_mut().zip(&self.words) {
                dest.copy_from_slice(src);
            }
            return check_status(code);
        }
    }
}
