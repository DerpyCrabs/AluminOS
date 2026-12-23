// SPDX-License-Identifier: MIT
//! Per-device NVK address reservations for COPY and GR. Reserved but
//! unbound pages must never appear in the mappings sent to Nova.
#![forbid(unsafe_code)]
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};

/// GEM handles are unique per open DRM file, not per import. The table
/// never owns a strong reference, so even the last VA can retire the BO.
pub(super) struct Handles<T>(Mutex<BTreeMap<u32, Weak<T>>>);

impl<T> Handles<T> {
    pub(super) fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    pub(super) fn acquire(
        &self,
        open: impl FnOnce() -> Option<u32>,
        wrap: impl FnOnce(u32) -> Option<T>,
        close: impl FnOnce(u32),
    ) -> Option<Arc<T>> {
        // FD_TO_HANDLE must run inside the same critical section as GEM_CLOSE.
        let mut live = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let handle = open()?;
        if let Some(owner) = live.get(&handle).and_then(Weak::upgrade) {
            return Some(owner);
        }
        let Some(object) = wrap(handle) else {
            live.remove(&handle);
            close(handle);
            return None;
        };
        let owner = Arc::new(object);
        live.insert(handle, Arc::downgrade(&owner));
        Some(owner)
    }

    pub(super) fn release(&self, handle: u32, object: &T, close: impl FnOnce()) {
        let mut live = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The last strong count reached zero before Drop took the lock.
        // Another import may already have taken over this very handle.
        if live
            .get(&handle)
            .is_some_and(|w| std::ptr::eq(w.as_ptr(), object))
        {
            live.remove(&handle);
            close();
        }
    }
}

pub(super) const FIRST: u64 = 1 << 32;
pub(super) const END: u64 = 1 << 39;

struct Region<T> {
    kind: u8,
    size: u64,
    // Sorted, disjoint, maximally coalesced runs within this reservation.
    runs: Vec<Run<T>>,
}

struct Run<T> {
    start: u64,
    end: u64,
    object: Arc<T>,
    offset: u64,
}

impl<T> Run<T> {
    fn joins(&self, next: &Self) -> bool {
        self.end == next.start
            && self.offset + (self.end - self.start) == next.offset
            && Arc::ptr_eq(&self.object, &next.object)
    }
}

impl<T> Region<T> {
    // Replace [start, end). Only the two edge runs may survive partially.
    fn replace(&mut self, start: u64, end: u64, mut new: Option<Run<T>>) {
        let runs = &mut self.runs;
        let mut first = runs.partition_point(|r| r.end <= start);
        if let (Some(old), Some(next)) = (runs.get(first), &new) {
            if old.start <= start
                && old.end >= end
                && old.offset + (start - old.start) == next.offset
                && Arc::ptr_eq(&old.object, &next.object)
            {
                return;
            }
        }
        let mut after = runs.partition_point(|r| r.start < end);
        if first < after && runs[first].start < start {
            let left = &mut runs[first];
            let old_end = std::mem::replace(&mut left.end, start);
            if old_end > end {
                // Only splitting a single run into two needs another owner.
                let right = Run {
                    start: end,
                    end: old_end,
                    object: left.object.clone(),
                    offset: left.offset + (end - left.start),
                };
                runs.insert(first + 1, right);
            }
            first += 1;
        }
        if first < after && runs[after - 1].end > end {
            after -= 1;
            let right = &mut runs[after];
            right.offset += end - right.start;
            right.start = end;
        }
        if let Some(run) = &mut new {
            if first > 0 && runs[first - 1].joins(run) {
                first -= 1;
                run.start = runs[first].start;
                run.offset = runs[first].offset;
            }
            if after < runs.len() && run.joins(&runs[after]) {
                run.end = runs[after].end;
                after += 1;
            }
        }
        runs.splice(first..after, new);
    }
}

// The mapping table owns the Arcs. A snapshot only mirrors their immutable
// handle and layout, with every edit made under the same device lock.
pub(super) trait Snapshot<T> {
    fn replace(&mut self, va: u64, size: u64, kind: u8, binding: Option<(&T, u64)>);
}

pub(super) struct Space<T, S = ()> {
    regions: BTreeMap<u64, Region<T>>,
    // Skip the occupied prefix without changing first-fit VA selection.
    first_free: u64,
    pub(super) snapshot: S,
}

#[cfg(test)]
pub(super) struct Mapping<'a, T> {
    pub va: u64,
    pub kind: u8,
    pub bytes: u64,
    pub object: &'a Arc<T>,
    pub offset: u64,
}

#[cfg(test)]
impl<T> Snapshot<T> for () {
    fn replace(&mut self, _: u64, _: u64, _: u8, _: Option<(&T, u64)>) {}
}

#[cfg(test)]
impl<T> Space<T> {
    pub(super) fn new() -> Self {
        Self::with_snapshot(())
    }
}

impl<T, S: Snapshot<T>> Space<T, S> {
    pub(super) fn with_snapshot(snapshot: S) -> Self {
        Self {
            regions: BTreeMap::new(),
            first_free: FIRST,
            snapshot,
        }
    }

    #[cfg(test)]
    pub(super) fn reserve(&mut self, size: u64, align: u64) -> Option<u64> {
        self.reserve_kind(size, align, 0)
    }

    pub(super) fn reserve_kind(&mut self, size: u64, align: u64, kind: u8) -> Option<u64> {
        let align = align.max(4096);
        if size == 0 || size & 4095 != 0 || !align.is_power_of_two() {
            return None;
        }
        // Physical raw images own their complete PD0 windows. Only the
        // real image is bound, the tail stays unmapped until free().
        let (size, align) = match kind {
            0..=6 => (size, align),
            8 | 10..=14 if size.is_multiple_of(65536) => {
                (size.checked_next_multiple_of(1 << 21)?, align.max(1 << 21))
            }
            _ => return None,
        };
        let mut start = self.first_free.checked_next_multiple_of(align)?;
        for (&addr, region) in self.regions.range(self.first_free..) {
            if start.checked_add(size)? <= addr {
                break;
            }
            start = (addr + region.size).checked_next_multiple_of(align)?;
        }
        if start.checked_add(size)? > END {
            return None;
        }
        self.regions.insert(
            start,
            Region {
                kind,
                size,
                runs: Vec::new(),
            },
        );
        if start == self.first_free {
            self.first_free += size;
            while let Some(next) = self.regions.get(&self.first_free) {
                self.first_free += next.size;
            }
        }
        Some(start)
    }

    pub(super) fn free(&mut self, base: u64) {
        if let Some(region) = self.regions.remove(&base) {
            self.first_free = self.first_free.min(base);
            if !region.runs.is_empty() {
                self.snapshot.replace(base, region.size, region.kind, None);
            }
        }
    }

    pub(super) fn bind(
        &mut self,
        base: u64,
        offset: u64,
        size: u64,
        object: Option<(Arc<T>, u64, u64)>,
    ) -> Option<()> {
        let region = self.regions.get_mut(&base)?;
        let end = offset.checked_add(size)?;
        if size == 0 || (offset | size) & 4095 != 0 || end > region.size {
            return None;
        }
        let new = if let Some((object, start, limit)) = object {
            if start & 4095 != 0 || start.checked_add(size)? > limit {
                return None;
            }
            Some(Run {
                start: offset,
                end,
                object,
                offset: start,
            })
        } else {
            None
        };
        self.snapshot.replace(
            base + offset,
            size,
            region.kind,
            new.as_ref().map(|run| (run.object.as_ref(), run.offset)),
        );
        region.replace(offset, end, new);
        Some(())
    }

    // Adjacent reservations may also join in the kernel snapshot. Keep
    // them distinct in Space so freeing one never invalidates the other.
    #[cfg(test)]
    pub(super) fn mappings(&self, limit: usize) -> Option<Vec<Mapping<'_, T>>> {
        let count = self.regions.values().map(|r| r.runs.len()).sum::<usize>();
        let mut ranges: Vec<Mapping<'_, T>> = Vec::with_capacity(count.min(limit));
        for (&base, region) in &self.regions {
            for run in &region.runs {
                let va = base + run.start;
                let bytes = run.end - run.start;
                if let Some(last) = ranges.last_mut() {
                    if last.kind == region.kind
                        && last.va + last.bytes == va
                        && last.offset + last.bytes == run.offset
                        && Arc::ptr_eq(last.object, &run.object)
                    {
                        last.bytes += bytes;
                        continue;
                    }
                }
                if ranges.len() >= limit {
                    return None;
                }
                ranges.push(Mapping {
                    kind: region.kind,
                    va,
                    bytes,
                    object: &run.object,
                    offset: run.offset,
                });
            }
        }
        Some(ranges)
    }

    // One GEM_COPY range must map consecutive bytes of just one GEM object.
    pub(super) fn resolve(&self, addr: u64, len: u64) -> Option<(Arc<T>, u64)> {
        let (&base, region) = self.regions.range(..=addr).next_back()?;
        let offset = addr - base;
        let end = offset.checked_add(len)?;
        if len == 0 || end > region.size {
            return None;
        }
        let first = region.runs.partition_point(|r| r.end <= offset);
        let run = region.runs.get(first)?;
        if run.start > offset || end > run.end {
            return None;
        }
        Some((run.object.clone(), run.offset + (offset - run.start)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_handle_independent_va_lifetimes() {
        let handles = Handles::new();
        let create = || handles.acquire(|| Some(3), Some, |_| panic!()).unwrap();
        let original = create();
        let imported = handles
            .acquire(|| Some(3), |_| panic!(), |_| panic!())
            .unwrap();
        assert!(Arc::ptr_eq(&original, &imported));
        let other_file = Handles::new();
        let foreign = other_file.acquire(|| Some(3), Some, |_| panic!()).unwrap();
        assert!(!Arc::ptr_eq(&original, &foreign));

        let mut space = Space::new();
        let a = space.reserve(4096, 4096).unwrap();
        let b = space.reserve(4096, 4096).unwrap();
        space.bind(a, 0, 4096, Some((original, 0, 4096))).unwrap();
        space.bind(b, 0, 4096, Some((imported, 0, 4096))).unwrap();
        space.free(a);
        let (live, _) = space.resolve(b, 4).unwrap();
        assert!(Arc::ptr_eq(&create(), &live));
        assert_eq!(Arc::strong_count(&live), 2);
    }

    #[test]
    fn reimport_can_overtake_the_old_destructor() {
        // Pause precisely after the strong count hits zero, before the
        // destructor can take the handle lock. Exercise both takeover paths.
        struct Object(u32, Arc<Handles<Object>>, Arc<std::sync::Barrier>);
        impl Drop for Object {
            fn drop(&mut self) {
                if self.0 == 1 {
                    self.2.wait();
                    self.2.wait();
                }
                self.1.release(7, self, || assert_eq!(self.0, 2));
            }
        }
        for fail in [false, true] {
            let handles = Arc::new(Handles::new());
            let gate = Arc::new(std::sync::Barrier::new(2));
            let object = |id| Object(id, handles.clone(), gate.clone());
            let old = handles
                .acquire(|| Some(7), |_| Some(object(1)), |_| panic!())
                .unwrap();
            let retire = std::thread::spawn(move || drop(old));
            gate.wait();
            let mut closed = false;
            let new = handles.acquire(
                || Some(7),
                |_| (!fail).then(|| object(2)),
                |handle| {
                    assert_eq!(handle, 7);
                    closed = true;
                },
            );
            gate.wait();
            retire.join().unwrap();
            assert_eq!(closed, fail);
            assert_eq!(new.is_none(), fail);
            drop(new);
            assert!(handles.0.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn rebind_and_holes() {
        let mut s = Space::new();
        let a = Arc::new(1);
        let b = Arc::new(2);
        let v = s.reserve(16384, 65536).unwrap();
        s.bind(v, 0, 12288, Some((a.clone(), 4096, 16384))).unwrap();
        assert_eq!(s.resolve(v + 4092, 8196), Some((a.clone(), 8188)));
        assert_eq!(s.resolve(v + 4092, 8200), None);
        s.bind(v, 4096, 4096, Some((b.clone(), 0, 4096))).unwrap();
        assert_eq!(s.resolve(v + 4092, 8), None);
        assert_eq!(s.resolve(v + 4096, 4), Some((b, 0)));
        assert_eq!(s.bind(v, 4096, 4096, Some((a.clone(), 8192, 8192))), None);
        s.bind(v, 4096, 4096, None).unwrap();
        assert_eq!(s.resolve(v + 4096, 4), None);
        assert_eq!(s.resolve(v + 8192, 4096), Some((a, 12288)));
        s.free(v);
        assert_eq!(s.reserve(4096, 0), Some(v));
        assert_eq!(s.resolve(v, 4), None);
    }

    #[test]
    fn snapshot_preserves_holes_aliases_and_rebindings() {
        let mut s = Space::new();
        let a = Arc::new(1);
        let b = Arc::new(2);
        let v = s.reserve(6 * 4096, 0).unwrap();
        let alias = s.reserve(2 * 4096, 0).unwrap();
        s.bind(alias, 0, 8192, Some((a.clone(), 0, 8192))).unwrap();
        s.bind(v, 0, 5 * 4096, Some((a.clone(), 4096, 6 * 4096)))
            .unwrap();
        s.bind(v, 8192, 4096, Some((b.clone(), 12288, 16384)))
            .unwrap();
        s.bind(v, 12288, 4096, None).unwrap();
        s.bind(v, 20480, 4096, Some((a.clone(), 0, 4096))).unwrap();
        assert!(s.mappings(4).is_none());
        let ranges = s.mappings(5).unwrap();
        assert_eq!(
            ranges
                .iter()
                .map(|r| (r.va, r.bytes, **r.object, r.offset))
                .collect::<Vec<_>>(),
            [
                (v, 8192, 1, 4096),
                (v + 8192, 4096, 2, 12288),
                (v + 16384, 4096, 1, 20480),
                (v + 20480, 4096, 1, 0),
                (alias, 8192, 1, 0),
            ]
        );
        s.free(v);
        let remaining = s.mappings(1).unwrap();
        assert_eq!(remaining[0].va, alias);
        assert_eq!(Arc::strong_count(&b), 1);
    }

    #[test]
    fn first_fit_skips_only_the_fully_reserved_prefix() {
        let mut s = Space::<u32>::new();
        let a = s.reserve(4096, 0).unwrap();
        let b = s.reserve(4096, 16384).unwrap();
        let c = s.reserve(8192, 4096).unwrap();
        assert_eq!((a, b, c), (FIRST, FIRST + 16384, FIRST + 4096));
        assert_eq!(s.reserve(4096, 0), Some(FIRST + 12288));
        assert_eq!(s.first_free, b + 4096);
        s.free(c);
        assert_eq!(s.reserve(12288, 0), Some(b + 4096));
        assert_eq!(s.reserve(8192, 0), Some(c));
        assert_eq!(s.first_free, b + 16384);
        s.free(a);
        assert_eq!(s.reserve(4096, 0), Some(a));
    }

    #[test]
    fn raw_image_padding_cannot_be_reused_by_small_pages() {
        let mut s = Space::<u32>::new();
        assert_eq!(s.reserve_kind(4096, 4096, 8), None);
        assert_eq!(s.reserve_kind(65536, 65536, 9), None);
        let base = s.reserve_kind(65536, 65536, 8).unwrap();
        assert_eq!(base, FIRST);
        assert_eq!(s.reserve(4096, 4096), Some(FIRST + (1 << 21)));
        s.free(base);
        assert_eq!(s.reserve(4096, 4096), Some(FIRST));
    }

    #[test]
    fn bounds() {
        let mut s = Space::<u32>::new();
        assert_eq!(s.reserve(4097, 4096), None);
        assert_eq!(s.reserve(4096, 12288), None);
        assert_eq!(s.reserve(END - FIRST, 0), Some(FIRST));
        assert_eq!(s.reserve(4096, 0), None);
        assert_eq!(s.resolve(u64::MAX, 4), None);
        assert_eq!(s.bind(FIRST, 4096, u64::MAX - 4095, None), None);
    }

    #[test]
    fn large_bindings_keep_one_owner_per_run() {
        let mut s = Space::new();
        let object = Arc::new(1);
        let size = 4u64 << 30;
        let v = s.reserve(size, 65536).unwrap();
        let bind = |offset| Some((object.clone(), offset, size));
        s.bind(v, 0, size, bind(0)).unwrap();
        let mid = size / 2;
        s.bind(v, mid, 4096, bind(mid)).unwrap();
        assert_eq!(Arc::strong_count(&object), 2);
        assert_eq!(s.resolve(v + 1, size - 1), Some((object.clone(), 1)));
        s.bind(v, mid, 4096, None).unwrap();
        s.bind(v, mid, 4096, None).unwrap();
        assert_eq!(Arc::strong_count(&object), 3);
        assert!(s.mappings(1).is_none());
        assert_eq!(s.resolve(v + mid - 1, 2), None);
        assert_eq!(s.resolve(v + size - 4, 4), Some((object.clone(), size - 4)));
        s.bind(v, mid, 4096, bind(mid)).unwrap();
        let snapshot = s.mappings(1).unwrap();
        assert_eq!(snapshot[0].bytes, size);
        assert_eq!(Arc::strong_count(&object), 2);
        s.bind(v, 0, size, None).unwrap();
        assert!(s.mappings(0).unwrap().is_empty());
        assert_eq!(Arc::strong_count(&object), 1);
    }

    #[test]
    fn compare_overlapping_binds_with_page_model() {
        const PAGE: u64 = 4096;
        let mut s = Space::new();
        let mut pages = [None; 32];
        let objects = [Arc::new(1), Arc::new(1)];
        let v = s.reserve(pages.len() as u64 * PAGE, 4096).unwrap();
        let mut seed = 53u32;
        let mut pick = |limit: usize| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize % limit
        };
        for _ in 0..1024 {
            let i = pick(pages.len());
            let n = 1 + pick(pages.len() - i);
            let offset = pick(8) as u64 * PAGE;
            let object = objects.get(pick(3));
            let binding = object.map(|obj| (obj.clone(), offset, 40 * PAGE));
            s.bind(v, i as u64 * PAGE, n as u64 * PAGE, binding)
                .unwrap();
            for (j, page) in pages[i..i + n].iter_mut().enumerate() {
                *page = object.map(|obj| (obj, offset + j as u64 * PAGE));
            }
            let snapshot = s.mappings(pages.len()).unwrap();
            let mut cursor = snapshot.iter().flat_map(|m| {
                (0..m.bytes)
                    .step_by(PAGE as usize)
                    .map(move |d| (m.va + d, m.object, m.offset + d))
            });
            for (index, &expected) in pages.iter().enumerate() {
                let addr = v + index as u64 * PAGE;
                let resolved = s.resolve(addr + 3, PAGE - 3);
                if let Some((obj, at)) = expected {
                    let (va, mapped, offset) = cursor.next().unwrap();
                    assert_eq!((va, offset), (addr, at));
                    assert!(Arc::ptr_eq(mapped, obj));
                    let (live, byte) = resolved.unwrap();
                    assert!(Arc::ptr_eq(&live, obj));
                    assert_eq!(byte, at + 3);
                } else {
                    assert!(resolved.is_none());
                }
            }
            assert!(cursor.next().is_none());
            assert!(s.regions[&v]
                .runs
                .windows(2)
                .all(|pair| !pair[0].joins(&pair[1])));
        }
    }
}
