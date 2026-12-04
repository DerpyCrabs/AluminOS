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
        let id = self.id(handle)?;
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
