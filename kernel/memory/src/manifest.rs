use crate::{PhysRange, VirtRange};

/// Intended use, resolved against validated MAIR/PAT state by the backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryKind {
    Normal,
    Device,
    /// Only usable when the backend has validated the boot framebuffer attribute.
    BootFramebuffer,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permissions {
    ReadOnly,
    ReadWrite,
    ReadExecute,
}
impl Permissions {
    pub const fn writable(self) -> bool {
        matches!(self, Self::ReadWrite)
    }
    pub const fn executable(self) -> bool {
        matches!(self, Self::ReadExecute)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestError {
    LengthMismatch,
    ExecutableDevice,
    VirtualOverlap,
    CacheAlias,
    WritableExecutableAlias,
    WritableReadOnlyAlias,
    Capacity,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapping {
    virtual_range: VirtRange,
    physical_range: PhysRange,
    permissions: Permissions,
    kind: MemoryKind,
}
impl Mapping {
    pub fn new(
        virtual_range: VirtRange,
        physical_range: PhysRange,
        permissions: Permissions,
        kind: MemoryKind,
    ) -> Result<Self, ManifestError> {
        if virtual_range.page_count() != physical_range.page_count() {
            return Err(ManifestError::LengthMismatch);
        }
        if permissions.executable() && kind != MemoryKind::Normal {
            return Err(ManifestError::ExecutableDevice);
        }
        Ok(Self {
            virtual_range,
            physical_range,
            permissions,
            kind,
        })
    }
    pub const fn virtual_range(self) -> VirtRange {
        self.virtual_range
    }
    pub const fn physical_range(self) -> PhysRange {
        self.physical_range
    }
    pub const fn permissions(self) -> Permissions {
        self.permissions
    }
    pub const fn kind(self) -> MemoryKind {
        self.kind
    }
}

/// Bounded mapping intentions. Insertion validates physical aliases as well as VA.
/// It does not reserve frames or lend references to their contents.
// Cloning preserves the exact validated intentions; it confers no frame or
// mutation authority and exposes no way to edit entries without validation.
#[derive(Clone)]
pub struct Manifest<const N: usize> {
    entries: [Option<Mapping>; N],
    len: usize,
}
impl<const N: usize> Default for Manifest<N> {
    fn default() -> Self {
        Self::new()
    }
}
impl<const N: usize> Manifest<N> {
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            len: 0,
        }
    }
    pub const fn len(&self) -> usize {
        self.len
    }
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn iter(&self) -> impl Iterator<Item = &Mapping> {
        self.entries[..self.len].iter().flatten()
    }
    /// Exact coverage, including translation identity and attributes. This is
    /// numeric evidence, not authority to access physical bytes.
    pub fn covers(&self, requested: Mapping) -> bool {
        let mut cursor = requested.virtual_range.start().get();
        let end = requested.virtual_range.end().get();
        while cursor < end {
            let Some(mapping) = self.iter().find(|mapping| {
                mapping.virtual_range.start().get() <= cursor
                    && cursor < mapping.virtual_range.end().get()
            }) else {
                return false;
            };
            if mapping.permissions != requested.permissions || mapping.kind != requested.kind {
                return false;
            }
            let actual = mapping.physical_range.start().get()
                + (cursor - mapping.virtual_range.start().get());
            let expected = requested.physical_range.start().get()
                + (cursor - requested.virtual_range.start().get());
            if actual != expected {
                return false;
            }
            cursor = end.min(mapping.virtual_range.end().get());
        }
        true
    }
    /// Internal exact removal preserves every surviving entry and alias rule.
    /// This numeric operation cannot split/change a mapping or mutate tables.
    pub(crate) fn remove_exact(&mut self, mapping: Mapping) -> bool {
        let Some(index) = self.entries[..self.len]
            .iter()
            .position(|entry| *entry == Some(mapping))
        else {
            return false;
        };
        self.entries.copy_within(index + 1..self.len, index);
        self.len -= 1;
        self.entries[self.len] = None;
        true
    }
    pub fn insert(&mut self, mapping: Mapping) -> Result<(), ManifestError> {
        self.insert_with_alias_policy(mapping, false)
    }
    /// Numeric intentions for an owned virtual view. Unlike ordinary insertion,
    /// permits RO/NX and RW/NX aliases. This proves neither access authority nor
    /// physical immutability; the trusted owner must consume the backing lease
    /// and exclude all exposed alias access. Writable/executable aliases remain
    /// forbidden globally. No executable owned views are admitted here.
    pub fn insert_owned_alias(&mut self, mapping: Mapping) -> Result<(), ManifestError> {
        if mapping.permissions.executable() {
            return Err(ManifestError::WritableExecutableAlias);
        }
        self.insert_with_alias_policy(mapping, true)
    }
    fn insert_with_alias_policy(
        &mut self,
        mapping: Mapping,
        owned: bool,
    ) -> Result<(), ManifestError> {
        self.validate_update(None, Some(mapping), owned)?;
        self.entries[self.len] = Some(mapping);
        self.len += 1;
        Ok(())
    }
    /// Validate a prospective exact update without copying bounded intentions.
    pub(crate) fn validate_update(&self, remove: Option<Mapping>, add: Option<Mapping>, owned: bool) -> Result<(), ManifestError> {
        let Some(mapping) = add else { return Ok(()); };
        if owned && mapping.permissions.executable() {
            return Err(ManifestError::WritableExecutableAlias);
        }
        for prior in self.iter().filter(|prior| Some(**prior) != remove) {
            if prior.virtual_range.overlaps(mapping.virtual_range) {
                return Err(ManifestError::VirtualOverlap);
            }
            if prior.physical_range.overlaps(mapping.physical_range) {
                if prior.kind != mapping.kind {
                    return Err(ManifestError::CacheAlias);
                }
                if (prior.permissions.writable() && mapping.permissions.executable())
                    || (mapping.permissions.writable() && prior.permissions.executable())
                {
                    return Err(ManifestError::WritableExecutableAlias);
                }
                if !owned && prior.permissions.writable() != mapping.permissions.writable() {
                    return Err(ManifestError::WritableReadOnlyAlias);
                }
            }
        }
        if self.len == N && remove.is_none() {
            return Err(ManifestError::Capacity);
        }
        Ok(())
    }
}

#[cfg(test)]
mod clone_tests {
    extern crate std;
    use super::*;
    use crate::{PhysAddr, VirtAddr};
    fn mapping(va: u64, pa: u64, pages: u64, access: Permissions, kind: MemoryKind) -> Mapping {
        Mapping::new(
            VirtRange::new(VirtAddr::new(va), pages * 4096).unwrap(),
            PhysRange::new(PhysAddr::new(pa), pages * 4096).unwrap(),
            access,
            kind,
        )
        .unwrap()
    }
    #[test]
    fn cloned_full_manifest_preserves_order_capacity_and_all_new_alias_checks() {
        let mut original = Manifest::<2048>::new();
        for i in 0..2048 {
            original
                .insert(mapping(
                    0x100000 + i * 8192,
                    0x10000000 + i * 4096,
                    1,
                    if i == 0 {
                        Permissions::ReadExecute
                    } else {
                        Permissions::ReadWrite
                    },
                    MemoryKind::Normal,
                ))
                .unwrap();
        }
        let before: std::vec::Vec<_> = original.iter().copied().collect();
        let mut cloned = original.clone();
        assert_eq!(cloned.iter().copied().collect::<std::vec::Vec<_>>(), before);
        let extra = mapping(
            0x4000000,
            0x20000000,
            1,
            Permissions::ReadWrite,
            MemoryKind::Normal,
        );
        assert_eq!(cloned.insert(extra), Err(ManifestError::Capacity));
        let removed = before[1024];
        assert!(cloned.remove_exact(removed));
        assert_eq!(
            cloned.insert(mapping(
                0x4000000,
                0x10000000,
                1,
                Permissions::ReadWrite,
                MemoryKind::Normal
            )),
            Err(ManifestError::WritableExecutableAlias)
        );
        assert_eq!(
            cloned.insert(mapping(
                0x4000000,
                0x10000000,
                1,
                Permissions::ReadOnly,
                MemoryKind::Device
            )),
            Err(ManifestError::CacheAlias)
        );
        assert_eq!(cloned.insert(before[1]), Err(ManifestError::VirtualOverlap));
        cloned.insert(extra).unwrap();
        assert_eq!(cloned.len(), 2048);
        assert_eq!(
            original.iter().copied().collect::<std::vec::Vec<_>>(),
            before
        );
        assert!(original.covers(removed));
        assert!(!cloned.covers(removed));
    }
    #[test]
    fn cloned_owned_aliases_survive_exact_removal_without_policy_relaxation() {
        let rw = mapping(
            0x10000,
            0x100000,
            2,
            Permissions::ReadWrite,
            MemoryKind::Normal,
        );
        let ro = mapping(
            0x20000,
            0x100000,
            2,
            Permissions::ReadOnly,
            MemoryKind::Normal,
        );
        let mut original = Manifest::<4>::new();
        original.insert(rw).unwrap();
        original.insert_owned_alias(ro).unwrap();
        let mut cloned = original.clone();
        assert!(cloned.covers(rw) && cloned.covers(ro));
        for wrong in [
            mapping(
                0x10000,
                0x100000,
                1,
                Permissions::ReadWrite,
                MemoryKind::Normal,
            ),
            mapping(
                0x10000,
                0x101000,
                2,
                Permissions::ReadWrite,
                MemoryKind::Normal,
            ),
            mapping(
                0x10000,
                0x100000,
                2,
                Permissions::ReadOnly,
                MemoryKind::Normal,
            ),
        ] {
            assert!(!cloned.remove_exact(wrong));
            assert_eq!(cloned.len(), 2);
        }
        assert!(cloned.remove_exact(rw));
        assert_eq!(cloned.iter().copied().collect::<std::vec::Vec<_>>(), [ro]);
        assert_eq!(cloned.insert(rw), Err(ManifestError::WritableReadOnlyAlias));
        cloned.insert_owned_alias(rw).unwrap();
        assert!(cloned.remove_exact(rw));
        assert!(cloned.remove_exact(ro));
        assert!(cloned.is_empty());
        assert!(!cloned.remove_exact(ro));
        cloned.insert(rw).unwrap();
        assert_eq!(original.len(), 2);
        assert!(original.covers(ro));
    }
}
