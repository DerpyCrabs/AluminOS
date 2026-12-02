use alloc::collections::BTreeMap;

const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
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

fn frame(address: u64, size: u64) -> Result<u64, EptError> {
    if address & !ADDRESS != 0 || address % size != 0 {
        Err(EptError::Address)
    } else {
        Ok(address)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EptEntry(pub u64);
impl EptEntry {
    pub fn table(hpa: u64) -> Result<Self, EptError> {
        Ok(Self(frame(hpa, 4096)? | 7))
    }
    pub fn leaf(
        hpa: u64,
        large: bool,
        p: EptPermissions,
        ty: EptMemoryType,
    ) -> Result<Self, EptError> {
        if !p.read && (p.write || !p.execute) {
            return Err(EptError::Permissions);
        }
        let address = frame(hpa, if large { 1 << 21 } else { 4096 })?;
        Ok(Self(
            address
                | p.read as u64
                | (p.write as u64) << 1
                | (p.execute as u64) << 2
                | (ty as u64) << 3
                | (large as u64) << 7,
        ))
    }
}
#[derive(Clone, Copy, Debug)]
pub struct EptPointer(pub u64);
impl EptPointer {
    pub fn new(root: u64) -> Result<Self, EptError> {
        Ok(Self(frame(root, 4096)? | 6 | 3 << 3))
    }
}
pub fn indices(address: u64) -> [usize; 4] {
    [39, 30, 21, 12].map(|shift| ((address >> shift) & 511) as usize)
}

pub struct EptTableBuilder<'a, F> {
    root: u64,
    tables: BTreeMap<u64, &'a mut Table>,
    allocate: F,
}
impl<'a, F: FnMut() -> Option<(u64, &'a mut Table)>> EptTableBuilder<'a, F> {
    pub fn new(mut allocate: F) -> Result<Self, EptError> {
        let (root, table) = allocate().ok_or(EptError::OutOfFrames)?;
        EptPointer::new(root)?;
        table.fill(0);
        Ok(Self {
            root,
            tables: BTreeMap::from([(root, table)]),
            allocate,
        })
    }
    pub fn pointer(&self) -> EptPointer {
        EptPointer(self.root | 30)
    }
    pub fn table(&self, hpa: u64) -> Option<&Table> {
        self.tables.get(&hpa).map(|t| &**t)
    }

    pub fn map(
        &mut self,
        gpa: u64,
        hpa: u64,
        large: bool,
        perms: EptPermissions,
        ty: EptMemoryType,
    ) -> Result<(), EptError> {
        let size = if large { 1 << 21 } else { 4096 };
        if gpa >= 1 << 48 || gpa % size != 0 {
            return Err(EptError::Address);
        }
        let leaf = EptEntry::leaf(hpa, large, perms, ty)?;
        let path = indices(gpa);
        let depth = if large { 2 } else { 3 };
        let mut current = self.root;
        for &index in &path[..depth] {
            let entry = self.tables[&current][index];
            if entry & 128 != 0 {
                return Err(EptError::Conflict);
            }
            if entry != 0 {
                current = entry & ADDRESS;
                continue;
            }
            let (next, table) = (self.allocate)().ok_or(EptError::OutOfFrames)?;
            let link = EptEntry::table(next)?;
            if self.tables.contains_key(&next) {
                return Err(EptError::DuplicateFrame);
            }
            table.fill(0);
            self.tables.insert(next, table);
            self.tables.get_mut(&current).unwrap()[index] = link.0;
            current = next;
        }
        let dest = &mut self.tables.get_mut(&current).unwrap()[path[depth]];
        if *dest != 0 {
            return Err(EptError::Conflict);
        }
        *dest = leaf.0;
        Ok(())
    }
}
