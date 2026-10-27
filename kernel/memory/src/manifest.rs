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
        for prior in self.iter() {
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
        if self.len == N {
            return Err(ManifestError::Capacity);
        }
        self.entries[self.len] = Some(mapping);
        self.len += 1;
        Ok(())
    }
}
