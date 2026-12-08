extern crate alloc;
use alloc::vec::Vec;
use crate::{PhysRange, VirtRange};

/// Intended use, resolved against validated MAIR/PAT state by the backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryKind {
    Normal,
    Device,
    /// MMIO with a separately authenticated WC cache policy; never RAM ownership.
    DeviceWriteCombining,
    /// Exclusively reserved system RAM for non-snooping DMA control structures.
    DmaWriteCombining,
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

/// Mapping intentions with explicit bootstrap or post-heap metadata storage.
/// Insertion validates physical aliases as well as VA.
/// It does not reserve frames or lend references to their contents.
// Cloning preserves the exact validated intentions; it confers no frame or
// mutation authority and exposes no way to edit entries without validation.
const BLOCK_CAP: usize = 64;
const SMALL_PHYS_MAX: u64 = 4 * 1024 * 1024;

#[derive(Clone)]
struct Block {
    len: usize,
    max_phys_end: u64,
    items: [Option<Mapping>; BLOCK_CAP],
}
impl Block {
    const fn empty() -> Self {
        Self { len: 0, max_phys_end: 0, items: [None; BLOCK_CAP] }
    }
    fn recompute_max_phys_end(&mut self) {
        let mut max_end = 0u64;
        for item in &self.items[..self.len] {
            let end = item.unwrap().physical_range.end().get();
            if end > max_end {
                max_end = end;
            }
        }
        self.max_phys_end = max_end;
    }
}

#[derive(Clone)]
struct SortedBlocks<K: Copy + Ord> {
    pool: Vec<Block>,
    free: Vec<u32>,
    order: Vec<(K, u32)>,
}

impl<K: Copy + Ord> SortedBlocks<K> {
    fn new() -> Self {
        Self { pool: Vec::new(), free: Vec::new(), order: Vec::new() }
    }
    fn reserve_inserts(&mut self, additional: usize) -> Result<(), ManifestError> {
        if additional == 0 {
            return Ok(());
        }
        let need_pool = additional.saturating_sub(self.free.len());
        self.pool.try_reserve(need_pool).map_err(|_| ManifestError::Capacity)?;
        self.order.try_reserve(additional).map_err(|_| ManifestError::Capacity)?;
        let max_pool = self.pool.len().saturating_add(need_pool);
        let free_extra = max_pool.saturating_sub(self.free.len());
        self.free.try_reserve(free_extra).map_err(|_| ManifestError::Capacity)?;
        Ok(())
    }
    fn alloc_block(&mut self) -> u32 {
        if let Some(idx) = self.free.pop() {
            let b = &mut self.pool[idx as usize];
            b.len = 0;
            b.max_phys_end = 0;
            idx
        } else {
            let idx = self.pool.len() as u32;
            self.pool.push(Block::empty());
            idx
        }
    }
    fn insert(&mut self, mapping: Mapping, key_of: impl Fn(Mapping) -> K) {
        let k = key_of(mapping);
        let p_end = mapping.physical_range.end().get();
        if self.order.is_empty() {
            let idx = self.alloc_block();
            let b = &mut self.pool[idx as usize];
            b.items[0] = Some(mapping);
            b.len = 1;
            b.max_phys_end = p_end;
            self.order.push((k, idx));
            return;
        }
        let bi = self.order.partition_point(|&(first, _)| first <= k).saturating_sub(1);
        let idx = self.order[bi].1 as usize;
        let pos = self.pool[idx].items[..self.pool[idx].len]
            .partition_point(|m| key_of(m.unwrap()) < k);
        if self.pool[idx].len == BLOCK_CAP {
            let right_idx = self.alloc_block() as usize;
            let mid = BLOCK_CAP / 2;
            let mut right = Block::empty();
            for i in 0..(BLOCK_CAP - mid) {
                right.items[i] = self.pool[idx].items[mid + i].take();
            }
            right.len = BLOCK_CAP - mid;
            self.pool[idx].len = mid;
            if pos >= mid {
                let rpos = pos - mid;
                right.items.copy_within(rpos..right.len, rpos + 1);
                right.items[rpos] = Some(mapping);
                right.len += 1;
            } else {
                let b = &mut self.pool[idx];
                b.items.copy_within(pos..b.len, pos + 1);
                b.items[pos] = Some(mapping);
                b.len += 1;
            }
            self.pool[idx].recompute_max_phys_end();
            right.recompute_max_phys_end();
            let left_first = key_of(self.pool[idx].items[0].unwrap());
            let right_first = key_of(right.items[0].unwrap());
            self.pool[right_idx] = right;
            self.order[bi].0 = left_first;
            self.order.insert(bi + 1, (right_first, right_idx as u32));
        } else {
            let b = &mut self.pool[idx];
            b.items.copy_within(pos..b.len, pos + 1);
            b.items[pos] = Some(mapping);
            b.len += 1;
            if p_end > b.max_phys_end {
                b.max_phys_end = p_end;
            }
            if pos == 0 {
                self.order[bi].0 = k;
            }
        }
    }
    fn remove_exact(&mut self, mapping: Mapping, key_of: impl Fn(Mapping) -> K) -> bool {
        if self.order.is_empty() {
            return false;
        }
        let k = key_of(mapping);
        let bi = self.order.partition_point(|&(first, _)| first <= k).saturating_sub(1);
        let idx = self.order[bi].1 as usize;
        let b = &mut self.pool[idx];
        let pos = b.items[..b.len].partition_point(|m| key_of(m.unwrap()) < k);
        if pos < b.len && b.items[pos] == Some(mapping) {
            b.items.copy_within(pos + 1..b.len, pos);
            b.len -= 1;
            b.items[b.len] = None;
            if b.len == 0 {
                b.max_phys_end = 0;
                let freed = self.order.remove(bi).1;
                self.free.push(freed);
            } else {
                if mapping.physical_range.end().get() == b.max_phys_end {
                    b.recompute_max_phys_end();
                }
                if pos == 0 {
                    self.order[bi].0 = key_of(b.items[0].unwrap());
                }
                let blen = b.len;
                if blen <= BLOCK_CAP / 4 && bi + 1 < self.order.len() {
                    let right_idx = self.order[bi + 1].1 as usize;
                    let rlen = self.pool[right_idx].len;
                    if blen + rlen <= (BLOCK_CAP * 3) / 4 {
                        let rmax = self.pool[right_idx].max_phys_end;
                        let mut moved = [None; BLOCK_CAP];
                        for i in 0..rlen {
                            moved[i] = self.pool[right_idx].items[i].take();
                        }
                        self.pool[right_idx].len = 0;
                        self.pool[right_idx].max_phys_end = 0;
                        let left = &mut self.pool[idx];
                        for i in 0..rlen {
                            left.items[blen + i] = moved[i];
                        }
                        left.len = blen + rlen;
                        if rmax > left.max_phys_end {
                            left.max_phys_end = rmax;
                        }
                        let freed = self.order.remove(bi + 1).1;
                        self.free.push(freed);
                    }
                }
            }
            true
        } else {
            false
        }
    }
    fn iter(&self) -> IndexedIter<'_, K> {
        IndexedIter { blocks: self, bi: 0, ii: 0 }
    }
}

struct IndexedIter<'a, K: Copy + Ord> {
    blocks: &'a SortedBlocks<K>,
    bi: usize,
    ii: usize,
}
impl<'a, K: Copy + Ord> Iterator for IndexedIter<'a, K> {
    type Item = &'a Mapping;
    fn next(&mut self) -> Option<Self::Item> {
        while self.bi < self.blocks.order.len() {
            let idx = self.blocks.order[self.bi].1 as usize;
            let b = &self.blocks.pool[idx];
            if self.ii < b.len {
                let item = b.items[self.ii].as_ref();
                self.ii += 1;
                return item;
            }
            self.bi += 1;
            self.ii = 0;
        }
        None
    }
}

#[derive(Clone)]
struct IndexedManifest {
    by_virt: SortedBlocks<u64>,
    small_phys: SortedBlocks<(u64, u64)>,
    large_phys: Vec<Mapping>,
}

fn virt_key(m: Mapping) -> u64 {
    m.virtual_range.start().get()
}
fn phys_key(m: Mapping) -> (u64, u64) {
    (m.physical_range.start().get(), m.virtual_range.start().get())
}
fn is_small_phys(m: Mapping) -> bool {
    m.physical_range.end().get() - m.physical_range.start().get() <= SMALL_PHYS_MAX
}

impl IndexedManifest {
    fn from_slice(entries: &[Option<Mapping>]) -> Result<Self, ManifestError> {
        let count = entries.iter().flatten().count();
        let mut idx = Self {
            by_virt: SortedBlocks::new(),
            small_phys: SortedBlocks::new(),
            large_phys: Vec::new(),
        };
        let blocks = count.div_ceil(BLOCK_CAP / 2).max(1);
        idx.by_virt.reserve_inserts(blocks)?;
        idx.small_phys.reserve_inserts(blocks)?;
        idx.large_phys.try_reserve(count.min(64)).map_err(|_| ManifestError::Capacity)?;
        for &m in entries.iter().flatten() {
            if !is_small_phys(m) {
                idx.large_phys.try_reserve(1).map_err(|_| ManifestError::Capacity)?;
            }
            idx.insert_prevalidated(m);
        }
        Ok(idx)
    }
    fn reserve_inserts(&mut self, additional: usize) -> Result<(), ManifestError> {
        self.by_virt.reserve_inserts(additional)?;
        self.small_phys.reserve_inserts(additional)?;
        self.large_phys.try_reserve(additional).map_err(|_| ManifestError::Capacity)?;
        Ok(())
    }
    fn insert_prevalidated(&mut self, mapping: Mapping) {
        self.by_virt.insert(mapping, virt_key);
        if is_small_phys(mapping) {
            self.small_phys.insert(mapping, phys_key);
        } else {
            self.large_phys.push(mapping);
        }
    }
    fn remove_exact(&mut self, mapping: Mapping) -> bool {
        if !self.by_virt.remove_exact(mapping, virt_key) {
            return false;
        }
        if is_small_phys(mapping) {
            let _ = self.small_phys.remove_exact(mapping, phys_key);
        } else if let Some(pos) = self.large_phys.iter().position(|m| *m == mapping) {
            self.large_phys.swap_remove(pos);
        }
        true
    }
    fn find_virtual(&self, addr: u64) -> Option<Mapping> {
        if self.by_virt.order.is_empty() {
            return None;
        }
        let bi = self.by_virt.order.partition_point(|&(first, _)| first <= addr);
        if bi == 0 {
            return None;
        }
        let b = &self.by_virt.pool[self.by_virt.order[bi - 1].1 as usize];
        let pos = b.items[..b.len].partition_point(|m| virt_key(m.unwrap()) <= addr);
        if pos == 0 {
            return None;
        }
        let m = b.items[pos - 1].unwrap();
        (m.virtual_range.start().get() <= addr && addr < m.virtual_range.end().get()).then_some(m)
    }
    fn contains_exact(&self, mapping: Mapping) -> bool {
        self.find_virtual(mapping.virtual_range.start().get()) == Some(mapping)
    }
    fn overlaps_virtual(&self, range: VirtRange, exclude: Option<Mapping>) -> bool {
        if self.by_virt.order.is_empty() {
            return false;
        }
        let start = range.start().get();
        let end = range.end().get();
        let mut bi = self.by_virt.order.partition_point(|&(first, _)| first < end);
        if bi == 0 {
            return false;
        }
        bi -= 1;
        let b = &self.by_virt.pool[self.by_virt.order[bi].1 as usize];
        let mut pos = b.items[..b.len].partition_point(|m| virt_key(m.unwrap()) < end);
        loop {
            if pos == 0 {
                if bi == 0 {
                    return false;
                }
                bi -= 1;
                pos = self.by_virt.pool[self.by_virt.order[bi].1 as usize].len;
                continue;
            }
            pos -= 1;
            let m = self.by_virt.pool[self.by_virt.order[bi].1 as usize].items[pos].unwrap();
            if m.virtual_range.end().get() <= start {
                return false;
            }
            if Some(m) != exclude {
                return true;
            }
        }
    }
    fn visit_phys_overlaps(
        &self,
        range: PhysRange,
        exclude: Option<Mapping>,
        mut f: impl FnMut(Mapping) -> Result<(), ManifestError>,
    ) -> Result<(), ManifestError> {
        for &m in &self.large_phys {
            if Some(m) != exclude && m.physical_range.overlaps(range) {
                f(m)?;
            }
        }
        if self.small_phys.order.is_empty() {
            return Ok(());
        }
        let p_start = range.start().get();
        let p_end = range.end().get();
        let lo = (p_start.saturating_sub(SMALL_PHYS_MAX), 0u64);
        let mut bi = self
            .small_phys
            .order
            .partition_point(|&(first, _)| first < lo)
            .saturating_sub(1);
        while bi < self.small_phys.order.len() {
            let (first_p, _) = self.small_phys.order[bi].0;
            if first_p >= p_end {
                break;
            }
            let b = &self.small_phys.pool[self.small_phys.order[bi].1 as usize];
            if b.max_phys_end <= p_start {
                bi += 1;
                continue;
            }
            let start_pos = if first_p < lo.0 {
                b.items[..b.len].partition_point(|m| phys_key(m.unwrap()) < lo)
            } else {
                0
            };
            for item in &b.items[start_pos..b.len] {
                let m = item.unwrap();
                if m.physical_range.start().get() >= p_end {
                    return Ok(());
                }
                if Some(m) != exclude && m.physical_range.overlaps(range) {
                    f(m)?;
                }
            }
            bi += 1;
        }
        Ok(())
    }
}

enum ManifestIter<'a> {
    Fixed(core::slice::Iter<'a, Option<Mapping>>),
    Indexed(IndexedIter<'a, u64>),
}
impl<'a> Iterator for ManifestIter<'a> {
    type Item = &'a Mapping;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Fixed(it) => it.find_map(Option::as_ref),
            Self::Indexed(it) => it.next(),
        }
    }
}

#[derive(Clone)]
enum Entries<const N: usize> {
    Fixed([Option<Mapping>; N]),
    Memory(IndexedManifest),
}
#[derive(Clone)]
pub struct Manifest<const N: usize> {
    entries: Entries<N>,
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
            entries: Entries::Fixed([None; N]),
            len: 0,
        }
    }
    /// Explicit post-bootstrap promotion. Existing validated intentions are
    /// indexed into O(log N) lookup tables; failure leaves the fixed manifest untouched.
    pub fn enable_memory_backed(&mut self) -> Result<(), ManifestError> {
        let Entries::Fixed(entries) = &self.entries else {
            return Ok(());
        };
        let indexed = IndexedManifest::from_slice(&entries[..self.len])?;
        self.entries = Entries::Memory(indexed);
        Ok(())
    }
    pub(crate) fn reserve_intentions(&mut self, additional: usize) -> Result<(), ManifestError> {
        let Entries::Memory(indexed) = &mut self.entries else {
            return Err(ManifestError::Capacity);
        };
        indexed.reserve_inserts(additional)
    }
    pub(crate) fn is_memory_backed(&self) -> bool {
        matches!(self.entries, Entries::Memory(_))
    }
    // Reserve metadata before any physical descriptor publication.
    // Committing the validated update cannot allocate.
    pub(crate) fn reserve_update(
        &mut self,
        remove: Option<Mapping>,
        add: Option<Mapping>,
    ) -> Result<(), ManifestError> {
        if add.is_none() {
            return Ok(());
        }
        match &mut self.entries {
            Entries::Fixed(_) => Ok(()),
            Entries::Memory(indexed) => {
                let _ = remove;
                indexed.reserve_inserts(1)
            }
        }
    }
    pub const fn len(&self) -> usize {
        self.len
    }
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn iter(&self) -> impl Iterator<Item = &Mapping> {
        match &self.entries {
            Entries::Fixed(entries) => ManifestIter::Fixed(entries[..self.len].iter()),
            Entries::Memory(indexed) => ManifestIter::Indexed(indexed.by_virt.iter()),
        }
    }
    pub(crate) fn find_virtual(&self, addr: u64) -> Option<Mapping> {
        match &self.entries {
            Entries::Fixed(entries) => entries[..self.len].iter().flatten().copied().find(|m| {
                m.virtual_range.start().get() <= addr && addr < m.virtual_range.end().get()
            }),
            Entries::Memory(indexed) => indexed.find_virtual(addr),
        }
    }
    pub(crate) fn contains_exact(&self, mapping: Mapping) -> bool {
        match &self.entries {
            Entries::Fixed(entries) => entries[..self.len].iter().any(|e| *e == Some(mapping)),
            Entries::Memory(indexed) => indexed.contains_exact(mapping),
        }
    }
    pub(crate) fn overlaps_virtual(&self, range: VirtRange) -> bool {
        match &self.entries {
            Entries::Fixed(entries) => {
                entries[..self.len].iter().flatten().any(|m| m.virtual_range.overlaps(range))
            }
            Entries::Memory(indexed) => indexed.overlaps_virtual(range, None),
        }
    }
    /// Exact coverage, including translation identity and attributes. This is
    /// numeric evidence, not authority to access physical bytes.
    pub fn covers(&self, requested: Mapping) -> bool {
        let mut cursor = requested.virtual_range.start().get();
        let end = requested.virtual_range.end().get();
        while cursor < end {
            let Some(mapping) = self.find_virtual(cursor) else {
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
    /// Repartition already validated, identical coverage without changing any
    /// translation, permission or alias. Used before partial owned retirement.
    pub(crate) fn isolate_owned(&mut self, requested: Mapping) -> Result<(), ManifestError> {
        if requested.kind != MemoryKind::Normal || !self.covers(requested) {
            return Err(ManifestError::VirtualOverlap);
        }
        if self.contains_exact(requested) {
            return Ok(());
        }
        let start = requested.virtual_range.start().get();
        let end = requested.virtual_range.end().get();
        let mut parts = [None; 3];
        parts[0] = Some(requested);
        match &mut self.entries {
            Entries::Fixed(entries) => {
                let mut removed = 0;
                for m in entries[..self.len]
                    .iter()
                    .flatten()
                    .filter(|m| m.virtual_range.overlaps(requested.virtual_range))
                {
                    removed += 1;
                    for (slot, a, b) in [
                        (1, m.virtual_range.start().get(), start),
                        (2, end, m.virtual_range.end().get()),
                    ] {
                        if a < b {
                            let pa = m.physical_range.start().get()
                                + (a - m.virtual_range.start().get());
                            parts[slot] = Some(Mapping::new(
                                VirtRange::new(crate::VirtAddr::new(a), b - a)
                                    .map_err(|_| ManifestError::LengthMismatch)?,
                                PhysRange::new(crate::PhysAddr::new(pa), b - a)
                                    .map_err(|_| ManifestError::LengthMismatch)?,
                                m.permissions,
                                m.kind,
                            )?);
                        }
                    }
                }
                let needed = self.len - removed + parts.iter().flatten().count();
                if needed > entries.len() {
                    return Err(ManifestError::Capacity);
                }
                let mut kept = 0;
                for i in 0..self.len {
                    let entry = entries[i];
                    if !entry.is_some_and(|m| m.virtual_range.overlaps(requested.virtual_range)) {
                        entries[kept] = entry;
                        kept += 1;
                    }
                }
                for part in parts.into_iter().flatten() {
                    entries[kept] = Some(part);
                    kept += 1;
                }
                for i in kept..self.len {
                    entries[i] = None;
                }
                self.len = kept;
                Ok(())
            }
            Entries::Memory(indexed) => {
                let mut overlapping = Vec::new();
                let mut cursor = start;
                while cursor < end {
                    let Some(m) = indexed.find_virtual(cursor) else {
                        return Err(ManifestError::VirtualOverlap);
                    };
                    overlapping.try_reserve(1).map_err(|_| ManifestError::Capacity)?;
                    overlapping.push(m);
                    for (slot, a, b) in [
                        (1, m.virtual_range.start().get(), start),
                        (2, end, m.virtual_range.end().get()),
                    ] {
                        if a < b {
                            let pa = m.physical_range.start().get()
                                + (a - m.virtual_range.start().get());
                            parts[slot] = Some(Mapping::new(
                                VirtRange::new(crate::VirtAddr::new(a), b - a)
                                    .map_err(|_| ManifestError::LengthMismatch)?,
                                PhysRange::new(crate::PhysAddr::new(pa), b - a)
                                    .map_err(|_| ManifestError::LengthMismatch)?,
                                m.permissions,
                                m.kind,
                            )?);
                        }
                    }
                    cursor = end.min(m.virtual_range.end().get());
                }
                let add_count = parts.iter().flatten().count();
                indexed.reserve_inserts(add_count)?;
                for m in overlapping {
                    let _ = indexed.remove_exact(m);
                    self.len -= 1;
                }
                for part in parts.into_iter().flatten() {
                    indexed.insert_prevalidated(part);
                    self.len += 1;
                }
                Ok(())
            }
        }
    }
    /// Internal exact removal preserves every surviving entry and alias rule.
    /// This numeric operation cannot split/change a mapping or mutate tables.
    pub(crate) fn remove_exact(&mut self, mapping: Mapping) -> bool {
        match &mut self.entries {
            Entries::Fixed(entries) => {
                let Some(index) = entries[..self.len]
                    .iter()
                    .position(|entry| *entry == Some(mapping))
                else {
                    return false;
                };
                entries.copy_within(index + 1..self.len, index);
                self.len -= 1;
                entries[self.len] = None;
                true
            }
            Entries::Memory(indexed) => {
                if indexed.remove_exact(mapping) {
                    self.len -= 1;
                    true
                } else {
                    false
                }
            }
        }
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
        self.reserve_update(None, Some(mapping))?;
        self.validate_update(None, Some(mapping), owned)?;
        self.append_prevalidated(mapping);
        Ok(())
    }
    /// Validate a prospective exact update without copying bounded intentions.
    pub(crate) fn validate_update(&self, remove: Option<Mapping>, add: Option<Mapping>, owned: bool) -> Result<(), ManifestError> {
        self.validate_aliases(remove, add, owned, false, None)
    }
    pub(crate) fn validate_owned_executable_update(&self, remove: Option<Mapping>, add: Option<Mapping>, hhdm: Option<u64>) -> Result<(), ManifestError> {
        self.validate_aliases(remove, add, true, true, hhdm)
    }
    // Exclusive table plans reserve storage and validate the identical update
    // before publication. No manifest writer can intervene.
    pub(crate) fn append_prevalidated(&mut self, mapping: Mapping) {
        match &mut self.entries {
            Entries::Fixed(entries) => {
                entries[self.len] = Some(mapping);
                self.len += 1;
            }
            Entries::Memory(indexed) => {
                indexed.insert_prevalidated(mapping);
                self.len += 1;
            }
        }
    }
    fn check_phys_alias(
        prior: Mapping,
        mapping: Mapping,
        owned: bool,
        executable_owner: bool,
        hhdm: Option<u64>,
    ) -> Result<(), ManifestError> {
        if prior.kind != mapping.kind {
            return Err(ManifestError::CacheAlias);
        }
        let direct_ram = hhdm.is_some_and(|offset| {
            prior.kind == MemoryKind::Normal
                && prior.physical_range.start().get().checked_add(offset)
                    == Some(prior.virtual_range.start().get())
        });
        if (mapping.permissions.executable()
            && (prior.permissions.writable() && !direct_ram
                || executable_owner && prior.permissions.executable() && hhdm.is_none()))
            || (mapping.permissions.writable() && prior.permissions.executable())
        {
            return Err(ManifestError::WritableExecutableAlias);
        }
        if !owned && prior.permissions.writable() != mapping.permissions.writable() {
            return Err(ManifestError::WritableReadOnlyAlias);
        }
        Ok(())
    }
    fn validate_aliases(
        &self,
        remove: Option<Mapping>,
        add: Option<Mapping>,
        owned: bool,
        executable_owner: bool,
        hhdm: Option<u64>,
    ) -> Result<(), ManifestError> {
        let Some(mapping) = add else { return Ok(()); };
        if owned && !executable_owner && mapping.permissions.executable() {
            return Err(ManifestError::WritableExecutableAlias);
        }
        match &self.entries {
            Entries::Fixed(entries) => {
                for prior in entries[..self.len]
                    .iter()
                    .flatten()
                    .filter(|prior| Some(**prior) != remove)
                {
                    if prior.virtual_range.overlaps(mapping.virtual_range) {
                        return Err(ManifestError::VirtualOverlap);
                    }
                    if prior.physical_range.overlaps(mapping.physical_range) {
                        Self::check_phys_alias(*prior, mapping, owned, executable_owner, hhdm)?;
                    }
                }
                if self.len == entries.len() && remove.is_none() {
                    return Err(ManifestError::Capacity);
                }
                Ok(())
            }
            Entries::Memory(indexed) => {
                if indexed.overlaps_virtual(mapping.virtual_range, remove) {
                    return Err(ManifestError::VirtualOverlap);
                }
                indexed.visit_phys_overlaps(mapping.physical_range, remove, |prior| {
                    Self::check_phys_alias(prior, mapping, owned, executable_owner, hhdm)
                })
            }
        }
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

    #[test]
    fn memory_backed_indexed_manifest_matches_alias_and_range_contracts_across_splits() {
        let mut manifest = Manifest::<16>::new();
        // Large (> SMALL_PHYS_MAX) HHDM-like direct RAM mapping.
        let hhdm = mapping(0xffff_8000_0000_0000, 0x0, 2048, Permissions::ReadWrite, MemoryKind::Normal);
        manifest.insert(hhdm).unwrap();
        manifest.enable_memory_backed().unwrap();

        let mut live = std::vec::Vec::new();
        for i in 0..400u64 {
            let va = 0x0000_0400_0000_0000 + ((i * 37) % 400) * 0x20000;
            let pa = 0x0000_0000_0010_0000 + i * 0x10000;
            let m = mapping(va, pa, 16, Permissions::ReadWrite, MemoryKind::Normal);
            manifest.insert_owned_alias(m).unwrap();
            live.push(m);
        }
        assert_eq!(manifest.len(), 401);
        for &m in &live {
            assert!(manifest.contains_exact(m));
            assert_eq!(manifest.find_virtual(m.virtual_range().start().get()), Some(m));
            assert_eq!(manifest.find_virtual(m.virtual_range().end().get() - 1), Some(m));
            assert!(manifest.overlaps_virtual(m.virtual_range()));
            assert!(manifest.covers(m));
        }
        // Alias rejection against both large (HHDM) and small mappings.
        let bad_cache = mapping(0x0000_0500_0000_0000, 0x0010_0000, 1, Permissions::ReadWrite, MemoryKind::Device);
        assert_eq!(manifest.insert_owned_alias(bad_cache), Err(ManifestError::CacheAlias));
        let bad_virt = mapping(live[100].virtual_range().start().get() + 4096, 0x9000_0000, 1, Permissions::ReadWrite, MemoryKind::Normal);
        assert_eq!(manifest.insert_owned_alias(bad_virt), Err(ManifestError::VirtualOverlap));
        let ro_alias = mapping(0x0000_0500_0000_0000, live[200].physical_range().start().get(), 16, Permissions::ReadOnly, MemoryKind::Normal);
        assert_eq!(manifest.insert(ro_alias), Err(ManifestError::WritableReadOnlyAlias));
        manifest.insert_owned_alias(ro_alias).unwrap();
        assert!(manifest.remove_exact(ro_alias));

        // Partial isolation inside a memory-backed mapping.
        let target = live[50];
        let mid = mapping(
            target.virtual_range().start().get() + 4096,
            target.physical_range().start().get() + 4096,
            4,
            Permissions::ReadWrite,
            MemoryKind::Normal,
        );
        manifest.isolate_owned(mid).unwrap();
        assert!(manifest.contains_exact(mid));
        assert!(manifest.covers(target));
        assert!(manifest.remove_exact(mid));
        assert!(!manifest.overlaps_virtual(mid.virtual_range()));

        // Remove all other entries (exercising empty block recycling) and re-insert.
        for (idx, &m) in live.iter().enumerate() {
            if idx == 50 { continue; }
            assert!(manifest.remove_exact(m));
            assert!(!manifest.contains_exact(m));
        }
        assert_eq!(manifest.len(), 3); // hhdm + 2 split remainders of live[50]
        let fresh = mapping(0x0000_0600_0000_0000, 0x8000_0000, 16, Permissions::ReadWrite, MemoryKind::Normal);
        manifest.insert_owned_alias(fresh).unwrap();
        assert!(manifest.contains_exact(fresh));
    }

    #[test]
    fn shared_executable_aliases_require_hhdm_and_preserve_wx_exclusion() {
        let mut manifest = Manifest::<16>::new();
        let hhdm_off = 0xffff_8000_0000_0000u64;
        let hhdm = mapping(hhdm_off, 0x0, 2048, Permissions::ReadWrite, MemoryKind::Normal);
        manifest.insert(hhdm).unwrap();
        let rx1 = mapping(0x0000_0400_0000_0000, 0x0020_0000, 512, Permissions::ReadExecute, MemoryKind::Normal);
        let rx2 = mapping(0x0000_0400_0040_0000, 0x0020_0000, 512, Permissions::ReadExecute, MemoryKind::Normal);
        let ro2 = mapping(0x0000_0400_0080_0000, 0x0020_0000, 512, Permissions::ReadOnly, MemoryKind::Normal);
        let rw_bad = mapping(0x0000_0400_00c0_0000, 0x0020_0000, 512, Permissions::ReadWrite, MemoryKind::Normal);

        manifest.validate_owned_executable_update(None, Some(rx1), Some(hhdm_off)).unwrap();
        manifest.append_prevalidated(rx1);

        // Second RX alias of the same immutable physical extent is allowed when HHDM-backed,
        // rejected when HHDM is absent, and any non-HHDM RW alias is strictly rejected (W^X).
        manifest.validate_owned_executable_update(None, Some(rx2), Some(hhdm_off)).unwrap();
        assert_eq!(
            manifest.validate_owned_executable_update(None, Some(rx2), None),
            Err(ManifestError::WritableExecutableAlias)
        );
        manifest.validate_owned_executable_update(None, Some(ro2), Some(hhdm_off)).unwrap();
        assert_eq!(
            manifest.validate_owned_executable_update(None, Some(rw_bad), Some(hhdm_off)),
            Err(ManifestError::WritableExecutableAlias)
        );
    }

    #[test]
    fn sorted_blocks_coalesce_prevents_fragmentation_and_preserves_aliases() {
        let mut manifest = Manifest::<8>::new();
        manifest.enable_memory_backed().unwrap();
        let mut entries = std::vec::Vec::new();
        for i in 0..1024u64 {
            let m = mapping(
                0x0000_0400_0000_0000 + i * 0x10000,
                0x0000_0000_1000_0000 + i * 0x10000,
                8,
                Permissions::ReadWrite,
                MemoryKind::Normal,
            );
            manifest.insert_owned_alias(m).unwrap();
            entries.push(m);
        }
        // Keep 1 out of every 32 entries pinned while deleting the other 31 (worst-case sparse blocks).
        let mut kept = std::vec::Vec::new();
        for (idx, &m) in entries.iter().enumerate() {
            if idx % 32 == 0 {
                kept.push(m);
            } else {
                assert!(manifest.remove_exact(m));
            }
        }
        assert_eq!(manifest.len(), kept.len());
        if let Entries::Memory(ref indexed) = manifest.entries {
            assert!(
                indexed.by_virt.order.len() <= 4,
                "expected sparse blocks to coalesce, got {} blocks",
                indexed.by_virt.order.len()
            );
            assert!(
                indexed.small_phys.order.len() <= 4,
                "expected sparse phys blocks to coalesce, got {} blocks",
                indexed.small_phys.order.len()
            );
        }
        for &m in &kept {
            assert!(manifest.contains_exact(m));
            assert!(manifest.overlaps_virtual(m.virtual_range));
            // Physical alias check must still find every surviving entry after coalesce.
            let bad = mapping(
                0x0000_0500_0000_0000 + m.virtual_range.start().get(),
                m.physical_range.start().get(),
                8,
                Permissions::ReadOnly,
                MemoryKind::Device,
            );
            assert_eq!(manifest.insert_owned_alias(bad), Err(ManifestError::CacheAlias));
        }
    }
}
