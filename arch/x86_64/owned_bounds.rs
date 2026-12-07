//! Owned-view address geometry; no allocation or mapping authority.
#![forbid(unsafe_code)]

// Preserve the publication journal's ancestor headroom on every operation.
pub(super) const CHUNK_PAGES: u64 = crate::boot_store::OWNED_EXTENSION_WRITES as u64 - 8;
pub const WINDOW_START: u64 = 0x0000_0400_0000_0000;
/// Dedicated 8 TiB 2 MiB-aligned huge-page VA sub-window inside `[WINDOW_START, WINDOW_END)`.
/// Keeps 4 KiB page-table allocations (`MAP_STACK`, small `mmap`, `OwnedMapping`, 4 TiB LibGC cages)
/// in `[WINDOW_START, HUGE_WINDOW_START)` (8 TiB) and 2 MiB huge commitments / `.so` mappings
/// in `[HUGE_WINDOW_START, WINDOW_END)` (8 TiB) so 2 MiB PD slots never degrade to 4 KiB PTs.
pub const HUGE_WINDOW_START: u64 = 0x0000_0C00_0000_0000;
// 16 TiB of low canonical VA admits independent multi-TiB guarded cages.
// Reserving it allocates metadata only; physical pages are committed on demand.
pub const WINDOW_END: u64 = 0x0000_1400_0000_0000;
/// Exact-address low canonical window for non-PIE (ET_EXEC) Linux ELF64 images.
pub const LOW_WINDOW_START: u64 = 0x0000_0000_0020_0000;
pub const LOW_WINDOW_END: u64 = 0x0000_0000_8000_0000;
pub(super) const WINDOW_BYTES: u64 = WINDOW_END - WINDOW_START;
// A whole owner may span the actual address window. Frames, retained table
// storage and intentions still perform their own resource admission per chunk.
pub const MAX_PAGES: u64 = WINDOW_BYTES / aluminos_memory::PAGE_SIZE;

/// Exact backing and reservation bytes, including optional outside guards.
pub(super) const fn allocation(pages: u64, guarded: bool) -> Option<(u64, u64)> {
    let Some(length) = pages.checked_mul(aluminos_memory::PAGE_SIZE) else {return None;};
    if length == 0 {return None;}
    let guards = if guarded {2 * aluminos_memory::PAGE_SIZE} else {0};
    let Some(bytes) = length.checked_add(guards) else {return None;};
    if bytes > WINDOW_BYTES {return None;}
    Some((length, bytes))
}
