//! Page-file sections. A handle owns initialized physical extents. A view
//! owns a separate VA reservation and a reference to each mapped extent.
use super::*;
use crate::arch::memory::owned::SharedPhysExtent;

pub(super) struct Section {
    pub(super) len: usize,
    chunks: Vec<(u64, Arc<SharedPhysExtent>)>,
    mf_frame: u64,
    mf_grant: u64,
    mf_pid: u32,
}

impl Drop for Section {
    fn drop(&mut self) {
        if self.mf_grant != 0 {
            let _ = crate::derpl_bridge::mf_section_close(self.mf_pid, self.mf_grant);
            loop {
                let rec = crate::derpl_bridge::mf_pop_section();
                if rec.section_id == 0 {
                    break;
                }
                if rec.frame != 0 {
                    let _ = crate::derpl_bridge::mf_unregister(rec.frame);
                }
            }
        } else if self.mf_frame != 0 {
            let _ = crate::derpl_bridge::mf_unregister(self.mf_frame);
        }
    }
}

impl Section {
    pub(super) fn allocate(len: usize) -> Option<Arc<Self>> {
        let env = HOST_ENV.get()?;
        let size = (len as u64).checked_next_multiple_of(PAGE_BYTES)?;
        let mut chunks = Vec::new();
        let mut pos = 0;
        while pos < size {
            let mut n = ((size - pos) / PAGE_BYTES).min(HUGEPAGE_PAGES);
            let pages = loop {
                let align = if n == HUGEPAGE_PAGES { n } else { 1 };
                match env.frames.allocate(n, align) {
                    Ok(pages) => break pages,
                    Err(_) if n > 1 => n /= 2,
                    Err(_) => return None,
                }
            };
            chunks.push((pos, SharedPhysExtent::new_data(pages)?));
            pos += n * PAGE_BYTES;
        }
        let (mf_frame, mf_grant, mf_pid) = if chunks.len() == 1 {
            let pid = win32_get_current_process_id().max(1);
            let _ = crate::derpl_bridge::mf_configure(1);
            let extent = &chunks[0].1;
            let pages = extent.bytes() / PAGE_BYTES;
            let frame = crate::derpl_bridge::mf_register(extent.phys_start(), 1, pages);
            if frame != 0 {
                let grant = crate::derpl_bridge::mf_section_create(
                    pid,
                    frame,
                    (len as u64).max(1).min(extent.bytes()),
                    3,
                );
                if grant != 0 {
                    (frame, grant, pid)
                } else {
                    let _ = crate::derpl_bridge::mf_unregister(frame);
                    (0, 0, 0)
                }
            } else {
                (0, 0, 0)
            }
        } else {
            (0, 0, 0)
        };
        Some(Arc::new(Self {
            len,
            chunks,
            mf_frame,
            mf_grant,
            mf_pid,
        }))
    }

    pub(super) fn map(
        self: &Arc<Self>,
        offset: u64,
        bytes: usize,
        view: SectionView,
    ) -> Result<u64, u32> {
        if offset % 65536 != 0 {
            return Err(1132);
        } // ERROR_MAPPED_ALIGNMENT
        let range = mapping_view_range(self.len, offset, bytes).ok_or(87u32)?;
        let len = (range.len() as u64).next_multiple_of(PAGE_BYTES);
        let end = offset + len;
        let env = HOST_ENV.get().ok_or(8u32)?;
        let align = if len >= HUGEPAGE_BYTES && offset % HUGEPAGE_BYTES == 0 {
            HUGEPAGE_BYTES
        } else {
            65536
        };
        let res = env.host.reserve_owned(len, align).map_err(|_| 8u32)?;
        let base = res.address();
        let mut guard = ImageReservation::new(env.host, res);
        let owner = guard.reservation.as_mut().unwrap();
        let (access, protection) = match view {
            SectionView::Read => (ReservationAccess::ReadOnly, PAGE_READONLY),
            _ => (ReservationAccess::ReadWrite, PAGE_READWRITE),
        };
        let mut specs = Vec::new();
        let first = self
            .chunks
            .partition_point(|(start, chunk)| start + chunk.bytes() <= offset);
        for (start, chunk) in &self.chunks[first..] {
            if *start >= end {
                break;
            }
            let at = offset.max(*start);
            let count = end.min(start + chunk.bytes()) - at;
            let source = at - start;
            let dest = at - offset;
            if view == SectionView::Copy {
                // Capture an independent snapshot before exposing any byte.
                let mut private = env
                    .frames
                    .allocate(count / PAGE_BYTES, 1)
                    .map_err(|_| 8u32)?;
                let src = chunk.phys_start() + chunk.hhdm() + source;
                if !crate::win64_extended::read_bytes(src, private.as_bytes_mut()) {
                    return Err(998);
                }
                env.host
                    .commit_owned(owner, dest, private)
                    .map_err(|_| 8u32)?;
            } else {
                let huge = count == HUGEPAGE_BYTES && (base + dest) % HUGEPAGE_BYTES == 0;
                specs.push((dest, Arc::clone(chunk), source, count, access, huge));
            }
        }
        if view == SectionView::Copy {
            if !crate::win64_jobs::view(base, range.len()) {
                return Err(8);
            }
        } else {
            env.host
                .commit_shared_owned_batch(owner, specs)
                .map_err(|_| 8u32)?;
        }
        insert_view(MappedView {
            base,
            pid: win32_get_current_process_id(),
            data: MappingData::Anonymous(Arc::clone(self)),
            backing: None,
            len,
            protection,
            _reservation: Some(guard),
        });
        Ok(base)
    }
}
