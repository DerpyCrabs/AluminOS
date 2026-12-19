//! Owned-view address geometry; no allocation or mapping authority.
#![forbid(unsafe_code)]

// Preserve the publication journal's ancestor headroom on every operation.
pub(super) const CHUNK_PAGES: u64 = crate::boot_store::OWNED_EXTENSION_WRITES as u64 - 8;
pub const WINDOW_START: u64 = 0x0000_0400_0000_0000;
/// Keep large aligned mappings separate from small page allocations.
pub const HUGE_WINDOW_START: u64 = 0x0000_0C00_0000_0000;
// Several processes can each reserve a guarded 4 TiB heap without committing RAM.
pub const WINDOW_END: u64 = 0x0000_3400_0000_0000;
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
