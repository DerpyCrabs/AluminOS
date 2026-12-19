use crate::{
    derpl_ffi::{process_sync::*, vm_memory::wvm_view_mode},
    process::{EngineProcess, unique_id},
};
use alloc::collections::BTreeMap;

pub struct HandleTable<T> {
    process: EngineProcess,
    objects: BTreeMap<u64, T>,
}
impl<T> Default for HandleTable<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> HandleTable<T> {
    pub const fn new() -> Self {
        Self { process: EngineProcess::new(), objects: BTreeMap::new() }
    }
    pub fn insert(&mut self, value: T) -> Option<u64> {
        let pid = self.process.start().ok()?;
        let key = unique_id();
        let r = wps_handle_insert(pid, key, 0, 0, 0);
        if r.error != 0 {
            return None;
        }
        self.objects.insert(key, value);
        Some(r.value)
    }
    fn key(&self, h: u64) -> Option<u64> {
        if self.process.pid() == 0 || h >= u64::MAX - 1 {
            return None;
        }
        let r = wps_handle_info(self.process.pid(), h, 0);
        (r.error == 0).then_some(r.value)
    }
    pub fn get(&self, handle: u64) -> Option<&T> {
        self.objects.get(&self.key(handle)?)
    }
    pub fn get_mut(&mut self, handle: u64) -> Option<&mut T> {
        let key = self.key(handle)?;
        self.objects.get_mut(&key)
    }
    pub fn duplicate(&mut self, handle: u64) -> Option<u64> {
        self.key(handle)?;
        let pid = self.process.pid();
        let r = wps_duplicate(pid, handle, pid, 0, 0, false, 2);
        (r.error == 0).then_some(r.value)
    }
    pub fn remove(&mut self, handle: u64) -> Option<T> {
        let r = wps_close(self.process.pid(), handle);
        if r.error != 0 || r.flags == 0 {
            return None;
        }
        self.objects.remove(&r.value)
    }
}

/// A handle's grant is distinct from the section's creation protection.
/// FILE_MAP_COPY and SECTION_QUERY share a bit but occur in different APIs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingGrant {
    maximum: u32,
    granted: u32,
    pub inherit: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SectionView {
    Read,
    Copy,
    Write,
}

impl MappingGrant {
    pub fn access(self) -> u32 {
        self.granted
    }

    const QUERY: u32 = 1;
    const WRITE: u32 = 2;
    const READ: u32 = 4;
    const ALL: u32 = 0xf001f;

    pub fn create(protection: u32, inherit: bool) -> Self {
        let maximum =
            if matches!(protection & 0xff, 0x04 | 0x40) { Self::ALL } else { Self::ALL & !Self::WRITE };
        Self { maximum, granted: maximum, inherit }
    }

    pub fn open(self, requested: u32, inherit: bool) -> Option<Self> {
        let granted = if requested == 1 { Self::READ } else { requested };
        (granted & !self.maximum == 0).then_some(Self { granted, inherit, ..self })
    }

    pub fn duplicate(self, requested: u32, same: bool, inherit: bool) -> Option<Self> {
        let granted = if same { self.granted } else { requested };
        (granted & !self.granted == 0).then_some(Self { granted, inherit, ..self })
    }

    pub fn inherited(self, handle: u64, list: Option<&[u64]>) -> bool {
        self.inherit && list.is_none_or(|handles| handles.contains(&handle))
    }

    pub fn can_query(self) -> bool {
        self.granted & Self::QUERY != 0
    }

    pub fn view(self, access: u32) -> Option<SectionView> {
        match wvm_view_mode(self.granted, access) {
            1 => Some(SectionView::Copy),
            4 => Some(SectionView::Read),
            2 => Some(SectionView::Write),
            _ => None,
        }
    }
}

#[test]
fn section_handle_grants_survive_inheritance_and_cannot_be_amplified() {
    use SectionView::*;
    let created = MappingGrant::create(4, false);
    let writes = created.duplicate(7, false, false).unwrap();
    let reads = writes.duplicate(5, false, true).unwrap();
    assert!(reads.inherited(10, Some(&[8, 10])));
    assert!(!reads.inherited(10, Some(&[8])));
    assert!(!writes.inherited(10, None));
    assert!(reads.can_query());
    assert_eq!(reads.view(4), Some(Read));
    assert_eq!(reads.view(1), Some(Copy));
    assert_eq!(reads.view(2), None);
    assert_eq!(reads.duplicate(2, false, false), None);
    assert_eq!(reads.duplicate(0, true, true), Some(reads));
    assert_eq!(writes.view(0xf001f), Some(Write));
    assert_eq!(writes.duplicate(2, false, false).unwrap().view(6), Some(Write));
    assert!(!reads.open(1, false).unwrap().can_query());
    assert_eq!(reads.open(2, false).unwrap().view(2), Some(Write));
    assert_eq!(MappingGrant::create(2, false).open(2, false), None);
    assert_eq!(MappingGrant::create(8, false).view(2), None);
}
