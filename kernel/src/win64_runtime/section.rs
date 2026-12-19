//! Page-file section handles own registered physical runs. Each published
//! view has a distinct VA and keeps only the runs that it actually maps.
use super::*;
use crate::frame_owner::ledger::{self, Extent, View};
use aluminos_win64::derpl_ffi::vm_memory::wvm_view_range;

pub(super) struct Section {
    pub(super) len: usize,
    chunks: Vec<(u64, Arc<Extent>)>,
    // MappingData is the parent's lifetime token for both handles and views.
    // Keep the reservation with its ledger records through every error path.
    view: Option<View>,
}

impl Drop for Section {
    fn drop(&mut self) {
        if let Some(view) = self.view.take() {
            view.retire();
        }
    }
}

impl Section {
    pub(super) fn allocate(len: usize) -> Option<Arc<Self>> {
        let env = HOST_ENV.get()?;
        if len == 0 {
            return None;
        }
        ledger::service_retirements();
        let size = (len as u64).checked_next_multiple_of(PAGE_BYTES)?;
        let mut chunks = Vec::new();
        let mut pos = 0;
        while pos < size {
            // Prefer a whole run, retaining the native fragmentation fallback.
            // A contiguous section larger than 256 MiB still needs one slot.
            let mut n = (size - pos) / PAGE_BYTES;
            let pages = loop {
                let align = if n >= HUGEPAGE_PAGES {
                    HUGEPAGE_PAGES
                } else {
                    1
                };
                match env.frames.allocate(n, align) {
                    Ok(pages) => break pages,
                    Err(_) if n > 1 => n /= 2,
                    Err(_) => return None,
                }
            };
            let bytes = (len as u64 - pos).min(n * PAGE_BYTES);
            chunks.try_reserve(1).ok()?;
            chunks.push((pos, Extent::new(pages, Some(bytes))?));
            pos += n * PAGE_BYTES;
        }
        Some(Arc::new(Self {
            len,
            chunks,
            view: None,
        }))
    }

    pub(super) fn map(
        self: &Arc<Self>,
        offset: u64,
        bytes: usize,
        view: SectionView,
    ) -> Result<u64, u32> {
        let window = wvm_view_range(self.len as u64, offset, bytes as u64);
        if window.error != 0 {
            return Err(window.error);
        }
        let len = window.extra;
        let requested_end = offset + window.value;
        let end = offset.checked_add(len).ok_or(87u32)?;
        let env = HOST_ENV.get().ok_or(8u32)?;
        let pid = win32_get_current_process_id();
        ledger::service_retirements();
        let align = if len >= HUGEPAGE_BYTES && offset % HUGEPAGE_BYTES == 0 {
            HUGEPAGE_BYTES
        } else {
            65536
        };
        let res = env.host.reserve_owned(len, align).map_err(|_| 8u32)?;
        let base = res.address();
        let mut mapped = Self {
            len: window.value as usize,
            chunks: Vec::new(),
            view: Some(View::new(env.host, res, pid)),
        };
        let lease = mapped.view.as_mut().ok_or(8u32)?;
        let (access, protection, flags) = match view {
            SectionView::Read => (ReservationAccess::ReadOnly, PAGE_READONLY, 1),
            SectionView::Write | SectionView::Copy => {
                (ReservationAccess::ReadWrite, PAGE_READWRITE, 3)
            }
        };
        let mut specs = Vec::new();
        let first = self
            .chunks
            .partition_point(|(start, chunk)| start + chunk.backing().bytes() <= offset);
        for (start, chunk) in &self.chunks[first..] {
            if *start >= end {
                break;
            }
            let at = offset.max(*start);
            let count = end.min(start + chunk.backing().bytes()) - at;
            let requested = (requested_end - at).min(count);
            let source = at - start;
            let dest = at - offset;
            let (run, source) = if view == SectionView::Copy {
                // Commit only this private snapshot. Leave the final partial
                // page zeroed beyond the requested window.
                let mut private = env
                    .frames
                    .allocate_view(count / PAGE_BYTES)
                    .map_err(|_| 8u32)?;
                let src = chunk.backing().phys_start() + chunk.backing().hhdm() + source;
                if !crate::win64_extended::read_bytes(
                    src,
                    &mut private.as_bytes_mut()[..requested as usize],
                ) {
                    return Err(998);
                }
                (Extent::new(private, None).ok_or(8u32)?, 0)
            } else {
                (Arc::clone(chunk), source)
            };
            let backing = Arc::clone(run.backing());
            if !lease.admit(run, dest, source, requested, flags) {
                return Err(8);
            }
            let huge = count % HUGEPAGE_BYTES == 0
                && (base + dest) % HUGEPAGE_BYTES == 0
                && (backing.phys_start() + source) % HUGEPAGE_BYTES == 0;
            specs.try_reserve(1).map_err(|_| 8u32)?;
            specs.push((dest, backing, source, count, access, huge));
        }
        if specs.is_empty() {
            return Err(87);
        }
        env.host
            .commit_shared_owned_batch(lease.owner(), specs)
            .map_err(|_| 8u32)?;
        if view == SectionView::Copy && !crate::win64_jobs::view(base, window.value as usize) {
            return Err(8);
        }
        insert_view(MappedView {
            base,
            pid,
            data: MappingData::Anonymous(Arc::new(mapped)),
            backing: None,
            len,
            protection,
            _reservation: None,
        });
        Ok(base)
    }
}
