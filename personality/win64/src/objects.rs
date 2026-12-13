use alloc::vec::Vec;

struct Slot<T> {
    value: T,
    references: usize,
}

pub struct HandleTable<T> {
    handles: Vec<Option<usize>>,
    objects: Vec<Option<Slot<T>>>,
    free_handles: Vec<usize>,
    free_objects: Vec<usize>,
}

impl<T> Default for HandleTable<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> HandleTable<T> {
    pub const fn new() -> Self {
        Self {
            handles: Vec::new(),
            objects: Vec::new(),
            free_handles: Vec::new(),
            free_objects: Vec::new(),
        }
    }

    fn bind(&mut self, id: usize) -> Option<u64> {
        let index = self
            .free_handles
            .last()
            .copied()
            .unwrap_or(self.handles.len());
        let handle = u64::try_from(index)
            .ok()?
            .checked_mul(4)?
            .checked_add(0x100)?;
        if self.free_handles.pop().is_some() {
            self.handles[index] = Some(id);
        } else {
            self.handles.push(Some(id));
        }
        Some(handle)
    }

    pub fn insert(&mut self, value: T) -> Option<u64> {
        let id = self
            .free_objects
            .last()
            .copied()
            .unwrap_or(self.objects.len());
        let handle = self.bind(id)?;
        let slot = Some(Slot {
            value,
            references: 1,
        });
        if self.free_objects.pop().is_some() {
            self.objects[id] = slot;
        } else {
            self.objects.push(slot);
        }
        Some(handle)
    }

    fn index(handle: u64) -> Option<usize> {
        if handle % 4 != 0 {
            return None;
        }
        usize::try_from(handle.checked_sub(0x100)? / 4).ok()
    }

    pub(crate) fn id(&self, handle: u64) -> Option<usize> {
        *self.handles.get(Self::index(handle)?)?
    }

    pub fn get(&self, handle: u64) -> Option<&T> {
        Some(&self.objects[self.id(handle)?].as_ref()?.value)
    }
    pub fn get_mut(&mut self, handle: u64) -> Option<&mut T> {
        let id = self.id(handle)?;
        Some(&mut self.objects[id].as_mut()?.value)
    }
    pub fn duplicate(&mut self, handle: u64) -> Option<u64> {
        self.duplicate_object(self.id(handle)?)
    }
    pub(crate) fn duplicate_object(&mut self, id: usize) -> Option<u64> {
        self.objects.get(id)?.as_ref()?.references.checked_add(1)?;
        let duplicate = self.bind(id)?;
        self.objects[id].as_mut()?.references += 1;
        Some(duplicate)
    }

    /// Closes the handle. Only the last reference returns the owned value.
    pub fn remove(&mut self, handle: u64) -> Option<T> {
        let index = Self::index(handle)?;
        let id = self.handles.get_mut(index)?.take()?;
        self.free_handles.push(index);
        let slot = self.objects[id].as_mut()?;
        slot.references -= 1;
        if slot.references != 0 {
            return None;
        }
        self.free_objects.push(id);
        Some(self.objects[id].take()?.value)
    }
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.objects
            .iter_mut()
            .flatten()
            .map(|slot| &mut slot.value)
    }
    pub(crate) fn iter_handles(&self) -> impl Iterator<Item = (u64, &T)> {
        self.handles.iter().enumerate().filter_map(|(index, id)| {
            let id = (*id)?;
            let slot = self.objects.get(id)?.as_ref()?;
            let handle = (index as u64).checked_mul(4)?.checked_add(0x100)?;
            Some((handle, &slot.value))
        })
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
pub enum SectionView { Read, Copy, Write }

impl MappingGrant {
    pub fn access(self) -> u32 {
        self.granted
    }

    const QUERY: u32 = 1;
    const WRITE: u32 = 2;
    const READ: u32 = 4;
    const ALL: u32 = 0xf001f;

    pub fn create(protection: u32, inherit: bool) -> Self {
        let maximum = if matches!(protection & 0xff, 0x04 | 0x40) {
            Self::ALL
        } else {
            Self::ALL & !Self::WRITE
        };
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

    pub fn can_query(self) -> bool { self.granted & Self::QUERY != 0 }

    pub fn view(self, access: u32) -> Option<SectionView> {
        let readable = self.granted & (Self::READ | Self::WRITE) != 0;
        match access {
            1 if readable => Some(SectionView::Copy),
            4 if readable => Some(SectionView::Read),
            2 | 6 | Self::ALL if self.granted & Self::WRITE != 0 => Some(SectionView::Write),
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
